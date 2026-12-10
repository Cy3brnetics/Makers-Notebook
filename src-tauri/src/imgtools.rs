//! Deterministic image and SVG tools (`mn-imaging`) on the tool gateway,
//! group `image`. Paths go through the project's privacy policy; writes keep
//! a local-history version (text files such as SVG) or a one-time `.orig`
//! copy (binary images). Text found inside images (`untrusted_text`) is
//! guarded by the chat loop as image text / metadata.

use super::AppState;
use mn_imaging::{Ctx, Safety as ImgSafety};
use mn_mcp::{Gateway, Safety, ToolError, ToolSpec};
use mn_privacy::Policy;
use serde_json::Value;
use tauri::{AppHandle, Manager};

pub fn safety_of(s: ImgSafety) -> Safety {
    match s {
        ImgSafety::ReadOnly => Safety::ReadOnly,
        ImgSafety::StateChanging => Safety::StateChanging,
    }
}

/// What to keep of a file a tool is about to replace.
pub enum Keep {
    History(String),
    OrigCopy,
}

pub fn keep_for(previous: &[u8]) -> Keep {
    match std::str::from_utf8(previous) {
        Ok(t) => Keep::History(t.to_string()),
        Err(_) => Keep::OrigCopy,
    }
}

fn ctx_for(app: &AppHandle) -> Result<Ctx, ToolError> {
    let st = app.state::<AppState>();
    let (root, policy) = {
        let g = st.project.lock().unwrap();
        let p = g.as_ref().ok_or_else(|| ToolError::Failed("no project is open".into()))?;
        (p.root.clone(), Policy::from_ai_config(p.config.extra.get("ai")).map_err(|e| ToolError::Failed(e.to_string()))?)
    };
    let a = app.clone();
    Ok(Ctx::new(root).with_policy(policy).with_work_dir(st.data_dir.join("imaging-scratch")).with_on_write(move |ev| {
        // Provenance: the image tool's write, signed as the actor of the call.
        let after = std::fs::read(&ev.abs).ok();
        crate::provenance::sign_edit_current(&a, &ev.rel, ev.previous.as_deref(), after.as_deref());
        let Some(prev) = ev.previous.as_deref() else { return };
        match keep_for(prev) {
            Keep::History(text) => {
                if let Ok(h) = a.state::<AppState>().history() {
                    let _ = h.record(&ev.rel, &text);
                }
            }
            Keep::OrigCopy => {
                let orig = ev.abs.with_file_name(format!("{}.orig", ev.abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
                if !orig.exists() {
                    let _ = std::fs::write(orig, prev);
                }
            }
        }
    }))
}

pub fn register_tools(app: &AppHandle, gw: &Gateway) {
    for (desc, handler) in mn_imaging::tools() {
        let a = app.clone();
        let mut spec = ToolSpec::new(desc.name, desc.description, desc.input_schema.clone(), safety_of(desc.safety), move |args: Value| {
            let ctx = ctx_for(&a)?;
            handler(&ctx, &args).map_err(ToolError::Failed)
        })
        .group(desc.group);
        if desc.safety == ImgSafety::StateChanging {
            let name = desc.name;
            spec = spec.describe(move |a| {
                let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let out = s("output");
                Some(format!("{name}: {} -> {}{}", s("path"), if out.is_empty() { s("path") } else { out }, if a.get("overwrite").and_then(Value::as_bool) == Some(true) { " (overwrite)" } else { "" }))
            });
        }
        gw.register(spec);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_register_with_mapped_safety_in_the_image_group() {
        let gw = Gateway::new(std::sync::Arc::new(mn_mcp::DenyAll));
        for (desc, h) in mn_imaging::tools() {
            gw.register(ToolSpec::new(desc.name, desc.description, desc.input_schema.clone(), safety_of(desc.safety), move |_| Ok(serde_json::json!(h as usize))).group(desc.group));
        }
        let tools = gw.tools();
        let resize = tools.iter().find(|t| t.name == "image_resize").unwrap();
        assert_eq!((resize.safety, resize.group.as_str()), (Safety::StateChanging, "image"));
        assert_eq!(tools.iter().find(|t| t.name == "image_info").unwrap().safety, Safety::ReadOnly);
        assert!(matches!(keep_for(b"<svg/>"), Keep::History(_)));
        assert!(matches!(keep_for(&[0x89, 0x50, 0xff, 0xfe]), Keep::OrigCopy));
    }
}
