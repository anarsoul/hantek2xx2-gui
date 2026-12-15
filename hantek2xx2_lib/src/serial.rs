//! The serial port of the device: CDC ACM over USB. The only place where
//! the serial port library is used; nothing of it is shown.

use std::io::{self, Read, Write};
use std::time::Duration;

use thiserror::Error;

/// The USB IDs of the firmware: a test number of pid.codes, which will
/// change before a release of the firmware.
pub const USB_VENDOR_ID: u16 = 0x1209;
pub const USB_PRODUCT_ID: u16 = 0x0001;

/// How long a read waits for bytes. The client reads again until its own
/// time is up.
const READ_TIMEOUT: Duration = Duration::from_millis(10);
/// A CDC ACM port has no baud rate, but one has to be named.
const BAUD_RATE: u32 = 115_200;

#[derive(Error, Debug)]
pub enum SerialError {
    #[error("no oscilloscope found. Connect it with the USB cable and turn it on")]
    NotFound,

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

/// A serial port that is a device with the firmware, by its USB IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortInfo {
    /// What it is opened by: `/dev/ttyACM0`, `COM3`.
    pub path: String,
    /// The USB serial number, if the port tells one.
    pub serial_number: Option<String>,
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
                if (usb.vid, usb.pid) == (USB_VENDOR_ID, USB_PRODUCT_ID) =>
            {
                Some(PortInfo {
                    path: port.port_name,
                    serial_number: usb.serial_number,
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
        let mut port = serialport::new(&path, BAUD_RATE)
            .timeout(READ_TIMEOUT)
            .open()
            .map_err(|error| {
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
