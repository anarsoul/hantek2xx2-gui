//! What the controls let choose, with the names that the presets and the
//! MCP server know them by, and the steps of V/div and of the time base.

use hantek2xx2_lib::instrument::{self, Capabilities, DmmFunction, Mode, Waveform};
use strum::IntoEnumIterator;
use strum_macros::{Display, EnumIter, EnumString, VariantNames};

use crate::settings::probe_factor;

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

/// Whether `steps` has this one, but for how it was worked out.
fn has(steps: &[f64], value: f64) -> bool {
    steps.iter().any(|step| (step / value - 1.0).abs() < 1e-3)
}

impl Coupling {
    /// As the library has it.
    pub fn library(&self) -> instrument::Coupling {
        match self {
            Self::AC => instrument::Coupling::Ac,
            Self::DC => instrument::Coupling::Dc,
            Self::GND => instrument::Coupling::Ground,
        }
    }
}

impl TriggerSlope {
    /// As the library has it.
    pub fn library(&self) -> instrument::Slope {
        match self {
            Self::Rising => instrument::Slope::Rising,
            Self::Falling => instrument::Slope::Falling,
            Self::Both => instrument::Slope::Either,
        }
    }
}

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

    /// Those that a device with `can` has.
    pub fn offered(can: &'static Capabilities) -> impl Iterator<Item = Coupling> {
        Self::iter().filter(|it| can.couplings.contains(&it.library()))
    }
}

#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum Probe {
    /// 1:1 probe
    X1,
    /// 10:1 probe
    X10,
    /// 20:1 probe
    X20,
    /// 50:1 probe
    X50,
    /// 100:1 probe
    X100,
    /// 200:1 probe
    X200,
    /// 500:1 probe
    X500,
    /// 1000:1 probe
    X1000,
    /// 10000:1 probe
    X10000,
}

impl Probe {
    pub fn my_iter() -> impl Iterator<Item = Probe> {
        Self::iter()
    }

    /// Those that a device with `can` has.
    pub fn offered(can: &'static Capabilities) -> impl Iterator<Item = Probe> {
        Self::iter().filter(|it| can.probes.contains(&(probe_factor(it) as u32)))
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum Scale {
    mv10,
    mv20,
    mv40,
    mv50,
    mv100,
    mv200,
    mv500,
    v1,
    v2,
    v2_5,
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

    /// Those that a device with `can` has, the smallest first.
    pub fn offered(can: &'static Capabilities) -> impl Iterator<Item = Scale> {
        Self::iter().filter(|it| has(can.scales, f64::from(it.raw_value())))
    }

    pub fn raw_value(&self) -> f32 {
        match self {
            Self::mv10 => 0.01,
            Self::mv20 => 0.02,
            Self::mv40 => 0.04,
            Self::mv50 => 0.05,
            Self::mv100 => 0.1,
            Self::mv200 => 0.2,
            Self::mv500 => 0.5,
            Self::v1 => 1.0,
            Self::v2 => 2.0,
            Self::v2_5 => 2.5,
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
    ns25,
    ns50,
    ns100,
    ns200,
    ns250,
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

    /// Those that a device with `can` has, the fastest first.
    pub fn offered(can: &'static Capabilities) -> impl Iterator<Item = TimeScale> {
        Self::iter().filter(|it| has(can.time_scales, it.secs_per_div()))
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

/// The highest sample rate of the device with one channel on, in MSa/s:
/// one for each grade of its ADC, the AD9288, and one above them all.
#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
pub enum MaxSampleRate {
    msa250,
    msa200,
    msa142_9,
    msa76_9,
}

impl MaxSampleRate {
    pub fn my_iter() -> impl Iterator<Item = MaxSampleRate> {
        Self::iter()
    }

    /// Those that a device with `can` has, the fastest first.
    pub fn offered(can: &'static Capabilities) -> impl Iterator<Item = MaxSampleRate> {
        Self::iter().filter(|it| has(can.max_sample_rates, it.rate()))
    }

    /// In Sa/s, as the device has it: 500 MHz divided by a whole number,
    /// twice that with the two halves of the ADC.
    pub fn rate(&self) -> f64 {
        match self {
            Self::msa250 => 250e6,
            Self::msa200 => 200e6,
            Self::msa142_9 => 1e9 / 7.0,
            Self::msa76_9 => 1e9 / 13.0,
        }
    }

    /// As the control shows it.
    pub fn label(&self) -> &'static str {
        match self {
            Self::msa250 => "250 MSa/s (over spec)",
            Self::msa200 => "200 MSa/s",
            Self::msa142_9 => "142.9 MSa/s",
            Self::msa76_9 => "76.9 MSa/s",
        }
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

    /// Those that a device with `can` has.
    pub fn offered(can: &'static Capabilities) -> impl Iterator<Item = TriggerSlope> {
        Self::iter().filter(|it| can.slopes.contains(&it.library()))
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
    /// The arbitrary waveform loaded over the remote control
    Arb,
    /// The arbitrary waveforms that the stock firmware saved
    Arb1,
    Arb2,
    Arb3,
    Arb4,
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

    /// The waveforms that can be chosen here: those of which the shape is
    /// known. The arbitrary ones are shown when the device has one.
    pub fn my_iter() -> impl Iterator<Item = AwgType> {
        Self::iter().filter(|waveform| !waveform.is_arbitrary())
    }

    pub fn is_arbitrary(&self) -> bool {
        matches!(
            self,
            Self::Arb | Self::Arb1 | Self::Arb2 | Self::Arb3 | Self::Arb4
        )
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
    /// OpenOSC only.
    AcMv,
    DcV,
    AcV,
    Capacitance,
    Resistance,
    Continuity,
    Diode,
    /// OpenOSC only, and chosen at the device.
    Temperature,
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
            Self::AcMv => DmmFunction::AcMillivolts,
            Self::DcV => DmmFunction::DcVolts,
            Self::AcV => DmmFunction::AcVolts,
            Self::Capacitance => DmmFunction::Capacitance,
            Self::Resistance => DmmFunction::Resistance,
            Self::Continuity => DmmFunction::Continuity,
            Self::Diode => DmmFunction::Diode,
            Self::Temperature => DmmFunction::Temperature,
        }
    }

    pub fn of(function: DmmFunction) -> Self {
        match function {
            DmmFunction::AcAmperes => Self::AcA,
            DmmFunction::DcAmperes => Self::DcA,
            DmmFunction::AcMilliamperes => Self::AcMa,
            DmmFunction::DcMilliamperes => Self::DcMa,
            DmmFunction::DcMillivolts => Self::DcMv,
            DmmFunction::AcMillivolts => Self::AcMv,
            DmmFunction::DcVolts => Self::DcV,
            DmmFunction::AcVolts => Self::AcV,
            DmmFunction::Capacitance => Self::Capacitance,
            DmmFunction::Resistance => Self::Resistance,
            DmmFunction::Continuity => Self::Continuity,
            DmmFunction::Diode => Self::Diode,
            DmmFunction::Temperature => Self::Temperature,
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
            Self::Arb => Waveform::Arbitrary,
            Self::Arb1 => Waveform::Arb1,
            Self::Arb2 => Waveform::Arb2,
            Self::Arb3 => Waveform::Arb3,
            Self::Arb4 => Waveform::Arb4,
        }
    }

    pub fn of(waveform: Waveform) -> Self {
        match waveform {
            Waveform::Square => Self::Square,
            Waveform::Ramp => Self::Ramp,
            Waveform::Sine => Self::Sin,
            Waveform::Trapezoid => Self::Trap,
            Waveform::Arbitrary => Self::Arb,
            Waveform::Arb1 => Self::Arb1,
            Waveform::Arb2 => Self::Arb2,
            Waveform::Arb3 => Self::Arb3,
            Waveform::Arb4 => Self::Arb4,
        }
    }
}

/// Up to what frequency the inputs of a channel let a signal through with
/// the bandwidth limit on, in Hz, whatever the model.
pub const BANDWIDTH_LIMITED_HZ: f64 = 20e6;

/// Up to what frequency the inputs of a model let a signal through, in Hz:
/// the model as the device names it, `2C72`. That of the wider one if the name
/// does not tell, and `None` for one that it is not known of, the ZT703S
/// and ZT706S.
///
/// The device does not filter beyond that. For a slower time base it takes
/// every so-manieth sample and leaves the others out, it does not take
/// their mean: whatever the signal has above half of the sample rate is in
/// the capture, as something of a lower frequency.
pub fn model_bandwidth_hz(model: &str) -> Option<f64> {
    if model.contains("ZT") {
        None
    } else if model.ends_with("42") {
        Some(40e6)
    } else {
        Some(70e6)
    }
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
        assert!(close(TimeScale::ns250, 250e-9));
    }

    #[test]
    fn all_a_device_has_is_offered() {
        use hantek2xx2_lib::instrument::Firmware;
        for firmware in [Firmware::Hantek2xx2, Firmware::OpenOsc] {
            let can = Capabilities::of(firmware);
            assert_eq!(Scale::offered(can).count(), can.scales.len());
            assert_eq!(TimeScale::offered(can).count(), can.time_scales.len());
            assert_eq!(Probe::offered(can).count(), can.probes.len());
            assert_eq!(Coupling::offered(can).count(), can.couplings.len());
            assert_eq!(TriggerSlope::offered(can).count(), can.slopes.len());
        }
        // In order: the buttons and the wheel go through them.
        let scales: Vec<f32> = Scale::my_iter().map(|scale| scale.raw_value()).collect();
        assert!(scales.is_sorted());
        let times: Vec<f64> = TimeScale::my_iter().map(|it| it.secs_per_div()).collect();
        assert!(times.is_sorted());
    }
}
