pub mod hantek2xx2;
pub(crate) mod hantek2xx2_codes;
mod hantek2xx2_virtual;

pub use hantek2xx2_virtual::{VIRTUAL_NOISE, VirtualSignal, VirtualWaveform};
