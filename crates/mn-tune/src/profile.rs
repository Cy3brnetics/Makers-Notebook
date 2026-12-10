//! Per-model-family profiles: chat template, sampling, stop strings,
//! thinking behaviour and the way the family writes tool calls.
//!
//! [`profile_for`] resolves a profile from a model file name / alias (and,
//! optionally, a hint taken from the GGUF `tokenizer.chat_template` or
//! `general.architecture`). Sampling values are the vendors' published
//! recommendations where known (model cards / generation_config.json);
//! anything less certain is called out in [`Profile::notes`].
//! [`Profile::sampling_for`] then adjusts per [`Task`]: tool use and
//! extraction run cold, code runs cool, chat keeps the vendor values.

use serde::{Deserialize, Serialize};

use crate::{CallStyle, Task};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    Qwen25,
    Qwen25Coder,
    Qwen3,
    Qwen3Coder,
    Qwen35,
    Gemma3,
    Gemma4,
    Llama3,
    Phi3,
    Phi4,
    Mistral,
    DeepSeekR1Distill,
    SmolLm,
    Granite,
    GptOss,
    Unknown,
}

/// How the family reasons before answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingMode {
    /// No reasoning phase.
    None,
    /// Reasoning can be toggled (`--reasoning on|off`, `enable_thinking`).
    Optional,
    /// Always reasons (`<think>` …); cannot really be switched off.
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Sampling {
    pub temperature: f32,
    pub top_p: f32,
    /// 0 = disabled.
    pub top_k: i32,
    pub min_p: f32,
    /// 1.0 = disabled.
    pub repeat_penalty: f32,
    /// 0.0 = disabled.
    pub presence: f32,
}

impl Sampling {
    const fn new(temperature: f32, top_p: f32, top_k: i32, min_p: f32, repeat_penalty: f32, presence: f32) -> Self {
        Self { temperature, top_p, top_k, min_p, repeat_penalty, presence }
    }
}

/// How tool calls are offered to a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallMode {
    /// OpenAI `tools` in the request; the server's template renders them.
    Native,
    /// Tools described in the system prompt, calls constrained by a grammar.
    Prompted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub family: Family,
    /// A template name llama.cpp's `--chat-template` knows (checked against
    /// the bundled b12503 `--help` list). `None` = use the GGUF's embedded
    /// Jinja template, which is the right choice with `--jinja` (the engine's
    /// default) for every modern model; the name is a fallback for GGUFs with
    /// a missing or broken template.
    pub chat_template: Option<&'static str>,
    /// Vendor-recommended sampling for general chat.
    pub sampling: Sampling,
    /// Extra stop strings (llama-server already stops on the model's EOG tokens).
    pub stop: Vec<String>,
    pub thinking: ThinkingMode,
    /// How to ask for / parse tool calls when they come back as text.
    pub tool_style: CallStyle,
    /// The family's own template handles OpenAI `tools` well under `--jinja`.
    pub native_tools: bool,
    /// Above this many tools the family's accuracy drops noticeably; offer fewer.
    pub max_tools_hint: usize,
    pub notes: Vec<&'static str>,
}

impl Profile {
    /// Sampling for a task. Chat and Plan use the vendor values (Plan a little
    /// cooler); Code is cool; ToolUse and Extract are near-greedy so argument
    /// JSON and field values are stable. Presence penalty is dropped for
    /// structured output — it punishes the repeated `"` / `:` / key tokens
    /// JSON is made of.
    pub fn sampling_for(&self, task: Task) -> Sampling {
        let base = self.sampling;
        let mut s = base;
        match task {
            Task::Chat => {}
            Task::Plan => {
                s.temperature = base.temperature.min(0.6);
            }
            Task::Code => {
                s.temperature = base.temperature.min(0.3);
                s.top_p = base.top_p.min(0.9);
                s.presence = base.presence.min(0.5);
            }
            Task::ToolUse | Task::Extract => {
                s.temperature = if task == Task::ToolUse { 0.1 } else { 0.0 };
                s.top_p = base.top_p.min(0.9);
                s.top_k = if base.top_k == 0 { 20 } else { base.top_k.min(20) };
                s.min_p = base.min_p.max(0.05);
                s.presence = 0.0;
                s.repeat_penalty = 1.0;
            }
        }
        if self.family == Family::DeepSeekR1Distill {
            // R1 distills loop or produce gibberish when run cold (DeepSeek card: 0.5–0.7).
            s.temperature = s.temperature.max(0.5);
        }
        s
    }

    /// Trim a tool list (most relevant first) to [`Profile::max_tools_hint`]:
    /// `core` tools always stay, the rest fill the remaining room in order.
    pub fn fit_tools<T>(&self, ranked: Vec<T>, core: impl Fn(&T) -> bool) -> Vec<T> {
        if ranked.len() <= self.max_tools_hint {
            return ranked;
        }
        let n_core = ranked.iter().filter(|t| core(t)).count();
        let mut room = self.max_tools_hint.saturating_sub(n_core);
        ranked
            .into_iter()
            .filter(|t| {
                if core(t) {
                    return true;
                }
                let keep = room > 0;
                room = room.saturating_sub(1);
                keep
            })
            .collect()
    }

    /// Native OpenAI `tools` when the family's template handles them, else
    /// tools described in the prompt with a grammar ([`crate::grammar`]).
    /// `force_prompted`: the user turned structured (grammar) tools on.
    pub fn tool_call_mode(&self, force_prompted: bool) -> ToolCallMode {
        if self.native_tools && !force_prompted {
            ToolCallMode::Native
        } else {
            ToolCallMode::Prompted
        }
    }

    /// The default reply cap for a task (feeds `n_predict`).
    pub fn max_tokens_for(&self, task: Task) -> u32 {
        let base = match task {
            Task::ToolUse => 512,
            Task::Extract => 768,
            Task::Plan => 1024,
            Task::Chat => 2048,
            Task::Code => 4096,
        };
        // Reasoning eats output budget before the answer starts.
        if self.thinking == ThinkingMode::Always { base + 2048 } else { base }
    }
}

fn has(name: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| name.contains(n))
}

/// Resolve a family from a model name (file name, alias or repo id) and an
/// optional GGUF hint (`general.architecture`, or a snippet of the chat
/// template). Order matters: specific names before generic ones.
pub fn detect_family(model_name: &str, gguf_template_hint: Option<&str>) -> Family {
    let n = model_name.to_lowercase();
    let n = n.rsplit(['/', '\\']).next().unwrap_or(&n).to_string();
    if has(&n, &["deepseek-r1", "deepseek_r1", "r1-distill", "r1_distill"]) {
        return Family::DeepSeekR1Distill;
    }
    if has(&n, &["gpt-oss", "gpt_oss", "gptoss"]) {
        return Family::GptOss;
    }
    // Qwen 4 keeps the Qwen 3.5 card sampling, `enable_thinking` switch and Hermes tool calls.
    if has(&n, &["qwen3.5", "qwen3_5", "qwen35", "qwen3.6", "qwen3_6", "qwen36", "qwen4"]) {
        return Family::Qwen35;
    }
    if n.contains("qwen3") {
        return if n.contains("coder") { Family::Qwen3Coder } else { Family::Qwen3 };
    }
    if has(&n, &["qwen2.5", "qwen2_5", "qwen25", "qwen2"]) {
        return if n.contains("coder") { Family::Qwen25Coder } else { Family::Qwen25 };
    }
    if n.contains("gemma") {
        if has(&n, &["gemma-4", "gemma4", "gemma_4"]) {
            return Family::Gemma4;
        }
        return Family::Gemma3;
    }
    if has(&n, &["llama-3", "llama3", "llama_3", "meta-llama-3"]) {
        return Family::Llama3;
    }
    if has(&n, &["phi-4", "phi4"]) {
        return Family::Phi4;
    }
    if has(&n, &["phi-3", "phi3"]) {
        return Family::Phi3;
    }
    if has(&n, &["mistral", "ministral", "nemo", "devstral", "codestral"]) {
        return Family::Mistral;
    }
    if has(&n, &["smollm", "smol-lm"]) {
        return Family::SmolLm;
    }
    if n.contains("granite") {
        return Family::Granite;
    }
    if let Some(hint) = gguf_template_hint.map(str::to_lowercase) {
        // Architecture names and template fingerprints.
        let table: &[(&[&str], Family)] = &[
            (&["qwen35", "qwen3next", "qwen4"], Family::Qwen35),
            (&["qwen3"], Family::Qwen3),
            (&["qwen2"], Family::Qwen25),
            (&["gemma4"], Family::Gemma4),
            (&["gemma3", "<start_of_turn>"], Family::Gemma3),
            (&["<|start_header_id|>", "llama"], Family::Llama3),
            (&["<|im_sep|>"], Family::Phi4),
            (&["<|assistant|>", "phi3"], Family::Phi3),
            (&["[inst]", "[available_tools]"], Family::Mistral),
            (&["granite", "<|start_of_role|>"], Family::Granite),
            (&["smollm"], Family::SmolLm),
            (&["<|channel|>", "gpt-oss"], Family::GptOss),
            (&["<tool_call>", "<|im_start|>"], Family::Qwen25),
        ];
        for (needles, fam) in table {
            if has(&hint, needles) {
                return *fam;
            }
        }
    }
    Family::Unknown
}

/// Parameter count in billions parsed from a name like `Qwen3.5-9B` or
/// `gemma-4-E4B` (effective params) or `Qwen3-30B-A3B` (total). None when absent.
pub fn param_billions(model_name: &str) -> Option<f32> {
    let re = regex::Regex::new(r"(?i)(?:^|[-_.\s])e?(\d+(?:\.\d+)?)([bm])(?:$|[-_.\s:])").expect("static regex");
    re.captures(model_name).and_then(|c| {
        let v: f32 = c[1].parse().ok()?;
        Some(if c[2].eq_ignore_ascii_case("m") { v / 1000.0 } else { v })
    })
}

/// The profile for a model. Unknown names get a conservative default
/// (ChatML-ish Hermes tool style, moderate sampling, few tools).
pub fn profile_for(model_name: &str, gguf_template_hint: Option<&str>) -> Profile {
    let family = detect_family(model_name, gguf_template_hint);
    let lower = model_name.to_lowercase();
    let size = param_billions(model_name);
    let small = size.is_some_and(|b| b < 3.5);
    let mut p = match family {
        Family::Qwen35 => Profile {
            family,
            chat_template: None,
            // Qwen3.5 card, non-thinking/instruct: 0.7/0.8/20/0, presence 1.5.
            sampling: Sampling::new(0.7, 0.8, 20, 0.0, 1.0, 1.5),
            stop: vec![],
            thinking: ThinkingMode::Optional,
            tool_style: CallStyle::Hermes,
            native_tools: true,
            max_tools_hint: 24,
            notes: vec![
                "Qwen3.5/3.6/4 sampling from the Qwen model card (instruct mode); thinking mode recommends temp 1.0 / top_p 0.95",
                "presence_penalty 1.5 is the card's anti-repetition value for quantized models; dropped for tool use/extraction",
            ],
        },
        Family::Qwen3 => Profile {
            family,
            chat_template: Some("chatml"),
            sampling: if lower.contains("thinking") {
                Sampling::new(0.6, 0.95, 20, 0.0, 1.0, 0.0)
            } else {
                Sampling::new(0.7, 0.8, 20, 0.0, 1.0, 0.0)
            },
            stop: vec![],
            thinking: if lower.contains("instruct") {
                ThinkingMode::None
            } else if lower.contains("thinking") {
                ThinkingMode::Always
            } else {
                ThinkingMode::Optional
            },
            tool_style: CallStyle::Hermes,
            native_tools: true,
            max_tools_hint: 20,
            notes: vec!["Qwen3 card: non-thinking 0.7/0.8/20/0, thinking 0.6/0.95/20/0; 2507 Instruct has no thinking"],
        },
        Family::Qwen3Coder => Profile {
            family,
            chat_template: None,
            // Qwen3-Coder card: temp 0.7, top_p 0.8, top_k 20, repetition_penalty 1.05.
            sampling: Sampling::new(0.7, 0.8, 20, 0.0, 1.05, 0.0),
            stop: vec![],
            thinking: ThinkingMode::None,
            tool_style: CallStyle::Hermes,
            native_tools: true,
            max_tools_hint: 32,
            notes: vec![
                "Qwen3-Coder's own template emits XML-ish <function=name><parameter=…> calls; the tolerant parser accepts <function=…>{json} but not <parameter=> tags — prefer native tools",
            ],
        },
        Family::Qwen25 | Family::Qwen25Coder => Profile {
            family,
            chat_template: Some("chatml"),
            // generation_config.json: 0.7/0.8/20, repetition_penalty 1.05.
            sampling: Sampling::new(0.7, 0.8, 20, 0.0, 1.05, 0.0),
            stop: vec!["<|im_end|>".into()],
            thinking: ThinkingMode::None,
            tool_style: CallStyle::Hermes,
            native_tools: true,
            max_tools_hint: if family == Family::Qwen25Coder { 16 } else { 12 },
            notes: vec!["Qwen2.5 values from generation_config.json"],
        },
        Family::Gemma4 => Profile {
            family,
            chat_template: None,
            // Gemma card: temp 1.0, top_p 0.95, top_k 64 (also in the catalog).
            sampling: Sampling::new(1.0, 0.95, 64, 0.0, 1.0, 0.0),
            stop: vec![],
            thinking: ThinkingMode::Optional,
            tool_style: CallStyle::Hermes,
            native_tools: true,
            max_tools_hint: 16,
            notes: vec![
                "Gemma 4 has no named llama.cpp template in b12503; relies on the GGUF Jinja template",
                "Gemma 4 tool-call text format is template-specific and unverified here; Hermes is a fallback for grammar mode",
            ],
        },
        Family::Gemma3 => Profile {
            family,
            chat_template: Some("gemma"),
            sampling: Sampling::new(1.0, 0.95, 64, 0.0, 1.0, 0.0),
            stop: vec!["<end_of_turn>".into()],
            thinking: ThinkingMode::None,
            tool_style: CallStyle::Json,
            native_tools: false,
            max_tools_hint: 8,
            notes: vec![
                "Gemma 3 has no tool role in its template; tools are prompt-described and replies parsed as JSON",
                "Gemma folds the system prompt into the first user turn",
            ],
        },
        Family::Llama3 => Profile {
            family,
            chat_template: Some("llama3"),
            // Meta generation_config: temperature 0.6, top_p 0.9.
            sampling: Sampling::new(0.6, 0.9, 40, 0.05, 1.0, 0.0),
            stop: vec!["<|eot_id|>".into()],
            thinking: ThinkingMode::None,
            tool_style: CallStyle::Json,
            native_tools: true,
            max_tools_hint: if small { 6 } else { 12 },
            notes: vec![
                "Llama 3.x: temp 0.6 / top_p 0.9 from Meta's generation_config; top_k 40 and min_p 0.05 are llama.cpp-style defaults (uncertain)",
                "3.2 1B/3B tool calling is weak; keep the tool list very short",
            ],
        },
        Family::Phi4 => Profile {
            family,
            chat_template: Some("phi4"),
            sampling: Sampling::new(0.7, 0.95, 40, 0.05, 1.0, 0.0),
            stop: vec!["<|im_end|>".into()],
            thinking: if lower.contains("reasoning") { ThinkingMode::Always } else { ThinkingMode::None },
            tool_style: CallStyle::Json,
            native_tools: lower.contains("mini"),
            max_tools_hint: 8,
            notes: vec![
                "Phi-4 sampling is not published as a fixed set; values are a moderate guess (uncertain)",
                "Phi-4-reasoning card: temp 0.8, top_p 0.95, top_k 50",
            ],
        },
        Family::Phi3 => Profile {
            family,
            chat_template: Some("phi3"),
            sampling: Sampling::new(0.7, 0.95, 40, 0.05, 1.0, 0.0),
            stop: vec!["<|end|>".into()],
            thinking: ThinkingMode::None,
            tool_style: CallStyle::Json,
            native_tools: false,
            max_tools_hint: 6,
            notes: vec!["Phi-3 has no tool format; sampling values are a moderate guess (uncertain)"],
        },
        Family::Mistral => Profile {
            family,
            chat_template: Some(if has(&lower, &["nemo", "tekken", "small-3", "small-24", "ministral"]) {
                "mistral-v7-tekken"
            } else {
                "mistral-v3"
            }),
            // Mistral recommends a low temperature (Nemo: 0.3; Small 3.x: 0.15).
            sampling: Sampling::new(if lower.contains("nemo") { 0.3 } else { 0.15 }, 0.95, 40, 0.05, 1.0, 0.0),
            stop: vec![],
            thinking: ThinkingMode::None,
            tool_style: CallStyle::Mistral,
            native_tools: true,
            max_tools_hint: 16,
            notes: vec!["Mistral temps from the Nemo / Small 3 cards; top_k and min_p are llama.cpp-style defaults (uncertain); template name per generation is a best guess"],
        },
        Family::DeepSeekR1Distill => Profile {
            family,
            chat_template: Some("deepseek3"),
            // DeepSeek-R1 card: temp 0.5–0.7 (0.6), top_p 0.95, no system prompt.
            sampling: Sampling::new(0.6, 0.95, 40, 0.0, 1.0, 0.0),
            stop: vec![],
            thinking: ThinkingMode::Always,
            tool_style: CallStyle::Json,
            native_tools: false,
            max_tools_hint: 4,
            notes: vec![
                "DeepSeek-R1 card: temp 0.6, top_p 0.95, put instructions in the user turn (no system prompt)",
                "R1 distills are poor tool callers; use them for reasoning, not tool use",
                "chat_template name for Qwen-based distills is uncertain; prefer the embedded template",
            ],
        },
        Family::SmolLm => Profile {
            family,
            chat_template: Some("chatml"),
            // SmolLM3 card: temp 0.6, top_p 0.95.
            sampling: Sampling::new(0.6, 0.95, 40, 0.05, 1.1, 0.0),
            stop: vec!["<|im_end|>".into()],
            thinking: if lower.contains("smollm3") { ThinkingMode::Optional } else { ThinkingMode::None },
            tool_style: CallStyle::Hermes,
            native_tools: lower.contains("smollm3"),
            max_tools_hint: 4,
            notes: vec!["SmolLM3 card: temp 0.6 / top_p 0.95; repeat_penalty 1.1 is a guess against small-model loops (uncertain)"],
        },
        Family::Granite => Profile {
            family,
            chat_template: Some(if has(&lower, &["granite-4", "granite4"]) { "granite-4.0" } else { "granite" }),
            // IBM examples use greedy decoding; a little temperature keeps chat natural.
            sampling: Sampling::new(0.3, 0.9, 40, 0.05, 1.0, 0.0),
            stop: vec![],
            thinking: ThinkingMode::None,
            tool_style: CallStyle::Json,
            native_tools: true,
            max_tools_hint: 12,
            notes: vec!["Granite: IBM shows greedy decoding; 0.3 temperature is a guess (uncertain)"],
        },
        Family::GptOss => Profile {
            family,
            chat_template: Some("gpt-oss"),
            // OpenAI gpt-oss: temperature 1.0, top_p 1.0 (catalog agrees).
            sampling: Sampling::new(1.0, 1.0, 0, 0.0, 1.0, 0.0),
            stop: vec![],
            thinking: ThinkingMode::Always,
            tool_style: CallStyle::Json,
            native_tools: true,
            max_tools_hint: 32,
            notes: vec!["gpt-oss uses the Harmony format; tool calls only work through native tools, never via a custom grammar"],
        },
        Family::Unknown => Profile {
            family,
            chat_template: None,
            sampling: Sampling::new(0.7, 0.9, 40, 0.05, 1.05, 0.0),
            stop: vec![],
            thinking: ThinkingMode::None,
            tool_style: CallStyle::Hermes,
            native_tools: false,
            max_tools_hint: 6,
            notes: vec!["unknown model family: conservative defaults, prompt-described tools with grammar"],
        },
    };
    if small {
        p.max_tools_hint = p.max_tools_hint.min(8);
        p.notes.push("under ~3.5B parameters: tool list capped at 8");
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_real_file_names() {
        let cases: &[(&str, Family)] = &[
            ("Qwen3.5-9B-Q4_K_M.gguf", Family::Qwen35),
            ("Qwen3.5-2B-UD-Q4_K_XL.gguf", Family::Qwen35),
            ("Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf", Family::Qwen35),
            ("Qwen3-4B-Instruct-2507-UD-Q4_K_XL.gguf", Family::Qwen3),
            ("Qwen3-Coder-30B-A3B-Instruct-UD-Q4_K_XL.gguf", Family::Qwen3Coder),
            ("qwen2.5-coder-7b-instruct-q4_k_m.gguf", Family::Qwen25Coder),
            ("Qwen2.5-0.5B-Instruct-Q8_0.gguf", Family::Qwen25),
            ("gemma-4-E4B-it-Q4_K_M.gguf", Family::Gemma4),
            ("gemma-3-4b-it-Q4_K_M.gguf", Family::Gemma3),
            ("Llama-3.2-3B-Instruct-Q4_K_M.gguf", Family::Llama3),
            ("Meta-Llama-3.1-8B-Instruct-Q4_K_M.gguf", Family::Llama3),
            ("Phi-4-mini-instruct-Q4_K_M.gguf", Family::Phi4),
            ("Phi-3.5-mini-instruct-Q4_K_M.gguf", Family::Phi3),
            ("Mistral-Nemo-Instruct-2407-Q4_K_M.gguf", Family::Mistral),
            ("DeepSeek-R1-Distill-Qwen-7B-Q4_K_M.gguf", Family::DeepSeekR1Distill),
            ("SmolLM3-3B-Q4_K_M.gguf", Family::SmolLm),
            ("granite-3.3-8b-instruct-Q4_K_M.gguf", Family::Granite),
            ("gpt-oss-20b-UD-Q4_K_XL.gguf", Family::GptOss),
            ("/models/unsloth/Qwen3.5-9B-GGUF/Qwen3.5-9B-Q4_K_M.gguf", Family::Qwen35),
            ("my-finetune.gguf", Family::Unknown),
        ];
        for (name, fam) in cases {
            assert_eq!(profile_for(name, None).family, *fam, "{name}");
        }
    }

    #[test]
    fn gguf_hint_rescues_unknown_names() {
        assert_eq!(detect_family("model.gguf", Some("qwen3")), Family::Qwen3);
        assert_eq!(detect_family("Qwen4-35B-A3B-IQ4_XS.gguf", None), Family::Qwen35);
        assert_eq!(detect_family("model.gguf", Some("qwen4")), Family::Qwen35);
        assert_eq!(detect_family("MiniCPM5-2B-Q4_K_M.gguf", None), Family::Unknown);
        assert_eq!(detect_family("model.gguf", Some("{% for m in messages %}<start_of_turn>")), Family::Gemma3);
        assert_eq!(detect_family("model.gguf", Some("<|start_header_id|>system")), Family::Llama3);
        assert_eq!(detect_family("model.gguf", Some("totally-new")), Family::Unknown);
        // the name wins over the hint
        assert_eq!(detect_family("gemma-4-E2B-it.gguf", Some("qwen2")), Family::Gemma4);
    }

    #[test]
    fn vendor_sampling_and_templates() {
        let q = profile_for("Qwen3.5-9B-Q4_K_M.gguf", None);
        assert_eq!((q.sampling.temperature, q.sampling.top_p, q.sampling.top_k), (0.7, 0.8, 20));
        assert_eq!(q.sampling.presence, 1.5);
        assert_eq!(q.tool_style, CallStyle::Hermes);
        let g = profile_for("gemma-4-E4B-it-Q4_K_M.gguf", None);
        assert_eq!((g.sampling.temperature, g.sampling.top_k), (1.0, 64));
        assert_eq!(profile_for("Mistral-Nemo-Instruct-2407.gguf", None).chat_template, Some("mistral-v7-tekken"));
        assert_eq!(profile_for("Mistral-7B-Instruct-v0.3.gguf", None).chat_template, Some("mistral-v3"));
        assert_eq!(profile_for("granite-4.0-h-tiny.gguf", None).chat_template, Some("granite-4.0"));
        assert_eq!(profile_for("Qwen3-4B-Instruct-2507.gguf", None).thinking, ThinkingMode::None);
        assert_eq!(profile_for("DeepSeek-R1-Distill-Qwen-1.5B.gguf", None).thinking, ThinkingMode::Always);
        // every named template is one llama.cpp b12503 lists
        let known = [
            "chatml", "gemma", "llama3", "phi3", "phi4", "mistral-v3", "mistral-v7-tekken", "deepseek3", "granite",
            "granite-4.0", "gpt-oss",
        ];
        for name in ["Qwen3-8B", "gemma-3-1b", "Llama-3.1-8B", "Phi-3-mini", "phi-4", "Mistral-7B", "Mistral-Nemo", "DeepSeek-R1-Distill-Llama-8B", "SmolLM2-1.7B", "granite-3.3-2b", "granite-4.0-micro", "gpt-oss-20b"] {
            if let Some(t) = profile_for(name, None).chat_template {
                assert!(known.contains(&t), "{name}: {t}");
            }
        }
    }

    #[test]
    fn task_sampling_is_cold_for_structured_output() {
        let q = profile_for("Qwen3.5-9B-Q4_K_M.gguf", None);
        let tool = q.sampling_for(Task::ToolUse);
        assert!(tool.temperature <= 0.1);
        assert_eq!(tool.presence, 0.0);
        assert!(tool.min_p >= 0.05);
        assert_eq!(q.sampling_for(Task::Extract).temperature, 0.0);
        assert!(q.sampling_for(Task::Code).temperature <= 0.3);
        assert_eq!(q.sampling_for(Task::Chat), q.sampling);
        // gpt-oss top_k 0 (disabled) becomes bounded for tool use
        assert_eq!(profile_for("gpt-oss-20b", None).sampling_for(Task::ToolUse).top_k, 20);
        // R1 distills never run cold
        assert!(profile_for("DeepSeek-R1-Distill-Qwen-7B", None).sampling_for(Task::ToolUse).temperature >= 0.5);
        assert!(q.max_tokens_for(Task::ToolUse) < q.max_tokens_for(Task::Code));
    }

    #[test]
    fn sizes_and_tool_caps() {
        assert_eq!(param_billions("Qwen3.5-9B-Q4_K_M.gguf"), Some(9.0));
        assert_eq!(param_billions("gemma-4-E4B-it-Q4_K_M.gguf"), Some(4.0));
        assert_eq!(param_billions("Qwen2.5-0.5B-Instruct"), Some(0.5));
        assert_eq!(param_billions("SmolLM2-360M-Instruct"), Some(0.36));
        assert_eq!(param_billions("Qwen3-30B-A3B"), Some(30.0));
        assert_eq!(param_billions("mystery.gguf"), None);
        assert!(profile_for("Qwen3.5-2B-UD-Q4_K_XL.gguf", None).max_tools_hint <= 8);
        assert!(profile_for("Qwen3.5-9B-Q4_K_M.gguf", None).max_tools_hint > 8);
    }

    #[test]
    fn tool_lists_are_trimmed_and_call_mode_follows_the_family() {
        let small = profile_for("Qwen3.5-2B-UD-Q4_K_XL.gguf", None);
        let tools: Vec<String> = (0..20).map(|i| format!("t{i:02}")).collect();
        // Core tools survive wherever they sit; the rest fill up in the given order.
        let kept = small.fit_tools(tools.clone(), |t| t == "t19");
        assert_eq!(kept.len(), small.max_tools_hint);
        assert!(kept.contains(&"t19".to_string()) && kept.contains(&"t00".to_string()));
        assert!(!kept.contains(&"t18".to_string()));
        // More core tools than the hint: all core tools stay.
        let all_core = small.fit_tools(tools.clone(), |_| true);
        assert_eq!(all_core.len(), 20);
        // A short list is untouched.
        assert_eq!(small.fit_tools(vec!["a".to_string()], |_| false), vec!["a".to_string()]);
        // Native OpenAI tools only where the family's template handles them.
        let qwen = profile_for("Qwen3.5-9B-Q4_K_M.gguf", None);
        assert!(qwen.native_tools);
        assert_eq!(qwen.tool_call_mode(false), ToolCallMode::Native);
        assert_eq!(qwen.tool_call_mode(true), ToolCallMode::Prompted, "the user's structured-tools switch forces grammar mode");
        let unknown = profile_for("mystery.gguf", None);
        assert!(!unknown.native_tools);
        assert_eq!(unknown.tool_call_mode(false), ToolCallMode::Prompted);
    }
}
