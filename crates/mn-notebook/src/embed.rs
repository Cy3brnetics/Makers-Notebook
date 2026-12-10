//! Embedded interpreters: JavaScript (QuickJS via rquickjs) and Lua 5.4
//! (via mlua). They run inside the app process, so they are given **no**
//! host access at all: no filesystem, network, process or module loading.
//! Pure computation, with a memory cap and a time limit that interrupts the
//! running code. Each note gets one engine per language on its own thread
//! (neither engine is `Send`), so state persists between cells.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

pub const MEMORY_LIMIT: usize = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Js,
    Lua,
}

impl Lang {
    pub fn from_cell(lang: &str) -> Option<Lang> {
        match lang {
            "js" | "javascript" | "ts" | "typescript" => Some(Lang::Js),
            "lua" => Some(Lang::Lua),
            _ => None,
        }
    }
}

type Job = (String, Duration, Sender<(bool, String)>);

/// One engine on its own thread.
pub struct Engine {
    tx: Option<Sender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(lang: Lang) -> Engine {
        let (tx, rx) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new()
            .name(format!("mn-notebook-{lang:?}"))
            .spawn(move || match lang {
                Lang::Js => js_loop(rx),
                Lang::Lua => lua_loop(rx),
            })
            .expect("spawn engine thread");
        Engine { tx: Some(tx), thread: Some(thread) }
    }

    pub fn run(&self, code: &str, limit: Duration) -> (bool, String) {
        let (rtx, rrx) = mpsc::channel();
        if self.tx.as_ref().is_none_or(|t| t.send((code.to_string(), limit, rtx)).is_err()) {
            return (false, "the engine stopped".into());
        }
        // The engine enforces the limit itself; this is only a backstop.
        rrx.recv_timeout(limit + Duration::from_secs(5)).unwrap_or((false, "the engine did not answer".into()))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn js_loop(rx: Receiver<Job>) {
    use rquickjs::{Context, Function, Object, Runtime, Value};
    let rt = match Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            for (_, _, reply) in rx {
                let _ = reply.send((false, format!("QuickJS failed to start: {e}")));
            }
            return;
        }
    };
    rt.set_memory_limit(MEMORY_LIMIT);
    rt.set_max_stack_size(1 << 20);
    let deadline = Rc::new(RefCell::new(Instant::now()));
    let d2 = deadline.clone();
    let gen = Rc::new(RefCell::new(crate::abort_generation()));
    let g2 = gen.clone();
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > *d2.borrow() || crate::abort_generation() != *g2.borrow())));
    // Base intrinsics only: no std/os modules exist in this build.
    let ctx = Context::full(&rt).expect("QuickJS context");
    let out = Rc::new(RefCell::new(String::new()));
    ctx.with(|ctx| {
        let o = out.clone();
        let log = Function::new(ctx.clone(), move |args: rquickjs::function::Rest<Value>| {
            let parts: Vec<String> = args.0.iter().map(show_js).collect();
            let mut b = o.borrow_mut();
            b.push_str(&parts.join(" "));
            b.push('\n');
        })
        .expect("console.log");
        let console = Object::new(ctx.clone()).expect("console");
        for name in ["log", "info", "warn", "error", "debug"] {
            console.set(name, log.clone()).expect("set");
        }
        ctx.globals().set("console", console).expect("set console");
    });
    for (code, limit, reply) in rx {
        *deadline.borrow_mut() = Instant::now() + limit;
        *gen.borrow_mut() = crate::abort_generation();
        out.borrow_mut().clear();
        let res = ctx.with(|ctx| match ctx.eval::<Value, _>(code.as_bytes().to_vec()) {
            Ok(v) => {
                let mut t = out.borrow().clone();
                if !v.is_undefined() {
                    t.push_str(&show_js(&v));
                    t.push('\n');
                }
                (true, t)
            }
            Err(_) => {
                let e = ctx.catch();
                let mut t = out.borrow().clone();
                let msg = show_js(&e);
                let stack = e.as_object().and_then(|o| o.get::<_, String>("stack").ok()).unwrap_or_default();
                if Instant::now() > *deadline.borrow() {
                    t.push_str(&format!("stopped: the cell ran longer than {} s", limit.as_secs()));
                } else {
                    t.push_str(&msg);
                    if !stack.is_empty() && !msg.contains(stack.trim()) {
                        t.push('\n');
                        t.push_str(stack.trim_end());
                    }
                }
                (false, t)
            }
        });
        let _ = reply.send(res);
    }
}

fn show_js(v: &rquickjs::Value) -> String {
    if let Some(s) = v.as_string() {
        return s.to_string().unwrap_or_default();
    }
    if v.is_undefined() {
        return "undefined".into();
    }
    if let Some(e) = v.as_exception() {
        return format!("{}: {}", e.as_object().get::<_, String>("name").unwrap_or_else(|_| "Error".into()), e.message().unwrap_or_default());
    }
    if v.is_object() || v.is_array() {
        let ctx = v.ctx().clone();
        if let Ok(Some(s)) = ctx.json_stringify(v.clone()) {
            if let Ok(s) = s.to_string() {
                return s;
            }
        }
    }
    let ctx = v.ctx().clone();
    ctx.globals().get::<_, rquickjs::Function>("String").and_then(|f| f.call::<_, String>((v.clone(),))).unwrap_or_default()
}

fn lua_loop(rx: Receiver<Job>) {
    use mlua::{HookTriggers, Lua, LuaOptions, MultiValue, StdLib, Value, VmState};
    // No io, os, package or debug: computation only.
    let lua = match Lua::new_with(StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE, LuaOptions::default()) {
        Ok(l) => l,
        Err(e) => {
            for (_, _, reply) in rx {
                let _ = reply.send((false, format!("Lua failed to start: {e}")));
            }
            return;
        }
    };
    let _ = lua.set_memory_limit(MEMORY_LIMIT);
    let out = Rc::new(RefCell::new(String::new()));
    let deadline = Rc::new(RefCell::new(Instant::now()));
    let show = |v: &Value| -> String {
        match v {
            Value::Nil => "nil".into(),
            Value::String(s) => s.to_string_lossy(),
            other => other.to_string().unwrap_or_else(|_| format!("{other:?}")),
        }
    };
    {
        let o = out.clone();
        let print = lua
            .create_function(move |_, args: MultiValue| {
                let parts: Vec<String> = args.iter().map(show).collect();
                let mut b = o.borrow_mut();
                b.push_str(&parts.join("\t"));
                b.push('\n');
                Ok(())
            })
            .expect("print");
        lua.globals().set("print", print).expect("set print");
        // Base-library entries that reach the host.
        for name in ["dofile", "loadfile", "require", "collectgarbage"] {
            let _ = lua.globals().set(name, Value::Nil);
        }
    }
    let d2 = deadline.clone();
    let gen = Rc::new(RefCell::new(crate::abort_generation()));
    let g2 = gen.clone();
    let _ = lua.set_hook(HookTriggers::new().every_nth_instruction(10_000), move |_, _| {
        if Instant::now() > *d2.borrow() || crate::abort_generation() != *g2.borrow() {
            Err(mlua::Error::runtime("stopped: the cell ran past its time limit"))
        } else {
            Ok(VmState::Continue)
        }
    });
    for (code, limit, reply) in rx {
        *deadline.borrow_mut() = Instant::now() + limit;
        *gen.borrow_mut() = crate::abort_generation();
        out.borrow_mut().clear();
        // A bare expression shows its value, as in a REPL.
        let chunk = match lua.load(format!("return {code}")).set_name("cell").into_function() {
            Ok(f) => Ok(f),
            Err(_) => lua.load(code.as_str()).set_name("cell").into_function(),
        };
        let res = chunk.and_then(|f| f.call::<MultiValue>(()));
        let mut t = out.borrow().clone();
        let ok = match res {
            Ok(vals) => {
                if !vals.is_empty() {
                    t.push_str(&vals.iter().map(show).collect::<Vec<_>>().join("\t"));
                    t.push('\n');
                }
                true
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("time limit") {
                    t.push_str(&format!("stopped: the cell ran longer than {} s", limit.as_secs()));
                } else {
                    t.push_str(msg.lines().next().unwrap_or(""));
                }
                false
            }
        };
        let _ = reply.send((ok, t));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(5);

    #[test]
    fn js_state_console_values_and_errors() {
        let e = Engine::start(Lang::Js);
        assert_eq!(e.run("var x = 6; console.log('hi', 1, {a: 2})", S), (true, "hi 1 {\"a\":2}\n".into()));
        assert_eq!(e.run("x * 7", S), (true, "42\n".into()));
        assert_eq!(e.run("[1, 'b']", S), (true, "[1,\"b\"]\n".into()));
        let (ok, t) = e.run("null.f()", S);
        assert!(!ok && t.contains("TypeError"), "{t}");
        // No host objects.
        assert_eq!(e.run("typeof require + ' ' + typeof process + ' ' + typeof std + ' ' + typeof fetch", S), (true, "undefined undefined undefined undefined\n".into()));
    }

    #[test]
    fn js_time_and_memory_limits() {
        let e = Engine::start(Lang::Js);
        let (ok, t) = e.run("while (true) {}", Duration::from_millis(300));
        assert!(!ok && t.contains("longer than"), "{t}");
        // Still usable afterwards.
        assert_eq!(e.run("1 + 1", S), (true, "2\n".into()));
        let (ok, t) = e.run("let a = []; while (true) a.push(new Array(100000).fill(1));", S);
        assert!(!ok, "{t}");
        assert_eq!(e.run("'alive'", S), (true, "alive\n".into()));
    }

    #[test]
    fn lua_state_print_values_and_sandbox() {
        let e = Engine::start(Lang::Lua);
        assert_eq!(e.run("x = 6\nprint('hi', 1, nil)", S), (true, "hi\t1\tnil\n".into()));
        assert_eq!(e.run("x * 7", S), (true, "42\n".into()));
        let (ok, t) = e.run("error('boom')", S);
        assert!(!ok && t.contains("boom"), "{t}");
        assert_eq!(e.run("type(io), type(os), type(require), type(dofile), type(load)", S), (true, "nil\tnil\tnil\tnil\tfunction\n".into()));
        let (ok, t) = e.run("while true do end", Duration::from_millis(300));
        assert!(!ok && t.contains("longer than"), "{t}");
        assert_eq!(e.run("x", S), (true, "6\n".into()));
    }
}

