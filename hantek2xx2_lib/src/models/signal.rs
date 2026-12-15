//! The signals at the inputs of the virtual device.

/// The shape of what a channel of the virtual device gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VirtualWaveform {
    /// Nothing: 0 V.
    Off,
    Sine,
    /// A square, half of the period high, with the edges the input of the
    /// device leaves of it.
    Square,
    /// What the generator of the virtual device puts out, as if its output
    /// were wired to the channel. Frequency, amplitude and offset are those
    /// of the generator then, not of the signal.
    Generator,
}

/// What a channel of the virtual device gets, in volts at the tip of a probe
/// that is what the channel is set to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct VirtualSignal {
    pub waveform: VirtualWaveform,
    /// In Hz.
    pub frequency: f64,
    /// From the lowest to the highest, in volts.
    pub amplitude: f64,
    /// Around which it is, in volts.
    pub offset: f64,
    /// The noise the samples have, in steps of the converter, RMS.
    pub noise: f32,
}

/// The noise of the samples of a 2C72 with nothing on its input, about.
pub const VIRTUAL_NOISE: f32 = 0.4;

impl VirtualSignal {
    /// What channel `channel_no` gets until it is told otherwise: a sine of
    /// 1 kHz and 2 V on channel 1, the generator on channel 2.
    pub fn default_of(channel_no: usize) -> Self {
        Self {
            waveform: if channel_no == 2 {
                VirtualWaveform::Generator
            } else {
                VirtualWaveform::Sine
            },
            frequency: 1000.0,
            amplitude: 2.0,
            offset: 0.0,
            noise: VIRTUAL_NOISE,
        }
    }
}
