//! The link to the device: what can go wrong on it and what the device
//! calls itself there.
//!
//! A stub for now. The program this crate comes from talked the protocol of
//! Hantek's firmware over a vendor USB interface. The open firmware is a
//! CDC ACM serial port that takes SCPI, and the transport for that is not
//! written yet: [`UsbError::NotImplemented`] is what opening a device gives.
//! The types are kept so that what is built on them stays as it is.

use std::fmt;

use thiserror::Error;

/// What went wrong on the USB.
#[derive(Error, Clone, PartialEq, Eq, Debug)]
pub enum UsbError {
    #[error(
        "no USB device {vid:04x}:{pid:04x} found; check that the scope is connected and switched on"
    )]
    NotFound { vid: u16, pid: u16 },

    #[error("{count} USB devices {vid:04x}:{pid:04x} found; connect only one")]
    TooMany { vid: u16, pid: u16, count: usize },

    #[error("USB transfer timed out")]
    Timeout,

    #[error("the device was disconnected")]
    Disconnected,

    #[error("USB input/output error")]
    Io,

    #[error(
        "permission denied: this user cannot access the device (on Linux, install the udev rule from the README)"
    )]
    Access,

    #[error("the device is in use by another program; close that program and try again")]
    Busy,

    #[error(
        "connecting to a device is not implemented yet. Use the virtual device: start the program with --virtual"
    )]
    NotImplemented,

    #[error("{0}")]
    Other(String),
}

/// How fast the device is connected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Speed {
    Low,
    Full,
    High,
    Super,
    SuperPlus,
}

impl fmt::Display for Speed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Low => "Low (1.5 Mbit/s)",
            Self::Full => "Full (12 Mbit/s)",
            Self::High => "High (480 Mbit/s)",
            Self::Super => "Super (5 Gbit/s)",
            Self::SuperPlus => "SuperPlus (10 Gbit/s)",
        })
    }
}

/// Where the device is on the USB and what it calls itself there.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeviceInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    /// What the system calls the bus: a number on Linux, not so everywhere.
    pub bus: String,
    pub address: u8,
    pub speed: Option<Speed>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

impl fmt::Display for DeviceInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unknown = "unknown";
        write!(
            f,
            "USB Bus={} Device={:03} ID={:04X}:{:04X} Speed={}\n\
            manufacturer={}\n\
            product={}",
            self.bus,
            self.address,
            self.vendor_id,
            self.product_id,
            self.speed.map_or(unknown.to_string(), |s| s.to_string()),
            self.manufacturer.as_deref().unwrap_or(unknown),
            self.product.as_deref().unwrap_or(unknown),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_info() {
        let info = DeviceInfo {
            vendor_id: 0x0483,
            product_id: 0x2d42,
            bus: "1".to_string(),
            address: 12,
            speed: Some(Speed::Full),
            manufacturer: Some("Hantek".to_string()),
            product: None,
        };
        assert_eq!(
            info.to_string(),
            "USB Bus=1 Device=012 ID=0483:2D42 Speed=Full (12 Mbit/s)\n\
            manufacturer=Hantek\n\
            product=unknown"
        );
    }
}
