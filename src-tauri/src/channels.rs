//! Phone channels in the app (docs/integration.md §33): the Channels panel
//! in Settings. Secrets go into the key vault (`mn-keyvault` named secrets
//! `channel:telegram`, `channel:matrix`, `channel:email`), never into a
//! config file or a log; Signal's keys stay with signal-cli. The running channel lives in `blade-daemon` (or in an
//! in-process daemon when the background service is not running); these
//! commands drive it over the attach API.

use crate::daemon::DaemonState;
use crate::{AppState, CmdResult};
use mn_daemon::client::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

pub const SECRET: &str = mn_daemon::channels::VAULT_SECRET;
pub const MATRIX_SECRET: &str = mn_daemon::channels::MATRIX_SECRET;
pub const EMAIL_SECRET: &str = mn_daemon::channels::EMAIL_SECRET;

/// App-side channel settings (`<app data>/channels/app.json`). No secrets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppChannels {
    /// Model used to answer phone chat messages (text only, no tools).
    pub chat_model: String,
}

fn app_file(data: &Path) -> PathBuf {
    data.join("channels").join("app.json")
}

fn load(data: &Path) -> AppChannels {
    std::fs::read(app_file(data)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn data_dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().data_dir.clone()
}

fn vault_secret(app: &AppHandle, name: &str) -> CmdResult<Option<String>> {
    let rs = app.state::<crate::remote::RemoteState>();
    Ok(rs.with_vault(|v| v.secret(name))?.map(|t| t.to_string()))
}

fn vault_token(app: &AppHandle) -> CmdResult<String> {
    vault_secret(app, SECRET)?.ok_or_else(|| "No bot token is saved. Enter it first.".into())
}

/// Hand the secrets from the vault to a (new) daemon and start what the
/// user set up; quiet when unavailable.
pub fn push_token(app: &AppHandle, c: &Client) {
    if let Ok(t) = vault_token(app) {
        let _ = c.post("/channels/telegram/token", &json!({ "token": t }));
    }
    let cfg = mn_daemon::settings::FileConfig::load(&data_dir(app));
    if cfg.matrix.enabled {
        if let Ok(Some(t)) = vault_secret(app, MATRIX_SECRET) {
            let _ = c.post("/channels/matrix/start", &json!({ "homeserver": cfg.matrix.homeserver, "token": t, "room": cfg.matrix.room }));
        }
    }
    if cfg.signal.enabled {
        let _ = c.post("/channels/signal/start", &json!({ "account": cfg.signal.account }));
    }
    if cfg.email.enabled {
        let pw = vault_secret(app, EMAIL_SECRET).ok().flatten().unwrap_or_default();
        let _ = c.post("/channels/email/start", &json!({ "config": cfg.email, "password": pw }));
    }
}

const PHONE_SYSTEM: &str = "You are Blade, the user's workshop assistant, answering a message the user sent from their phone. \
Reply in plain text, in a few short sentences. You cannot run tools or change anything from here: \
if a change is needed, say which phone command to use (approve <n>, deny <n>, start step <n>) or to open the app.";

/// Answer one queued phone chat message, if any (text only).
pub fn answer_chat(app: &AppHandle, c: &Client) {
    let Ok(job) = c.get("/channels/chat/next") else { return };
    if job.is_null() {
        return;
    }
    let id = job["id"].as_u64().unwrap_or(0);
    let text = job["request"]["text"].as_str().unwrap_or("").to_string();
    let reply = chat_reply(app, &text).unwrap_or_else(|e| e);
    let _ = c.post("/channels/chat/reply", &json!({ "id": id, "text": reply }));
}

fn chat_reply(app: &AppHandle, text: &str) -> Result<String, String> {
    let model = load(&data_dir(app)).chat_model;
    if model.trim().is_empty() {
        return Err("Pick a model for phone chat in Settings > Channels first.".into());
    }
    let state = app.state::<AppState>();
    let (_, policy) = crate::ai::policy_for(&state)?;
    let svc = app.state::<crate::ai::AiManager>().service(&state)?;
    // The phone text goes to the model the user picked; no project files go
    // with it. A cloud model is still a cloud send the constitution reviews.
    if svc.is_cloud_ref(&model) == Some(true) {
        if let mn_assistant::constitution::Verdict::Refuse { why, .. } = crate::assistant::review_cloud_send(app, &format!("cloud model {model}"), "a message you sent from your phone", false, mn_assistant::constitution::Origin::UserChat) {
            return Err(format!("I can't send that to {model}: {why}."));
        }
    }
    let input = crate::ai::service::OneShotInput {
        slot: "phone-chat".into(),
        model_ref: model,
        system: format!("{PHONE_SYSTEM}\n\n{}", mn_assistant::constitution::system_prompt_block()),
        context: vec![],
        instruction: text.to_string(),
        max_tokens: 400,
        temperature: Some(0.3),
        timeout_ms: 60_000,
        strict: false,
    };
    let out = tauri::async_runtime::block_on(svc.oneshot(input, &policy))?.ok_or("cancelled")?;
    Ok(out.text)
}

fn target(app: &AppHandle) -> CmdResult<Client> {
    app.state::<DaemonState>().ensure_target(app)
}

#[tauri::command]
pub fn channels_status(app: AppHandle) -> CmdResult<Value> {
    let st = app.state::<DaemonState>();
    let has_token = app.state::<crate::remote::RemoteState>().with_vault(|v| v.has_secret(SECRET)).ok();
    let data = data_dir(&app);
    let cfg = mn_daemon::settings::FileConfig::load(&data);
    let (tg, all) = match st.target() {
        Some(c) => (c.get("/channels").unwrap_or(Value::Null), c.get("/channels/all").unwrap_or(Value::Null)),
        None => (Value::Null, Value::Null),
    };
    let has = |name: &str| app.state::<crate::remote::RemoteState>().with_vault(|v| v.has_secret(name)).ok();
    Ok(json!({
        "service": st.service_running(),
        "has_token": has_token,
        "vault_unlocked": has_token.is_some(),
        "start_without_app": cfg.telegram.start_without_app,
        "chat_model": load(&data).chat_model,
        "telegram": tg,
        "matrix": { "config": cfg.matrix, "has_token": has(MATRIX_SECRET), "view": all["matrix"] },
        "signal": { "config": cfg.signal, "installed": mn_channels::signal::find().is_some(), "install_hint": mn_channels::signal::INSTALL_HINT, "view": all["signal"] },
        "email": { "config": cfg.email, "start_without_app": cfg.email_start_without_app, "has_password": has(EMAIL_SECRET), "view": all["email"] },
    }))
}

/// Save the bot token in the key vault and start Telegram.
#[tauri::command]
pub fn channels_set_token(token: String, app: AppHandle) -> CmdResult<Value> {
    let token = token.trim().to_string();
    if !mn_channels::telegram::valid_token(&token) {
        return Err("That does not look like a Telegram bot token.".into());
    }
    app.state::<crate::remote::RemoteState>().with_vault(|v| v.set_secret(SECRET, &token)).map_err(|e| format!("{e}. Unlock the key vault in Settings > Keys first."))?;
    target(&app)?.post("/channels/telegram/token", &json!({ "token": token }))?;
    channels_status(app)
}

#[tauri::command]
pub fn channels_start(app: AppHandle) -> CmdResult<Value> {
    let t = vault_token(&app)?;
    target(&app)?.post("/channels/telegram/token", &json!({ "token": t }))?;
    channels_status(app)
}

#[tauri::command]
pub fn channels_stop(app: AppHandle) -> CmdResult<Value> {
    if let Some(c) = app.state::<DaemonState>().target() {
        c.post("/channels/telegram/stop", &json!({}))?;
    }
    channels_status(app)
}

/// Stop Telegram and delete the token from the vault.
#[tauri::command]
pub fn channels_forget_token(app: AppHandle) -> CmdResult<Value> {
    let _ = channels_stop(app.clone());
    app.state::<crate::remote::RemoteState>().with_vault(|v| v.remove_secret(SECRET))?;
    channels_status(app)
}

fn channel_or_telegram(channel: Option<String>) -> CmdResult<String> {
    let c = channel.unwrap_or_else(|| "telegram".into());
    if ["telegram", "matrix", "signal"].contains(&c.as_str()) {
        Ok(c)
    } else {
        Err(format!("unknown channel {c}"))
    }
}

#[tauri::command]
pub fn channels_pair_code(channel: Option<String>, app: AppHandle) -> CmdResult<Value> {
    target(&app)?.post("/channels/pair-code", &json!({ "channel": channel_or_telegram(channel)? }))
}

#[tauri::command]
pub fn channels_unpair(id: String, channel: Option<String>, app: AppHandle) -> CmdResult<Value> {
    target(&app)?.post("/channels/allow/remove", &json!({ "id": id, "channel": channel_or_telegram(channel)? }))
}

#[tauri::command]
pub fn channels_test(channel: Option<String>, app: AppHandle) -> CmdResult<Value> {
    target(&app)?.post("/channels/test", &json!({ "channel": channel_or_telegram(channel)? }))
}

fn save_cfg(app: &AppHandle, f: impl FnOnce(&mut mn_daemon::settings::FileConfig)) -> CmdResult<mn_daemon::settings::FileConfig> {
    let data = data_dir(app);
    let mut cfg = mn_daemon::settings::FileConfig::load(&data);
    f(&mut cfg);
    cfg.save(&data)?;
    Ok(cfg)
}

fn vault_set(app: &AppHandle, name: &str, value: &str) -> CmdResult<()> {
    app.state::<crate::remote::RemoteState>().with_vault(|v| v.set_secret(name, value)).map_err(|e| format!("{e}. Unlock the key vault in Settings > Keys first."))
}

/// Matrix: save the homeserver and room, the access token in the vault
/// (when given), and start it.
#[tauri::command]
pub fn channels_matrix_set(homeserver: String, room: String, token: Option<String>, start_without_app: bool, app: AppHandle) -> CmdResult<Value> {
    let (hs, room) = (homeserver.trim().to_string(), room.trim().to_string());
    if !mn_channels::matrix::valid_homeserver(&hs) {
        return Err("The homeserver must be an https:// URL.".into());
    }
    if !mn_channels::matrix::valid_room_id(&room) {
        return Err("The room id looks like !abc123:example.org.".into());
    }
    if let Some(t) = token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        vault_set(&app, MATRIX_SECRET, t)?;
    }
    let t = vault_secret(&app, MATRIX_SECRET)?.ok_or("Enter the bot account's access token.")?;
    save_cfg(&app, |c| c.matrix = mn_daemon::settings::MatrixConfig { enabled: true, homeserver: hs.clone(), room: room.clone(), start_without_app })?;
    let r = target(&app)?.post("/channels/matrix/start", &json!({ "homeserver": hs, "token": t, "room": room }))?;
    Ok(json!({ "message": r["message"], "status": channels_status(app)? }))
}

#[tauri::command]
pub fn channels_signal_set(account: String, start_without_app: bool, app: AppHandle) -> CmdResult<Value> {
    let account = account.trim().to_string();
    if !mn_channels::signal::valid_number(&account) {
        return Err("The Signal account is a phone number like +15551234567.".into());
    }
    if mn_channels::signal::find().is_none() {
        return Err(mn_channels::signal::INSTALL_HINT.into());
    }
    save_cfg(&app, |c| c.signal = mn_daemon::settings::SignalConfig { enabled: true, account: account.clone(), start_without_app })?;
    let r = target(&app)?.post("/channels/signal/start", &json!({ "account": account }))?;
    Ok(json!({ "message": r["message"], "status": channels_status(app)? }))
}

/// The email digest: SMTP settings in the daemon config, the password in the vault.
#[tauri::command]
pub fn channels_email_set(config: mn_channels::email::EmailConfig, password: Option<String>, start_without_app: bool, app: AppHandle) -> CmdResult<Value> {
    let mut config = config;
    config.enabled = true;
    config.validate()?;
    if let Some(p) = password.as_deref().filter(|p| !p.is_empty()) {
        vault_set(&app, EMAIL_SECRET, p)?;
    }
    let pw = if config.username.trim().is_empty() { String::new() } else { vault_secret(&app, EMAIL_SECRET)?.ok_or("Enter the SMTP password.")? };
    save_cfg(&app, |c| {
        c.email = config.clone();
        c.email_start_without_app = start_without_app;
    })?;
    let r = target(&app)?.post("/channels/email/start", &json!({ "config": config, "password": pw }))?;
    Ok(json!({ "message": r["message"], "status": channels_status(app)? }))
}

/// Mail the digest now. To someone else's address it waits for approval.
#[tauri::command]
pub fn channels_email_send_now(app: AppHandle) -> CmdResult<Value> {
    target(&app)?.post("/channels/email/send-now", &json!({}))
}

/// Stop Matrix, Signal or the email digest and turn it off.
#[tauri::command]
pub fn channels_channel_off(channel: String, app: AppHandle) -> CmdResult<Value> {
    if !["matrix", "signal", "email"].contains(&channel.as_str()) {
        return Err(format!("unknown channel {channel}"));
    }
    if let Some(c) = app.state::<DaemonState>().target() {
        c.post(&format!("/channels/{channel}/stop"), &json!({}))?;
    }
    save_cfg(&app, |c| match channel.as_str() {
        "matrix" => c.matrix.enabled = false,
        "signal" => c.signal.enabled = false,
        _ => c.email.enabled = false,
    })?;
    channels_status(app)
}

/// Settings the user changes in the panel.
#[tauri::command]
pub fn channels_settings_set(start_without_app: Option<bool>, chat_model: Option<String>, app: AppHandle) -> CmdResult<Value> {
    let data = data_dir(&app);
    if let Some(on) = start_without_app {
        let mut cfg = mn_daemon::settings::FileConfig::load(&data);
        cfg.telegram.start_without_app = on;
        cfg.save(&data)?;
    }
    if let Some(m) = chat_model {
        let mut a = load(&data);
        a.chat_model = m.trim().chars().take(200).collect();
        mn_channels::write_private(&app_file(&data), &serde_json::to_vec_pretty(&a).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    channels_status(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_settings_hold_no_secret() {
        let d = tempfile::tempdir().unwrap();
        let a = AppChannels { chat_model: "local/qwen".into() };
        mn_channels::write_private(&app_file(d.path()), &serde_json::to_vec(&a).unwrap()).unwrap();
        assert_eq!(load(d.path()), a);
        let text = std::fs::read_to_string(app_file(d.path())).unwrap();
        assert!(!text.contains("token"));
    }

    #[test]
    fn the_in_process_daemon_runs_channels_only() {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = mn_daemon::Config::new(d.path());
        cfg.embedded = true;
        let daemon = mn_daemon::Daemon::start(cfg).unwrap();
        assert!(Client::discover(d.path()).is_none(), "no discovery file for the in-process daemon");
        let c = Client::direct(daemon.port(), daemon.token());
        let code = c.post("/channels/pair-code", &json!({})).unwrap();
        assert_eq!(code["code"].as_str().unwrap().len(), 9);
        assert!(c.post("/channels/telegram/token", &json!({ "token": "nope" })).is_err());
        daemon.stop();
    }
}
