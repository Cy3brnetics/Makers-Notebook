//! Tool definitions: schema, safety class, device scope and handler.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

pub use crate::controls::ToolMode;

/// What a tool can do to the physical lab or the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Safety {
    /// Observes only. May be pre-approved.
    ReadOnly,
    /// Changes project or device state (flash, write). Needs per-session approval.
    StateChanging,
    /// Changes a physical output (power, heater, motor, relay). Needs approval,
    /// a device safety profile, and is never allowed unattended.
    Actuating,
}

/// Which device a call targets, for approval scope and safety profiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceRef {
    None,
    /// The string-valued argument of this name identifies the device.
    Arg(String),
    /// A fixed label (e.g. the external server name).
    Fixed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitKind {
    Voltage,
    Current,
    Thermal,
}

/// A numeric argument bounded by the device safety profile.
#[derive(Debug, Clone)]
pub struct Limit {
    pub arg: String,
    pub kind: LimitKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "server", rename_all = "snake_case")]
pub enum Source {
    Builtin,
    External(String),
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("unknown tool \"{0}\"")]
    UnknownTool(String),
    #[error("invalid arguments: {}", .0.join("; "))]
    InvalidArgs(Vec<String>),
    /// A deterministic rule refused the call (unattended, safety profile).
    #[error("refused: {0}")]
    Refused(String),
    /// The human declined, or nobody answered the approval prompt.
    #[error("not approved: {0}")]
    NotApproved(String),
    #[error("{0}")]
    Failed(String),
}

impl ToolError {
    pub fn decision(&self) -> &'static str {
        match self {
            ToolError::UnknownTool(_) => "unknown_tool",
            ToolError::InvalidArgs(_) => "invalid_args",
            ToolError::Refused(_) => "refused",
            ToolError::NotApproved(_) => "approval_denied",
            ToolError::Failed(_) => "allowed",
        }
    }
}

pub type Handler = Arc<dyn Fn(Value) -> Result<Value, ToolError> + Send + Sync>;

/// Renders what a call would do, for the approval prompt (`None`: show the arguments).
pub type Describe = Arc<dyn Fn(&Value) -> Option<String> + Send + Sync>;

#[derive(Clone)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub safety: Safety,
    pub device: DeviceRef,
    pub limits: Vec<Limit>,
    pub source: Source,
    pub handler: Handler,
    /// Optional text for the approval prompt, in place of the raw arguments.
    pub describe: Option<Describe>,
    /// Settings group (`files`, `project_write`, `notes`, `cad`, `code`,
    /// `inventory`, `vcs`, `web`, `lab`, `hardware`, `ui`, `plugins`,
    /// `external`, `general`); the user can set a mode for a whole group.
    pub group: String,
    /// Ask before every call, like an actuating tool, whatever the user's
    /// mode (it can still be turned off). For actions that cannot be undone
    /// from the project, such as starting a download.
    pub confirm_each_call: bool,
}

/// Group for a tool that did not name one: the built-in tools by name, the
/// rest by name prefix.
pub fn default_group(name: &str) -> &'static str {
    match name {
        "read_project_file" | "list_project_files" => "files",
        "get_vcs_diff" => "vcs",
        "run_toolchain_verify" | "list_checks" | "run_check" | "read_diagnostics" => "code",
        "read_serial_stream" | "scpi_measure" | "read_ble_multimeter" | "read_obd_pid" | "scan_vehicle_dtcs" | "clear_vehicle_dtcs" => "lab",
        "set_power_supply" | "flash_firmware_binary" => "hardware",
        _ if name.starts_with("ui_") => "ui",
        _ if name.starts_with("plugin_") => "plugins",
        _ if name.starts_with("web_") => "web",
        _ => "general",
    }
}

impl ToolSpec {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
        safety: Safety,
        handler: impl Fn(Value) -> Result<Value, ToolError> + Send + Sync + 'static,
    ) -> Self {
        let name = name.into();
        Self {
            group: default_group(&name).to_string(),
            confirm_each_call: false,
            name,
            description: description.into(),
            input_schema,
            safety,
            device: DeviceRef::None,
            limits: Vec::new(),
            source: Source::Builtin,
            handler: Arc::new(handler),
            describe: None,
        }
    }

    /// Show `f(args)` in the approval prompt instead of the raw arguments, so
    /// the user sees what will happen (e.g. the command line a check runs).
    pub fn describe(mut self, f: impl Fn(&Value) -> Option<String> + Send + Sync + 'static) -> Self {
        self.describe = Some(Arc::new(f));
        self
    }

    /// Settings group this tool belongs to (see [`ToolSpec::group`]).
    pub fn group(mut self, group: &str) -> Self {
        self.group = group.to_string();
        self
    }

    /// See [`ToolSpec::confirm_each_call`].
    pub fn confirm_each_call(mut self) -> Self {
        self.confirm_each_call = true;
        self
    }

    /// Safety class used for the mode floor and default.
    pub fn mode_safety(&self) -> Safety {
        if self.confirm_each_call && self.safety != Safety::ReadOnly {
            Safety::Actuating
        } else {
            self.safety
        }
    }

    pub fn device_arg(mut self, arg: &str) -> Self {
        self.device = DeviceRef::Arg(arg.to_string());
        self
    }

    pub fn limit(mut self, arg: &str, kind: LimitKind) -> Self {
        self.limits.push(Limit { arg: arg.to_string(), kind });
        self
    }

    pub fn info(&self) -> ToolInfo {
        ToolInfo {
            name: self.name.clone(),
            description: self.description.clone(),
            input_schema: self.input_schema.clone(),
            safety: self.safety,
            source: self.source.clone(),
            group: self.group.clone(),
            mode: crate::controls::clamp(self.mode_safety(), &self.group, crate::controls::default_mode(self.mode_safety())).0,
            default_mode: crate::controls::default_mode(self.mode_safety()),
        }
    }
}

/// Serializable view of a tool (for the UI and `tools/list`).
#[derive(Debug, Clone, Serialize)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub safety: Safety,
    pub source: Source,
    pub group: String,
    /// Effective mode under the user's tool controls (after clamping).
    pub mode: ToolMode,
    /// Mode this tool has when the user set nothing.
    pub default_mode: ToolMode,
}

impl ToolInfo {
    pub fn to_ai(&self) -> mn_ai::ToolDef {
        mn_ai::ToolDef {
            name: self.name.clone(),
            description: self.description.clone(),
            parameters: self.input_schema.clone(),
        }
    }
}

/// Who is calling. `unattended` sessions (schedules, flows, AI plans with no
/// human present) can never actuate or change state.
#[derive(Debug, Clone)]
pub struct Session {
    pub origin: String,
    pub unattended: bool,
}

impl Session {
    pub fn attended(origin: &str) -> Self {
        Self { origin: origin.to_string(), unattended: false }
    }
    pub fn unattended(origin: &str) -> Self {
        Self { origin: origin.to_string(), unattended: true }
    }
}
