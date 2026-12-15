//! What the device calls itself on the USB. Of the transport of Hantek's
//! firmware only this is left, for the layer the GUI still uses.

use std::fmt;

/// Where the device is on the USB and what it calls itself there.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeviceInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    /// What the system calls the bus: a number on Linux, not so everywhere.
    pub bus: String,
    pub address: u8,
    pub speed: Option<String>,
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
            self.speed.as_deref().unwrap_or(unknown),
            self.manufacturer.as_deref().unwrap_or(unknown),
            self.product.as_deref().unwrap_or(unknown),
        )
    }
}
