use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use wasmtime::{
    Caller, Config, Engine, InstancePre, Linker, Module, Result, Store, StoreLimits,
    StoreLimitsBuilder, UpdateDeadline,
};
use wasmtime_wasi::{
    p1,
    p2::pipe::{MemoryInputPipe, MemoryOutputPipe},
    WasiCtxBuilder,
};

const IO_LIMIT: usize = 1 << 20;

struct State {
    wasi: p1::WasiP1Ctx,
    limits: StoreLimits,
    caps: Caps,
    host: Arc<dyn Host>,
    stop: Arc<AtomicBool>,
    deadline: Instant,
}

impl State {
    fn check(&self) -> Result<()> {
        wasmtime::ensure!(!self.stop.load(Ordering::Acquire), "plugin cancelled");
        wasmtime::ensure!(Instant::now() < self.deadline, "plugin deadline exceeded");
        Ok(())
    }
}

fn prepare(engine: &Engine, bytes: &[u8]) -> Result<InstancePre<State>> {
    let module = Module::from_binary(engine, bytes)?;
    for import in module.imports() {
        // Only in-memory stdio and empty argument/environment vectors. In particular
        // no blocking polls, filesystem, clock, random or socket operations.
        let allowed = match import.module() {
            "maker" => import.name() == "dispatch",
            "wasi_snapshot_preview1" => matches!(
                import.name(),
                "fd_read"
                    | "fd_write"
                    | "fd_close"
                    | "fd_fdstat_get"
                    | "args_sizes_get"
                    | "args_get"
                    | "environ_sizes_get"
                    | "environ_get"
                    | "proc_exit"
            ),
            _ => false,
        };
        wasmtime::ensure!(
            allowed,
            "unsupported import {}.{}",
            import.module(),
            import.name()
        );
    }
    let mut linker = Linker::<State>::new(engine);
    p1::add_to_linker_sync(&mut linker, |s| &mut s.wasi)?;
    linker.func_wrap("maker", "dispatch", host_dispatch)?;
    linker.instantiate_pre(&module)
}

fn host_dispatch(
    mut caller: Caller<'_, State>,
    ptr: u32,
    len: u32,
    dst: u32,
    capacity: u32,
) -> Result<i32> {
    caller.data().check()?;
    let mem = caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| wasmtime::format_err!("missing memory"))?;
    let data = mem.data(&caller);
    let range = |offset: u32, size: u32| -> Result<std::ops::Range<usize>> {
        let end = u64::from(offset) + u64::from(size);
        wasmtime::ensure!(
            size as usize <= IO_LIMIT && end <= data.len() as u64,
            "invalid ABI buffer"
        );
        Ok(offset as usize..end as usize)
    };
    let input = range(ptr, len)?;
    range(dst, capacity)?;
    let (method, args): (String, Value) =
        serde_json::from_slice(&data[input]).map_err(wasmtime::Error::msg)?;
    let state = caller.data();
    let value =
        dispatch(&state.caps, state.host.as_ref(), &method, &args).map_err(wasmtime::Error::msg)?;
    let output = serde_json::to_vec(&value).map_err(wasmtime::Error::msg)?;
    wasmtime::ensure!(
        output.len() <= capacity as usize,
        "dispatch response exceeds buffer"
    );
    mem.write(&mut caller, dst as usize, &output)?;
    Ok(output.len() as i32)
}

pub(super) fn run(
    bytes: Vec<u8>,
    caps: Caps,
    host: Arc<dyn Host>,
    rx: Receiver<Job>,
    stop: Arc<AtomicBool>,
) {
    let mut config = Config::new();
    config.epoch_interruption(true);
    let prepared = Engine::new(&config).and_then(|engine| prepare(&engine, &bytes));
    let (done, timer) = mpsc::channel::<()>();
    let prepared = prepared
        .and_then(|pre| {
            let engine = pre.module().engine().clone();
            std::thread::Builder::new()
                .name("mn-wasm-watchdog".into())
                .spawn(move || {
                    while timer.recv_timeout(Duration::from_millis(10))
                        == Err(mpsc::RecvTimeoutError::Timeout)
                    {
                        engine.increment_epoch();
                    }
                })
                .map_err(wasmtime::Error::msg)?;
            Ok(pre)
        })
        .map_err(|e| format!("main.wasm: {e:#}"));
    for job in rx {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let invoke = |func: &str, arg: &str, timeout| -> std::result::Result<Value, String> {
            let pre = prepared.as_ref().map_err(Clone::clone)?;
            let arg: Value = serde_json::from_str(arg).map_err(|e| e.to_string())?;
            let input =
                serde_json::to_vec(&json!({"func":func,"args":arg})).map_err(|e| e.to_string())?;
            if input.len() > IO_LIMIT {
                return Err("plugin input exceeds 1 MiB".into());
            }
            let stdout = MemoryOutputPipe::new(IO_LIMIT);
            let wasi = WasiCtxBuilder::new()
                .stdin(MemoryInputPipe::new(input))
                .stdout(stdout.clone())
                .build_p1();
            let state = State {
                wasi,
                limits: StoreLimitsBuilder::new()
                    .memory_size(MEMORY_LIMIT)
                    .memories(1)
                    .tables(1)
                    .table_elements(65536)
                    .build(),
                stop: stop.clone(),
                deadline: Instant::now() + timeout,
                caps: caps.clone(),
                host: host.clone(),
            };
            let mut store = Store::new(pre.module().engine(), state);
            store.limiter(|s| &mut s.limits);
            store.set_epoch_deadline(1);
            store.epoch_deadline_callback(|ctx| {
                ctx.data().check()?;
                Ok(UpdateDeadline::Continue(1))
            });
            let result = pre.instantiate(&mut store).and_then(|instance| {
                instance
                    .get_typed_func::<(), ()>(&mut store, "_start")?
                    .call(&mut store, ())
            });
            if let Err(e) = result {
                if !e
                    .downcast_ref::<wasmtime_wasi::I32Exit>()
                    .is_some_and(|e| e.0 == 0)
                {
                    return Err(format!("{func}: {e:#}"));
                }
            }
            serde_json::from_slice(&stdout.contents())
                .map_err(|e| format!("{func}: invalid JSON output: {e}"))
        };
        match job {
            Job::Call {
                func,
                arg,
                timeout,
                reply,
            } => {
                let result = invoke(&func, &arg, timeout);
                if let Err(error) = &result {
                    host.log(error);
                }
                let _ = reply.send(result);
            }
            Job::Event { topic, payload } => {
                if let Err(e) = invoke(
                    "onEvent",
                    &format!("[{},{}]", json!(topic), payload),
                    CALL_TIMEOUT,
                ) {
                    host.log(&e);
                }
            }
        }
    }
    drop(done);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::tests::FakeHost;

    fn fixture(source: &str, caps: Caps, host: Arc<FakeHost>) -> Runtime {
        let buf = wast::parser::ParseBuffer::new(source).unwrap();
        let mut wat = wast::parser::parse::<wast::Wat>(&buf).unwrap();
        Runtime::start_wasm("fixture", wat.module.encode().unwrap(), caps, host)
    }

    const READ: &str = r#"(module
        (import "maker" "dispatch" (func $dispatch (param i32 i32 i32 i32) (result i32)))
        (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 32) "[\22fs.read\22,[\22a\22]]")
        (func (export "_start")
          (i32.store (i32.const 0) (i32.const 128))
          (i32.store (i32.const 4)
            (call $dispatch (i32.const 32) (i32.const 17) (i32.const 128) (i32.const 256)))
          (drop (call $write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))))"#;

    #[test]
    fn granted_file_read_returns_json_and_another_instance_is_denied() {
        let host = Arc::new(FakeHost {
            files: vec![("a".into(), "hello".into())],
            ..Default::default()
        });
        let run = |caps| fixture(READ, caps, host.clone()).call("read", &Value::Null, CALL_TIMEOUT);
        assert_eq!(
            run(Caps::new(&["cap:fs.project_only:read".into()])).unwrap(),
            json!("hello")
        );
        assert!(run(Caps::default()).unwrap_err().contains("not granted"));
    }

    #[test]
    fn approved_module_receives_invocation_and_changes_require_review() {
        use crate::{approval::ApprovalStore, discover, manifest::LogicRuntime};
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let dir = discover::project_dir(root.path()).join("echo-demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.json"),
            r#"{"id":"echo-demo","name":"Echo","version":"1.0.0","runtime":"wasm"}"#,
        )
        .unwrap();
        let source = r#"(module
            (import "wasi_snapshot_preview1" "fd_read" (func $read (param i32 i32 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (func (export "_start")
              (i32.store (i32.const 0) (i32.const 32))
              (i32.store (i32.const 4) (i32.const 1024))
              (drop (call $read (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 8)))
              (i32.store (i32.const 4) (i32.load (i32.const 8)))
              (drop (call $write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))))"#;
        let buf = wast::parser::ParseBuffer::new(source).unwrap();
        let bytes = wast::parser::parse::<wast::Wat>(&buf)
            .unwrap()
            .module
            .encode()
            .unwrap();
        std::fs::write(dir.join("main.wasm"), &bytes).unwrap();
        let discover = || discover::discover(Some(root.path()), data.path()).remove(0);
        let record = discover();
        assert!(record.errors.is_empty(), "{:?}", record.errors);
        assert_eq!(record.manifest.unwrap().runtime, LogicRuntime::Wasmtime);
        let store = ApprovalStore::project(data.path(), root.path());
        assert!(!store.state(&discover()).active());
        store.approve(&record.id, &record.hash, vec![], 1).unwrap();
        let state = store.state(&discover());
        let (hash, code) = discover::fingerprint(&dir, "main.wasm").unwrap();
        assert_eq!(hash, record.hash);
        let rt = Runtime::start_wasm(
            &record.id,
            code.unwrap(),
            Caps::new(state.granted().unwrap()),
            Arc::new(FakeHost::default()),
        );
        assert_eq!(
            rt.call("echo", &json!(17), CALL_TIMEOUT).unwrap(),
            json!({"func":"echo","args":17})
        );
        let mut changed = bytes;
        changed.extend_from_slice(&[0, 2, 1, b'x']); // Empty custom section named x.
        std::fs::write(dir.join("main.wasm"), changed).unwrap();
        assert!(!store.state(&discover()).active());
    }

    #[test]
    fn refuses_ambient_import_and_oversized_memory() {
        for (source, expected) in [
            (
                r#"(module (import "wasi_snapshot_preview1" "path_open" (func)))"#,
                "unsupported import",
            ),
            (
                r#"(module (memory 513) (func (export "_start")))"#,
                "memory",
            ),
        ] {
            let rt = fixture(source, Caps::default(), Arc::new(FakeHost::default()));
            let err = rt.call("test", &Value::Null, CALL_TIMEOUT).unwrap_err();
            assert!(err.contains(expected), "{err}");
        }
    }

    #[test]
    fn deadline_and_cancellation_interrupt_running_code() {
        let source = r#"(module
            (import "maker" "dispatch" (func $dispatch (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 0) "[\22log\22,[\22started\22]]")
            (func (export "_start")
              (drop (call $dispatch (i32.const 0) (i32.const 19) (i32.const 64) (i32.const 64)))
              (loop $again (br $again))))"#;
        let host = Arc::new(FakeHost::default());
        let rt = fixture(source, Caps::default(), host.clone());
        let call = |timeout| rt.call("work", &Value::Null, timeout).unwrap_err();
        let err = call(Duration::from_millis(80));
        assert!(err.contains("deadline"), "{err}");
        host.logs.lock().unwrap().clear();
        std::thread::scope(|s| {
            let job = s.spawn(|| call(Duration::from_secs(10)));
            let start = Instant::now();
            while host.logs.lock().unwrap().is_empty() {
                assert!(start.elapsed() < Duration::from_secs(2));
                std::thread::sleep(Duration::from_millis(5));
            }
            rt.cancel();
            assert!(job.join().unwrap().contains("cancelled"));
        });
    }
}
