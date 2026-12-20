//! What a device can be set to, for a program to offer that and no more.

use super::{Coupling, DmmFunction, Firmware, Slope, openosc};

/// What the scope of a device has. The steps are those that the device
/// takes: hantek2xx2-fw sets another value to the nearest, OpenOSC refuses
/// one of V/div.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Capabilities {
    /// The divisions that the screen is wide. It is 8 high.
    pub time_divisions: f64,
    /// How far the middle of the screen can be from the trigger, in
    /// divisions.
    pub time_offset_divisions: f64,
    /// The counts of a point to a division. V/div is that of the settings:
    /// the volts of a count are in each preamble, as they were calibrated.
    pub counts_per_division: f64,
    /// That is so nearly: the preambles have the gain and the zero of each
    /// channel and V/div.
    pub calibrated_counts: bool,
    /// The steps of a vertical position to a division.
    pub offset_steps_per_division: f64,
    /// V/div at the input, without the probe.
    pub scales: &'static [f64],
    /// s/div.
    pub time_scales: &'static [f64],
    pub probes: &'static [u32],
    pub couplings: &'static [Coupling],
    pub slopes: &'static [Slope],
    /// The roll mode is there from this s/div on.
    pub roll_from: f64,
    /// The device rolls by itself from there on, with the auto sweep only,
    /// and the roll mode is whether it may.
    pub rolls_by_itself: bool,
    /// The keys of the device work while a program captures: the settings
    /// may change without it.
    pub keys_while_capturing: bool,
    /// The remote mode can be turned on for more captures a second: see
    /// [`super::Instrument::set_remote`]. The keys are locked in it.
    pub remote_mode: bool,
    /// [`super::TimeMode::Xy`] is there.
    pub xy: bool,
    /// A channel has a bandwidth limit of 20 MHz.
    pub bandwidth_limit: bool,
    /// The highest sample rates with one channel on that can be set, in
    /// Sa/s, the fastest first: see
    /// [`super::Instrument::set_max_sample_rate`]. None if it cannot.
    pub max_sample_rates: &'static [f64],
    /// The interleaved sampling can be turned off: see
    /// [`super::Instrument::set_interleave`].
    pub interleave: bool,
    /// The methods for the multimeter and for the generator are for this
    /// device. One that has either may still be without them here.
    pub multimeter: bool,
    pub generator: bool,
    /// The functions of the multimeter that can be set from here. The
    /// device may be in another that was chosen at it.
    pub dmm_functions: &'static [DmmFunction],
    /// The calibration record of the FPGA can be read: see
    /// [`super::Instrument::calibration_record`].
    pub calibration_record: bool,
}

impl Capabilities {
    pub fn of(firmware: Firmware) -> &'static Self {
        match firmware {
            Firmware::Hantek2xx2 => &HANTEK2XX2,
            Firmware::OpenOsc => &OPENOSC,
        }
    }
}

const HANTEK2XX2: Capabilities = Capabilities {
    time_divisions: 12.0,
    time_offset_divisions: 9.0,
    counts_per_division: 25.0,
    calibrated_counts: false,
    offset_steps_per_division: 25.0,
    scales: &[0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0],
    time_scales: &[
        5e-9, 1e-8, 2e-8, 5e-8, 1e-7, 2e-7, 5e-7, 1e-6, 2e-6, 5e-6, 1e-5, 2e-5, 5e-5, 1e-4, 2e-4,
        5e-4, 1e-3, 2e-3, 5e-3, 1e-2, 2e-2, 5e-2, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0,
        100.0, 200.0, 500.0,
    ],
    probes: &[1, 10, 100, 1000],
    couplings: &[Coupling::Dc, Coupling::Ac, Coupling::Ground],
    slopes: &[Slope::Rising, Slope::Falling, Slope::Either],
    roll_from: 0.1,
    rolls_by_itself: false,
    keys_while_capturing: false,
    remote_mode: true,
    xy: true,
    bandwidth_limit: true,
    // 500 MHz / 2, / 2.5, / 3.5 and / 6.5: the firmware's `RateLimit`.
    max_sample_rates: &[250e6, 200e6, 1e9 / 7.0, 1e9 / 13.0],
    interleave: true,
    multimeter: true,
    generator: true,
    dmm_functions: &[
        DmmFunction::DcVolts,
        DmmFunction::AcVolts,
        DmmFunction::DcMillivolts,
        DmmFunction::DcAmperes,
        DmmFunction::AcAmperes,
        DmmFunction::DcMilliamperes,
        DmmFunction::AcMilliamperes,
        DmmFunction::Resistance,
        DmmFunction::Continuity,
        DmmFunction::Diode,
        DmmFunction::Capacitance,
    ],
    calibration_record: true,
};

const OPENOSC: Capabilities = Capabilities {
    time_divisions: openosc::TIME_DIVISIONS,
    time_offset_divisions: 5.0,
    counts_per_division: 80.0 / 3.0,
    calibrated_counts: true,
    offset_steps_per_division: 20.0,
    scales: &[0.02, 0.04, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 2.5, 5.0, 10.0],
    time_scales: &[
        1e-8, 2.5e-8, 5e-8, 1e-7, 2.5e-7, 5e-7, 1e-6, 2e-6, 5e-6, 1e-5, 2e-5, 5e-5, 1e-4, 2e-4,
        5e-4, 1e-3, 2e-3, 5e-3, 1e-2, 2e-2, 5e-2, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0,
    ],
    probes: &[1, 10, 20, 50, 100, 200, 500, 1000, 10000],
    couplings: &[Coupling::Dc, Coupling::Ac],
    slopes: &[Slope::Rising, Slope::Falling],
    roll_from: openosc::ROLL_FROM,
    rolls_by_itself: true,
    keys_while_capturing: true,
    remote_mode: false,
    xy: false,
    bandwidth_limit: false,
    max_sample_rates: &[],
    interleave: false,
    multimeter: true,
    generator: false,
    // The temperature is refused from a program: it is chosen at the
    // device, where the thermocouple is set too.
    dmm_functions: &[
        DmmFunction::DcVolts,
        DmmFunction::AcVolts,
        DmmFunction::DcMillivolts,
        DmmFunction::AcMillivolts,
        DmmFunction::DcAmperes,
        DmmFunction::AcAmperes,
        DmmFunction::DcMilliamperes,
        DmmFunction::AcMilliamperes,
        DmmFunction::Resistance,
        DmmFunction::Continuity,
        DmmFunction::Diode,
        DmmFunction::Capacitance,
    ],
    calibration_record: false,
};
