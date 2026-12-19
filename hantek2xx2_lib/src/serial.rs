//! The serial port of the device: CDC ACM over USB. The only place where
//! the serial port library is used; nothing of it is shown.

use std::io::{self, Read, Write};
use std::time::Duration;

use thiserror::Error;

/// The USB manufacturer string of the firmware, by which its devices are
/// known: it stays the same when the USB IDs change.
pub const USB_MANUFACTURER: &str = "hantek2xx2-fw";
/// The USB IDs of the firmware: a test number of pid.codes, which other
/// devices may have too and which will change before a release of the
/// firmware. They tell a device only where its manufacturer string is not
/// known.
pub const USB_VENDOR_ID: u16 = 0x1209;
pub const USB_PRODUCT_ID: u16 = 0x0001;
/// The same of OpenOSC, as an oscilloscope: the IDs are of
/// STMicroelectronics.
const OPENOSC_MANUFACTURER: &str = "OpenOSC";
const OPENOSC_IDS: (u16, u16) = (0x0483, 0x572A);

/// How long a read waits for bytes. The client reads again until its own
/// time is up.
const READ_TIMEOUT: Duration = Duration::from_millis(10);
/// How long a write waits for the device to take the bytes, on Windows.
/// The device holds them off (NAK) while its input buffer, 128 bytes, is
/// full, for as long as it takes to execute what came before: a write
/// with the read timeout of 10 ms fails then with `ERROR_SEM_TIMEOUT`. On
/// Linux and macOS the driver buffers what is written.
#[cfg(windows)]
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// A CDC ACM port has no baud rate, but one has to be named.
const BAUD_RATE: u32 = 115_200;

#[derive(Error, Debug)]
pub enum SerialError {
    #[error("no oscilloscope found. Connect it with the USB cable and turn it on")]
    NotFound,

    #[error(
        "no oscilloscope with the serial number {serial_number} found. Connect it with the USB cable and turn it on"
    )]
    NoDevice { serial_number: String },

    #[error("the serial port {path} does not exist")]
    NoPort { path: String },

    #[error("no permission to open the serial port {path}")]
    Denied { path: String },

    #[error("the serial port {path} is in use by another program. Close it and connect again")]
    Busy { path: String },

    #[error("cannot open the serial port {path}: {message}")]
    Open { path: String, message: String },

    #[error("cannot list the serial ports: {message}")]
    List { message: String },
}

/// A serial port that is a device with the firmware, by its USB
/// manufacturer string, or by its USB IDs on Windows, which does not tell
/// that string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortInfo {
    /// What it is opened by: `/dev/ttyACM0`, `COM3`.
    pub path: String,
    /// The serial number of the device, which is its USB serial number.
    /// A device that has none tells none.
    pub serial_number: Option<String>,
    /// The model, `2C72`, from the USB product string, `Hantek 2C72`.
    /// Not known on Windows, which tells the name of its driver there,
    /// nor with a firmware from before it told the model.
    pub model: Option<String>,
}

/// The model in the product string of the firmware: `2C72` of
/// `Hantek 2C72`, `ZT703S` of `ZT703S Instruments`, and nothing of another
/// string.
fn model_of(product: &str) -> Option<String> {
    if let Some(model) = product.strip_suffix(" Instruments")
        && model.starts_with("ZT")
        && model.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Some(model.to_string());
    }
    let model = product.strip_prefix("Hantek ")?;
    let known = model.len() == 4
        && model.starts_with('2')
        && model.ends_with('2')
        && model.chars().all(|c| c.is_ascii_alphanumeric());
    known.then(|| model.to_string())
}

/// Whether a USB device has the firmware. `manufacturer` is its
/// manufacturer string, `None` if that is not known.
fn has_firmware(ids: (u16, u16), manufacturer: Option<&str>) -> bool {
    match manufacturer {
        Some(manufacturer) => [USB_MANUFACTURER, OPENOSC_MANUFACTURER].contains(&manufacturer),
        None => [(USB_VENDOR_ID, USB_PRODUCT_ID), OPENOSC_IDS].contains(&ids),
    }
}

/// The ports that are devices with the firmware.
pub fn ports() -> Result<Vec<PortInfo>, SerialError> {
    let all = serialport::available_ports().map_err(|error| SerialError::List {
        message: error.to_string(),
    })?;
    let mut found: Vec<PortInfo> = all
        .into_iter()
        .filter_map(|port| match port.port_type {
            serialport::SerialPortType::UsbPort(usb)
                if has_firmware(
                    (usb.vid, usb.pid),
                    // Windows gives the maker of its driver for it.
                    usb.manufacturer.as_deref().filter(|_| !cfg!(windows)),
                ) =>
            {
                Some(PortInfo {
                    path: port.port_name,
                    serial_number: usb.serial_number.filter(|number| !number.is_empty()),
                    model: usb.product.as_deref().and_then(model_of),
                })
            }
            _ => None,
        })
        .collect();
    // macOS lists a port twice, as `tty.` and as `cu.`, and the first
    // waits for a carrier when it is opened.
    if found.iter().any(|port| port.path.contains("/cu.")) {
        found.retain(|port| !port.path.contains("/tty."));
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

/// An open serial port.
pub struct SerialPort {
    port: Box<dyn serialport::SerialPort>,
}

impl SerialPort {
    /// Opens the port at `path`. No other program can open it meanwhile.
    pub fn open(path: &str) -> Result<Self, SerialError> {
        let path = path.to_string();
        let builder = serialport::new(&path, BAUD_RATE).timeout(READ_TIMEOUT);
        #[cfg(windows)]
        let opened = builder.open_native().and_then(|port| {
            windows::set_timeouts(&port)?;
            Ok(Box::new(port) as Box<dyn serialport::SerialPort>)
        });
        #[cfg(not(windows))]
        let opened = builder.open();
        let mut port = opened.map_err(|error| {
            let message = error.to_string();
            match error.kind() {
                serialport::ErrorKind::NoDevice
                | serialport::ErrorKind::Io(io::ErrorKind::NotFound) => {
                    SerialError::NoPort { path: path.clone() }
                }
                serialport::ErrorKind::Io(io::ErrorKind::PermissionDenied) => {
                    // Windows says so of a port that another program
                    // has.
                    if cfg!(windows) {
                        SerialError::Busy { path: path.clone() }
                    } else {
                        SerialError::Denied { path: path.clone() }
                    }
                }
                _ if message.to_ascii_lowercase().contains("busy") => {
                    SerialError::Busy { path: path.clone() }
                }
                _ => SerialError::Open {
                    path: path.clone(),
                    message,
                },
            }
        })?;
        // The firmware knows by DTR that a program has the port: it locks
        // the keys in the remote mode then, and ends that mode when the
        // line drops.
        port.write_data_terminal_ready(true)
            .map_err(|error| SerialError::Open {
                path,
                message: error.to_string(),
            })?;
        Ok(Self { port })
    }

    /// Opens the first port that is a device with the firmware.
    pub fn open_first() -> Result<Self, SerialError> {
        let ports = ports()?;
        let first = ports.first().ok_or(SerialError::NotFound)?;
        Self::open(&first.path)
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Devices::Communication::{COMMTIMEOUTS, SetCommTimeouts};

    use super::{READ_TIMEOUT, WRITE_TIMEOUT};

    /// Gives reads and writes timeouts of their own. The serial port
    /// library has one timeout for both.
    pub(super) fn set_timeouts(port: &serialport::COMPort) -> serialport::Result<()> {
        let timeouts = COMMTIMEOUTS {
            // As the library does: a read returns what has come, and
            // waits up to the timeout for the first byte only.
            ReadIntervalTimeout: u32::MAX,
            ReadTotalTimeoutMultiplier: u32::MAX,
            ReadTotalTimeoutConstant: READ_TIMEOUT.as_millis() as u32,
            WriteTotalTimeoutMultiplier: 0,
            WriteTotalTimeoutConstant: WRITE_TIMEOUT.as_millis() as u32,
        };
        // Safety: the handle is that of the open port, which outlives the
        // call, and `timeouts` is a valid structure.
        if unsafe { SetCommTimeouts(port.as_raw_handle() as _, &timeouts) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
}

impl Read for SerialPort {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.port.read(buf)
    }
}

impl Write for SerialPort {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.port.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.port.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_by_the_manufacturer_string() {
        let ids = (USB_VENDOR_ID, USB_PRODUCT_ID);
        assert!(has_firmware(ids, Some("hantek2xx2-fw")));
        // The IDs will change, and others may have those of now.
        assert!(has_firmware((0x1209, 0x4853), Some("hantek2xx2-fw")));
        assert!(!has_firmware(ids, Some("Generic")));
        // Where the string is not known there are only the IDs.
        assert!(has_firmware(ids, None));
        assert!(!has_firmware((0x0483, 0x5740), None));
        assert!(has_firmware(OPENOSC_IDS, Some("OpenOSC")));
        assert!(has_firmware(OPENOSC_IDS, None));
        assert!(!has_firmware(OPENOSC_IDS, Some("STMicroelectronics")));
    }

    #[test]
    fn model_of_the_product_string() {
        assert_eq!(model_of("Hantek 2C72").as_deref(), Some("2C72"));
        assert_eq!(model_of("Hantek 2Dx2").as_deref(), Some("2Dx2"));
        assert_eq!(model_of("ZT703S Instruments").as_deref(), Some("ZT703S"));
        assert_eq!(model_of("National Instruments"), None);
        // Of the firmware before it told the model, and of Windows.
        assert_eq!(model_of("Hantek 2xx2 oscilloscope"), None);
        assert_eq!(model_of("USB Serial Device (COM3)"), None);
    }
}
