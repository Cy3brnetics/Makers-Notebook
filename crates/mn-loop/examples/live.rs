//! Live run against an OpenAI-compatible endpoint (e.g. llama-server running
//! Qwen3.5-2B). Starts no server itself.
//!
//! ```sh
//! MN_LOOP_ENDPOINT=http://127.0.0.1:8080 MN_LOOP_MODEL=qwen3.5-2b-q4_k_m \
//!   cargo run -p mn-loop --example live [-- --transcript]
//! ```
//!
//! Grammars are sent as llama.cpp's `grammar` field (no native `tools`, which
//! llama-server refuses together with a grammar). Set `MN_LOOP_GRAMMAR=0` for
//! servers that do not support grammars.

use std::time::Duration;

use mn_loop::testing::FakeTools;
use mn_loop::{Job, Model, ModelProfile, Runner, StepReply, StepRequest, TaskKind, ToolOutcome};
use serde_json::{json, Value};

struct LiveModel {
    url: String,
    model: String,
    agent: ureq::Agent,
}

impl Model for LiveModel {
    fn complete(&self, req: StepRequest) -> Result<StepReply, String> {
        let msgs: Vec<Value> = req.messages.iter().map(|m| json!({"role": format!("{:?}", m.role).to_lowercase(), "content": m.content})).collect();
        let mut body = json!({
            "model": self.model, "messages": msgs, "max_tokens": req.max_tokens, "temperature": req.temperature,
            "cache_prompt": true, "chat_template_kwargs": {"enable_thinking": false},
        });
        if !req.stop.is_empty() {
            body["stop"] = json!(req.stop);
        }
        if let Some(g) = &req.grammar {
            body["grammar"] = json!(g);
        }
        let mut resp = self.agent.post(&self.url).header("Content-Type", "application/json").send(body.to_string()).map_err(|e| e.to_string())?;
        let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("bad JSON from server: {e}"))?;
        let content = v.pointer("/choices/0/message/content").and_then(Value::as_str).ok_or_else(|| format!("no content in reply: {}", &text[..text.len().min(300)]))?;
        let u = |k: &str| v.pointer(&format!("/usage/{k}")).and_then(Value::as_u64).map(|n| n as u32);
        Ok(StepReply { text: content.to_string(), prompt_tokens: u("prompt_tokens"), completion_tokens: u("completion_tokens") })
    }
}

fn main() {
    let Ok(endpoint) = std::env::var("MN_LOOP_ENDPOINT") else {
        eprintln!("set MN_LOOP_ENDPOINT (e.g. http://127.0.0.1:8080) to run against a live model; this example starts no server");
        return;
    };
    let name = std::env::var("MN_LOOP_MODEL").unwrap_or_else(|_| "qwen3.5-2b".into());
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(180))).build().into();
    let model = LiveModel { url: format!("{}/v1/chat/completions", endpoint.trim_end_matches('/')), model: name.clone(), agent };
    let mut profile = ModelProfile::from_name(&name);
    if std::env::var("MN_LOOP_GRAMMAR").is_ok_and(|v| v == "0") {
        profile.grammar = false;
    }
    let tools = FakeTools::project(&[
        ("src/main.c", "#include <stdio.h>\nint main() {\n  int x = 1\n  printf(\"%d\\n\", x);\n  return 0;\n}\n"),
        ("src/main.ino", "const int LED_PIN = 13;\nconst int BUTTON_PIN = 2;\nvoid setup() {\n  pinMode(LED_PIN, OUTPUT);\n  pinMode(BUTTON_PIN, INPUT_PULLUP);\n}\n"),
    ])
    .with_calc()
    .with("run_check", false, |files, _| {
        let ok = files.get("src/main.c").is_some_and(|t| t.contains("int x = 1;"));
        let d = if ok { json!([]) } else { json!([{"file": "src/main.c", "line": 3, "column": 12, "severity": "error", "message": "expected ';' at end of declaration"}]) };
        ToolOutcome::ok(json!({"status": if ok { "passed" } else { "failed" }, "diagnostics": d}).to_string())
    });
    let jobs = vec![
        Job::Answer { question: "What current flows through a 220 ohm resistor at 3.3 V?".into(), task: TaskKind::Math },
        Job::AnswerFromProject { question: "Which pin is the button on, and how is it configured?".into() },
        Job::FixBuildError { check: "build".into() },
    ];
    let transcript = std::env::args().any(|a| a == "--transcript");
    for job in jobs {
        let mut runner = Runner::new(&model, &tools).on_event(|e| {
            if let mn_loop::Event::StepStarted { step, role, objective, .. } = e {
                eprintln!("  step {step}: {role} {objective:?}");
            }
        });
        let run = runner.start(job, profile.clone());
        println!("\n== {}\n{}", run.job.kind().name(), mn_loop::explain(&run));
        if let Some(a) = &run.outcome.answer {
            println!("answer: {a}");
        }
        if transcript {
            println!("{}", mn_loop::transcript_markdown(&run));
        }
    }
}
