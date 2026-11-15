//! Bus studio (Phase 10, §3.25): CAN frames from Linux SocketCAN or serial
//! slcan adapters (CANable, USBtin, Lawicel), decoded with DBC files, and a
//! Modbus RTU/TCP master.
//!
//! Transmitting a CAN frame or writing a Modbus coil/register can move a
//! motor or switch a relay, so the app only does it on a person's explicit
//! action. Nothing here is reachable from flows, schedules or the AI.

pub mod can;
pub mod dbc;
pub mod modbus;

#[derive(Debug, thiserror::Error)]
pub enum BusError {
    #[error("serial: {0}")]
    Serial(#[from] serialport::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Protocol(String),
    #[error("timed out")]
    Timeout,
}

pub type Result<T> = std::result::Result<T, BusError>;
