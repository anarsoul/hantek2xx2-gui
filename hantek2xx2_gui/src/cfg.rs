//! What the controls let choose, with the names that the presets and the
//! MCP server know them by, and the steps of V/div and of the time base.

use hantek2xx2_lib::instrument::{DmmFunction, Mode, Waveform};
use strum::IntoEnumIterator;
use strum_macros::{Display, EnumIter, EnumString, VariantNames};

// The names are what the presets and the MCP server have.
#[allow(clippy::upper_case_acronyms)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum DeviceFunction {
    /// Oscilloscope
    Scope,
    /// Signal generator (2D42 and 2D72 only)
    AWG,
    /// Multimeter
    DMM,
}

impl DeviceFunction {}

// The names are what the presets and the MCP server have.
#[allow(clippy::upper_case_acronyms)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum Coupling {
    /// AC coupling: blocks the DC component
    AC,
    /// DC coupling
    DC,
    /// Input grounded
    GND,
}

impl Coupling {
    pub fn my_iter() -> impl Iterator<Item = Coupling> {
        Self::iter()
    }
}

#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum Probe {
    /// 1:1 probe
    X1,
    /// 10:1 probe
    X10,
    /// 100:1 probe
    X100,
    /// 1000:1 probe
    X1000,
}

impl Probe {
    pub fn my_iter() -> impl Iterator<Item = Probe> {
        Self::iter()
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum Scale {
    mv10,
    mv20,
    mv50,
    mv100,
    mv200,
    mv500,
    v1,
    v2,
    v5,
    v10,
    // v20,
    // v50,
    // v100,
}

impl Scale {
    pub fn my_iter() -> impl Iterator<Item = Scale> {
        Self::iter()
    }

    pub fn raw_value(&self) -> f32 {
        match self {
            Self::mv10 => 0.01,
            Self::mv20 => 0.02,
            Self::mv50 => 0.05,
            Self::mv100 => 0.1,
            Self::mv200 => 0.2,
            Self::mv500 => 0.5,
            Self::v1 => 1.0,
            Self::v2 => 2.0,
            Self::v5 => 5.0,
            Self::v10 => 10.0,
            // Self::V20 => ?,
            // Self::V50 => ?,
            // Self::V100 => ?,
        }
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum TimeScale {
    ns5,
    ns10,
    ns20,
    ns50,
    ns100,
    ns200,
    ns500,
    us1,
    us2,
    us5,
    us10,
    us20,
    us50,
    us100,
    us200,
    us500,
    ms1,
    ms2,
    ms5,
    ms10,
    ms20,
    ms50,
    ms100,
    ms200,
    ms500,
    s1,
    s2,
    s5,
    s10,
    s20,
    s50,
    s100,
    s200,
    s500,
}

impl TimeScale {
    pub fn my_iter() -> impl Iterator<Item = TimeScale> {
        Self::iter()
    }

    /// Seconds per horizontal division.
    pub fn secs_per_div(&self) -> f64 {
        // The names are the unit followed by the number: `us20`.
        let raw = self.to_string();
        let split = raw.find(|c: char| c.is_ascii_digit()).unwrap_or(raw.len());
        let (unit, number) = raw.split_at(split);
        let factor = match unit {
            "ns" => 1e-9,
            "us" => 1e-6,
            "ms" => 1e-3,
            _ => 1.0,
        };
        number.parse::<f64>().unwrap_or(1.0) * factor
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum TriggerSlope {
    /// Rising edge
    Rising,
    /// Falling edge
    Falling,
    /// Both edges
    Both,
}

impl TriggerSlope {
    pub fn my_iter() -> impl Iterator<Item = TriggerSlope> {
        Self::iter()
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum TriggerMode {
    /// Capture on a trigger, or without one if none occurs
    Auto,
    /// Capture only on a trigger
    Normal,
    /// Capture once on a trigger, then stop
    Single,
}

impl TriggerMode {
    pub fn my_iter() -> impl Iterator<Item = TriggerMode> {
        Self::iter()
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum AwgType {
    /// Square wave
    Square,
    /// Ramp (sawtooth or triangle)
    Ramp,
    /// Sine wave
    Sin,
    /// Trapezoid
    Trap,
}

impl AwgType {
    /// The highest frequency in Hz the device lets choose for this waveform.
    /// The lowest is 1 Hz for all of them.
    pub fn max_frequency(&self) -> u32 {
        match self {
            AwgType::Square => 10_000_000,
            AwgType::Ramp => 1_000_000,
            AwgType::Trap => 5_000_000,
            _ => 25_000_000,
        }
    }

    pub fn my_iter() -> impl Iterator<Item = AwgType> {
        Self::iter()
    }
}

/// What the multimeter measures. The order is the numbering of the device.
#[derive(Display, Debug, Clone, Copy, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum DmmMode {
    AcA,
    DcA,
    AcMa,
    DcMa,
    DcMv,
    DcV,
    AcV,
    Capacitance,
    Resistance,
    Continuity,
    Diode,
}

impl DmmMode {
    pub fn my_iter() -> impl Iterator<Item = DmmMode> {
        Self::iter()
    }
}

impl DeviceFunction {
    pub fn mode(&self) -> Mode {
        match self {
            Self::Scope => Mode::Scope,
            Self::AWG => Mode::Generator,
            Self::DMM => Mode::Multimeter,
        }
    }

    pub fn of(mode: Mode) -> Self {
        match mode {
            Mode::Scope => Self::Scope,
            Mode::Generator => Self::AWG,
            Mode::Multimeter => Self::DMM,
        }
    }
}

impl DmmMode {
    pub fn function(&self) -> DmmFunction {
        match self {
            Self::AcA => DmmFunction::AcAmperes,
            Self::DcA => DmmFunction::DcAmperes,
            Self::AcMa => DmmFunction::AcMilliamperes,
            Self::DcMa => DmmFunction::DcMilliamperes,
            Self::DcMv => DmmFunction::DcMillivolts,
            Self::DcV => DmmFunction::DcVolts,
            Self::AcV => DmmFunction::AcVolts,
            Self::Capacitance => DmmFunction::Capacitance,
            Self::Resistance => DmmFunction::Resistance,
            Self::Continuity => DmmFunction::Continuity,
            Self::Diode => DmmFunction::Diode,
        }
    }

    pub fn of(function: DmmFunction) -> Self {
        match function {
            DmmFunction::AcAmperes => Self::AcA,
            DmmFunction::DcAmperes => Self::DcA,
            DmmFunction::AcMilliamperes => Self::AcMa,
            DmmFunction::DcMilliamperes => Self::DcMa,
            DmmFunction::DcMillivolts => Self::DcMv,
            DmmFunction::DcVolts => Self::DcV,
            DmmFunction::AcVolts => Self::AcV,
            DmmFunction::Capacitance => Self::Capacitance,
            DmmFunction::Resistance => Self::Resistance,
            DmmFunction::Continuity => Self::Continuity,
            DmmFunction::Diode => Self::Diode,
        }
    }
}

impl AwgType {
    pub fn waveform(&self) -> Waveform {
        match self {
            Self::Square => Waveform::Square,
            Self::Ramp => Waveform::Ramp,
            Self::Sin => Waveform::Sine,
            Self::Trap => Waveform::Trapezoid,
        }
    }

    pub fn of(waveform: Waveform) -> Self {
        match waveform {
            Waveform::Square => Self::Square,
            Waveform::Ramp => Self::Ramp,
            Waveform::Sine => Self::Sin,
            Waveform::Trapezoid => Self::Trap,
        }
    }
}

/// Up to what frequency the inputs of a channel let a signal through with
/// the bandwidth limit on, in Hz, whatever the model.
pub const BANDWIDTH_LIMITED_HZ: f64 = 20e6;

/// Up to what frequency the inputs of a model let a signal through, in Hz:
/// the model as the device names it, `2C72`. That of the wider one if the name
/// does not tell.
///
/// The device does not filter beyond that. For a slower time base it takes
/// every so-manieth sample and leaves the others out, it does not take
/// their mean: whatever the signal has above half of the sample rate is in
/// the capture, as something of a lower frequency.
pub fn model_bandwidth_hz(model: &str) -> f64 {
    if model.ends_with("42") { 40e6 } else { 70e6 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_scales() {
        let close = |scale: TimeScale, secs: f64| (scale.secs_per_div() / secs - 1.0).abs() < 1e-9;
        assert!(close(TimeScale::ns5, 5e-9));
        assert!(close(TimeScale::us20, 20e-6));
        assert!(close(TimeScale::ms1, 1e-3));
        assert!(close(TimeScale::s500, 500.0));
    }
}
