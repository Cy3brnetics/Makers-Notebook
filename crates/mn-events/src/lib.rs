//! Event Bus core (Phase 1): Tokio broadcast bus plus the canonical topic
//! registry from `roadmap-detailed.md` §3.18.2, payload shape from §4.2.3.
//!
//! Every topic in the registry is listed so names cannot drift, but a topic
//! can only be published once its subsystem ships ([`Topic::available`]).
//! That enforces the §5.0 dependency rule: event triggers are enabled per
//! target as the target ships. [`Topic::produced`] says whether the desktop
//! app actually publishes it (the flow checker warns about the rest).
//!
//! Payload notes for topics with more than one producer:
//! - `on_webhook_receive`: `{ hook, body, signed, via }` from the inventory
//!   API (`via: "local-api"`) and the flows webhook listener (`via: "flows"`,
//!   plus `flow`, `trigger`). Tokens are never put on the bus.
//! - `on_serial_regex`: `{ port, line, groups, pattern, flow, trigger }` when
//!   a line matched an enabled flow's serial trigger.

use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;
use uuid::Uuid;

/// The milestone a topic's emitter ships in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Milestone {
    V0_1,
    V0_2,
    V0_3,
    V1_0,
}

/// The milestone this build implements.
pub const BUILD_MILESTONE: Milestone = Milestone::V0_3;

macro_rules! topics {
    ($($variant:ident => $name:literal, $ms:ident;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Topic { $($variant),* }

        impl Topic {
            pub const ALL: &'static [Topic] = &[$(Topic::$variant),*];

            pub fn name(self) -> &'static str {
                match self { $(Topic::$variant => $name),* }
            }

            pub fn milestone(self) -> Milestone {
                match self { $(Topic::$variant => Milestone::$ms),* }
            }

            pub fn from_name(name: &str) -> Option<Topic> {
                match name { $($name => Some(Topic::$variant),)* _ => None }
            }
        }
    };
}

topics! {
    // Canonical registry: roadmap-detailed.md §3.18.2. Keep in sync.
    // File & workspace
    FileCreate => "on_file_create", V0_1;
    FileOpen => "on_file_open", V0_1;
    FileEdit => "on_file_edit", V0_1;
    FileSave => "on_file_save", V0_1;
    FileClose => "on_file_close", V0_1;
    FileDelete => "on_file_delete", V0_1;
    WindowFocus => "on_window_focus", V0_1;
    WindowBlur => "on_window_blur", V0_1;
    ColumnFocus => "on_column_focus", V0_1;
    DesktopSwitch => "on_desktop_switch", V0_1;
    AppIdleTimeout => "on_app_idle_timeout", V0_3;
    // Hardware & bus
    SerialData => "on_serial_data", V0_1;
    SerialRegex => "on_serial_regex", V0_3;
    SerialConnect => "on_serial_connect", V0_1;
    SerialDisconnect => "on_serial_disconnect", V0_1;
    ScpiResponse => "on_scpi_response", V0_3;
    MqttTopicReceive => "on_mqtt_topic_receive", V0_3;
    BleAdvertisement => "on_ble_advertisement", V0_3;
    BleValue => "on_ble_value", V0_3;
    ThermalAlarm => "on_thermal_alarm", V0_3;
    // Fabrication & print
    PrintStart => "on_print_start", V0_3;
    PrintLayer => "on_print_layer", V0_3;
    PrintPause => "on_print_pause", V0_3;
    PrintFinish => "on_print_finish", V0_3;
    PrintError => "on_print_error", V0_3;
    BedTempReached => "on_bed_temp_reached", V0_3;
    CadRecompile => "on_cad_recompile", V0_2;
    // Toolchain & build
    CompileStart => "on_compile_start", V0_1;
    CompileSuccess => "on_compile_success", V0_1;
    CompileError => "on_compile_error", V0_1;
    FlashSuccess => "on_flash_success", V0_1;
    FlashFail => "on_flash_fail", V0_1;
    // Version control
    VcsCommit => "on_vcs_commit", V0_2;
    VcsPush => "on_vcs_push", V0_2;
    VcsBranchSwitch => "on_vcs_branch_switch", V0_2;
    VcsTag => "on_vcs_tag", V0_2;
    VcsConflict => "on_vcs_conflict", V0_2;
    // Transfer
    TransferComplete => "on_transfer_complete", V0_3;
    TransferFail => "on_transfer_fail", V0_3;
    // Inventory
    InventoryStockChange => "on_inventory_stock_change", V0_3;
    InventoryLowStock => "on_inventory_low_stock", V0_3;
    InventoryPartScan => "on_inventory_part_scan", V0_3;
    InventorySpoolDeduct => "on_inventory_spool_deduct", V0_3;
    InventoryBomReserve => "on_inventory_bom_reserve", V0_3;
    // Local API
    WebhookReceive => "on_webhook_receive", V0_3;
    // Timers
    CronIntervalTimer => "cron_interval_timer", V0_3;
}

/// Topics the desktop app publishes (a test in the app checks each one has
/// a publish site). Keep in step with the app; anything missing here makes
/// the flow checker warn that a trigger on it will never fire.
pub const PRODUCED: &[Topic] = &[
    Topic::FileCreate,
    Topic::FileOpen,
    Topic::FileEdit,
    Topic::FileSave,
    Topic::FileClose,
    Topic::FileDelete,
    Topic::WindowFocus,
    Topic::WindowBlur,
    Topic::ColumnFocus,
    Topic::DesktopSwitch,
    Topic::AppIdleTimeout,
    Topic::SerialData,
    Topic::SerialRegex,
    Topic::SerialConnect,
    Topic::SerialDisconnect,
    Topic::ScpiResponse,
    Topic::MqttTopicReceive,
    Topic::BleAdvertisement,
    Topic::BleValue,
    Topic::ThermalAlarm,
    Topic::PrintStart,
    Topic::PrintLayer,
    Topic::PrintPause,
    Topic::PrintFinish,
    Topic::PrintError,
    Topic::BedTempReached,
    Topic::CadRecompile,
    Topic::CompileStart,
    Topic::CompileSuccess,
    Topic::CompileError,
    Topic::FlashSuccess,
    Topic::FlashFail,
    Topic::VcsCommit,
    Topic::VcsPush,
    Topic::VcsBranchSwitch,
    Topic::VcsTag,
    Topic::VcsConflict,
    Topic::TransferComplete,
    Topic::TransferFail,
    Topic::InventoryStockChange,
    Topic::InventoryLowStock,
    Topic::InventoryPartScan,
    Topic::InventorySpoolDeduct,
    Topic::InventoryBomReserve,
    Topic::WebhookReceive,
    Topic::CronIntervalTimer,
];

impl Topic {
    pub fn available(self) -> bool {
        self.milestone() <= BUILD_MILESTONE
    }

    /// Available and published somewhere in the desktop app.
    pub fn produced(self) -> bool {
        self.available() && PRODUCED.contains(&self)
    }
}

/// Message envelope (§4.2.3).
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub event_id: Uuid,
    pub topic: Topic,
    pub timestamp_us: u64,
    pub source: String,
    pub payload: Value,
}

impl Event {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "event_id": self.event_id.to_string(),
            "topic": self.topic.name(),
            "timestamp_us": self.timestamp_us,
            "source": self.source,
            "payload": self.payload,
        })
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PublishError {
    #[error("topic {0} is not available in this build yet")]
    NotAvailable(&'static str),
    #[error("payload must be a JSON object")]
    PayloadNotObject,
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    /// Publish an event. Returns the number of live subscribers that got it.
    pub fn publish(
        &self,
        topic: Topic,
        source: impl Into<String>,
        payload: Value,
    ) -> Result<(Event, usize), PublishError> {
        if !topic.available() {
            return Err(PublishError::NotAvailable(topic.name()));
        }
        if !payload.is_object() {
            return Err(PublishError::PayloadNotObject);
        }
        let event = Event {
            event_id: Uuid::new_v4(),
            topic,
            timestamp_us: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_micros() as u64)
                .unwrap_or(0),
            source: source.into(),
            payload,
        };
        // No subscribers is not an error: events are fire-and-forget.
        let n = self.tx.send(event.clone()).unwrap_or(0);
        Ok((event, n))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn registry_names_are_unique_and_round_trip() {
        let names: HashSet<_> = Topic::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(names.len(), Topic::ALL.len());
        for t in Topic::ALL {
            assert_eq!(Topic::from_name(t.name()), Some(*t));
        }
    }

    #[tokio::test]
    async fn delivers_to_every_subscriber() {
        let bus = EventBus::new(8);
        let mut a = bus.subscribe();
        let mut b = bus.subscribe();
        let (sent, n) = bus
            .publish(Topic::FileSave, "editor", json!({"file":"notes.md"}))
            .unwrap();
        assert_eq!(n, 2);
        assert_eq!(a.recv().await.unwrap(), sent);
        assert_eq!(b.recv().await.unwrap().payload["file"], "notes.md");
        assert_eq!(sent.to_json()["topic"], "on_file_save");
    }

    #[test]
    fn later_phase_topics_are_gated() {
        let bus = EventBus::default();
        // Every topic ships in this build; the gate still refuses anything later.
        for t in Topic::ALL {
            if t.milestone() > BUILD_MILESTONE {
                assert_eq!(bus.publish(*t, "x", json!({})).unwrap_err(), PublishError::NotAvailable(t.name()));
            }
        }
        assert_eq!(
            bus.publish(Topic::FileOpen, "x", json!(1)).unwrap_err(),
            PublishError::PayloadNotObject
        );
        assert!(bus.publish(Topic::FileOpen, "x", json!({})).is_ok());
    }

    #[test]
    fn the_former_later_topics_ship_and_have_producers() {
        for t in [Topic::AppIdleTimeout, Topic::SerialRegex, Topic::BleAdvertisement, Topic::CronIntervalTimer, Topic::DesktopSwitch, Topic::MqttTopicReceive, Topic::CadRecompile] {
            assert!(t.available() && t.produced(), "{}", t.name());
        }
        let bus = EventBus::default();
        assert!(bus.publish(Topic::BleAdvertisement, "ble", json!({ "address": "AA" })).is_ok());
    }

    #[test]
    fn every_available_topic_is_produced() {
        let missing: Vec<&str> = Topic::ALL.iter().filter(|t| t.available() && !t.produced()).map(|t| t.name()).collect();
        assert!(missing.is_empty(), "available but nothing publishes: {missing:?}");
    }
}
