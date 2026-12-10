//! Squirrel (non-AI container manager). One command; events go to the UI.
//! Not registered with the AI gateway on purpose.
use super::CmdResult;
use super::remote::RemoteState;
use mn_remote::{Auth, HostProfile};
use mn_squirrel::{Hub, HubConfig, SshProfiles, SshTarget};
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

pub struct SquirrelState(pub Arc<Hub>);

struct Profiles(AppHandle);

impl SshProfiles for Profiles {
    fn profiles(&self) -> Vec<HostProfile> {
        self.0.state::<RemoteState>().hosts()
    }
    fn resolve(&self, id: &str) -> Result<SshTarget, String> {
        let rs = self.0.state::<RemoteState>();
        let profile = rs.hosts().into_iter().find(|h| h.id == id).ok_or("unknown host profile")?;
        let key = rs.with_vault(|v| {
            let k = v.key_for(&format!("host:{}", profile.id))?.ok_or(mn_keyvault::VaultError::NoKey("(no key associated with this host)".into()))?;
            v.private_key(&k.id)
        })?;
        Ok(SshTarget { profile, auth: Auth::Key(Box::new(key)), known_hosts: rs.known() })
    }
}

impl SquirrelState {
    pub fn new(app: &AppHandle) -> Self {
        let data_dir = app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("makers-notebook"));
        let emitter = app.clone();
        let hub = Hub::new(
            HubConfig { data_dir, local_socket: None, docker_cli: None },
            Arc::new(move |event: &str, payload: Value| {
                let _ = emitter.emit(event, payload);
            }),
            Arc::new(Profiles(app.clone())),
        );
        // Watch rules alert without the column being opened: connect the
        // hosts that have rules in the background (start-up is not blocked).
        let h = hub.clone();
        tauri::async_runtime::spawn(async move {
            for (host, r) in h.autoconnect().await {
                if let Err(e) = r {
                    eprintln!("squirrel: auto-connect {host} for watch rules failed: {e}");
                }
            }
        });
        SquirrelState(hub)
    }
}

#[tauri::command]
pub async fn squirrel_call(cmd: String, args: Value, st: State<'_, SquirrelState>) -> CmdResult<Value> {
    st.0.call(&cmd, args).await
}
