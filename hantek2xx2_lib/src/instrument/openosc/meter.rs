//! The multimeter of OpenOSC: a meter of its own in the device, which the
//! firmware talks to over a serial line and reads about three times a
//! second.
//!
//! Its commands are those of hantek2xx2-fw, but for `SYST:DMM:READ?`, of
//! which OpenOSC has `SYST:DMM:RES?`: the function as a number, the value,
//! and the range as its place in a table, the range's digits not. Those are
//! taken from `src/measurement/dmm/ranges.cpp` of the firmware here. The
//! meter's screen has five digits, of which leading zeros are blank.
//!
//! In the parallel mode, which [`super::super::Instrument::set_mode`] turns
//! on, the commands of the meter that are no `SYST:DMM:...` are to have
//! `DMM:` in front.

use crate::instrument::{DmmFunction, DmmReading};

/// The meter answers `1E+9` to `MEAS?` for a reading over the range, as
/// the meters of OWON whose commands it has.
pub(in crate::instrument) const OVERLOAD: f64 = 1e9;
/// The digits of the screen.
const PLACES: u32 = 5;
/// The most that the five digits show.
const MOST: f64 = 99_999.0;

/// The meter that the model has: `DMM=` of `SYST:CAP?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::instrument) enum Meter {
    /// The ZT703S.
    Counts25000,
    /// The ZT706S.
    Counts66000,
}

impl Meter {
    pub fn of(counts: Option<&str>) -> Self {
        match counts {
            Some("66000") => Self::Counts66000,
            _ => Self::Counts25000,
        }
    }

    /// The ranges of a function, in the order that `SYST:DMM:RES?` counts
    /// them from 1. None for a function without ranges.
    fn ranges(self, function: DmmFunction) -> &'static [Range] {
        use DmmFunction::*;
        let zt706s = self == Self::Counts66000;
        match function {
            DcVolts if zt706s => ZT706S_VOLTS_DC,
            DcVolts => ZT703S_VOLTS_DC,
            AcVolts if zt706s => ZT706S_VOLTS_AC,
            AcVolts => ZT703S_VOLTS_AC,
            DcMillivolts | AcMillivolts if zt706s => ZT706S_MILLIVOLTS,
            DcMillivolts | AcMillivolts => ZT703S_MILLIVOLTS,
            DcAmperes | AcAmperes if zt706s => ZT706S_AMPERES,
            DcAmperes | AcAmperes => ZT703S_AMPERES,
            DcMilliamperes | AcMilliamperes if zt706s => ZT706S_MILLIAMPERES,
            DcMilliamperes | AcMilliamperes => ZT703S_MILLIAMPERES,
            Resistance if zt706s => ZT706S_RESISTANCE,
            Resistance => ZT703S_RESISTANCE,
            Capacitance => CAPACITANCE,
            Continuity | Diode | Temperature => &[],
        }
    }
}

/// How a range is shown: the unit, with its prefix, and the digits after
/// the point.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Range {
    unit: &'static str,
    decimals: u32,
    /// The most that is read in it, in the unit without a prefix.
    most: f64,
}

const fn range(unit: &'static str, decimals: u32, most: f64) -> Range {
    Range {
        unit,
        decimals,
        most,
    }
}

const CAPACITANCE: &[Range] = &[
    range("nF", 3, 9.999e-9),
    range("nF", 2, 99.99e-9),
    range("nF", 1, 999.9e-9),
    range("uF", 3, 9.999e-6),
    range("uF", 2, 99.99e-6),
    range("uF", 1, 999.9e-6),
    range("mF", 3, 9.999e-3),
    range("mF", 2, 99.99e-3),
];
const ZT703S_VOLTS_DC: &[Range] = &[
    range("V", 4, 2.5),
    range("V", 3, 25.0),
    range("V", 2, 250.0),
    range("V", 1, 1000.0),
];
const ZT703S_VOLTS_AC: &[Range] = &[
    range("V", 4, 2.5),
    range("V", 3, 25.0),
    range("V", 2, 250.0),
    range("V", 1, 750.0),
];
const ZT703S_MILLIVOLTS: &[Range] = &[range("mV", 3, 0.025), range("mV", 2, 0.25)];
const ZT703S_AMPERES: &[Range] = &[range("A", 4, 2.5), range("A", 3, 10.0)];
const ZT703S_MILLIAMPERES: &[Range] = &[range("mA", 3, 0.025), range("mA", 2, 0.25)];
const ZT703S_RESISTANCE: &[Range] = &[
    range("Ohm", 2, 250.0),
    range("kOhm", 4, 2.5e3),
    range("kOhm", 3, 25e3),
    range("kOhm", 2, 250e3),
    range("MOhm", 4, 2.5e6),
    range("MOhm", 3, 25e6),
    range("MOhm", 1, 250e6),
];
const ZT706S_VOLTS_DC: &[Range] = &[
    range("V", 4, 6.6),
    range("V", 3, 66.0),
    range("V", 2, 660.0),
    range("V", 1, 1000.0),
];
const ZT706S_VOLTS_AC: &[Range] = &[
    range("V", 4, 6.6),
    range("V", 3, 66.0),
    range("V", 2, 660.0),
    range("V", 1, 750.0),
];
const ZT706S_MILLIVOLTS: &[Range] = &[range("mV", 3, 0.066), range("mV", 2, 0.66)];
const ZT706S_AMPERES: &[Range] = &[range("A", 4, 6.6), range("A", 3, 10.0)];
const ZT706S_MILLIAMPERES: &[Range] = &[range("mA", 3, 0.066), range("mA", 2, 0.66)];
const ZT706S_RESISTANCE: &[Range] = &[
    range("Ohm", 2, 660.0),
    range("kOhm", 4, 6.6e3),
    range("kOhm", 3, 66e3),
    range("kOhm", 2, 660e3),
    range("MOhm", 4, 6.6e6),
    range("MOhm", 3, 66e6),
];

/// How the functions without ranges are shown. A guess, as the emulator
/// of the firmware shows them: the firmware takes the digits from the
/// meter.
const CONTINUITY: Range = range("Ohm", 1, 250.0);
const DIODE: Range = range("V", 4, 2.5);
const TEMPERATURE: Range = range("°C", 1, 9999.0);

/// The prefix and the unit of a unit as the firmware writes it.
fn unit(unit: &str) -> (i32, &str) {
    match unit {
        "mV" => (-3, "V"),
        "mA" => (-3, "A"),
        "kOhm" => (3, "Ohm"),
        "MOhm" => (6, "Ohm"),
        "nF" => (-9, "F"),
        "uF" => (-6, "F"),
        "mF" => (-3, "F"),
        unit => (0, unit),
    }
}

/// The line that [`reading`] takes the reply to.
pub(in crate::instrument) const READING: &str = "SYST:DMM:RES?;DMM:MEAS?";

/// The function in the first field of `SYST:DMM:RES?`, by the numbers of
/// `dmm::Function` of the firmware: `Some(None)` for `Unknown`, before the
/// meter has sent a reading, and `None` for a reply that is none.
pub(in crate::instrument) fn function(result: &str) -> Option<Option<DmmFunction>> {
    use DmmFunction::*;
    let number: usize = result.split(',').next()?.trim().parse().ok()?;
    const UNKNOWN: usize = 13;
    if number == UNKNOWN {
        return Some(None);
    }
    [
        DcVolts,
        AcVolts,
        Resistance,
        Continuity,
        Diode,
        Capacitance,
        DcAmperes,
        AcAmperes,
        DcMillivolts,
        AcMillivolts,
        DcMilliamperes,
        AcMilliamperes,
        Temperature,
    ]
    .get(number)
    .copied()
    .map(Some)
}

/// The reading of the reply to [`READING`]: `SYST:DMM:RES?` is
/// `<function>,<value>,<health>,<secondary>,<secondary quantity>,<range>,
/// <auto>,<hold>,<relative>,<sequence>,<time>`, with the range counted
/// from 1 and 0 where there is none, and auto -1 where the meter has
/// none. `MEAS?` is the value, or [`OVERLOAD`].
pub(in crate::instrument) fn reading(meter: Meter, reply: &str) -> Option<DmmReading> {
    let (result, value) = reply.split_once(';')?;
    let fields: Vec<&str> = result.split(',').map(str::trim).collect();
    let function = function(result)??;
    let [_, _, _, _, _, range, auto, hold, relative, ..] = fields[..] else {
        return None;
    };
    let value: f64 = value.trim().parse().ok()?;
    let value = (value < OVERLOAD).then_some(value);
    let ranges = meter.ranges(function);
    let shown = match function {
        DmmFunction::Continuity => CONTINUITY,
        DmmFunction::Diode => DIODE,
        DmmFunction::Temperature => TEMPERATURE,
        // The range that the meter tells, or else the first that the
        // value is in, as the firmware chooses one.
        _ => match range.parse::<usize>().ok().and_then(|it| it.checked_sub(1)) {
            Some(index) => *ranges.get(index)?,
            None => *ranges
                .iter()
                .find(|range| value.is_some_and(|value| value.abs() <= range.most))
                .or(ranges.last())?,
        },
    };
    let (prefix, unit) = unit(shown.unit);
    let digits = value.and_then(|value| {
        let digits = (value.abs() * 10f64.powi(shown.decimals as i32 - prefix)).round();
        (digits <= MOST).then_some(digits as u32)
    });
    let mut flags = Vec::new();
    use DmmFunction::*;
    match function {
        AcVolts | AcMillivolts | AcAmperes | AcMilliamperes => flags.push("AC"),
        DcVolts | DcMillivolts | DcAmperes | DcMilliamperes => flags.push("DC"),
        Diode => flags.push("DIOD"),
        Continuity => flags.push("CONT"),
        Resistance | Capacitance | Temperature => {}
    }
    for (on, flag) in [
        (auto == "1", "AUTO"),
        (hold == "1", "HOLD"),
        (relative == "1", "REL"),
    ] {
        if on {
            flags.push(flag);
        }
    }
    Some(DmmReading {
        digits,
        negative: value.is_some_and(|value| value < 0.0) && digits != Some(0),
        decimals: shown.decimals,
        places: PLACES,
        leading_zeros: false,
        prefix,
        unit: unit.to_string(),
        flags: flags.into_iter().map(str::to_string).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reply to [`READING`], as the emulator of the firmware gave them.
    fn read(meter: Meter, result: &str, value: &str) -> DmmReading {
        reading(meter, &format!("{result};{value}")).unwrap()
    }

    #[test]
    fn functions() {
        let function = |reply| function(reply).unwrap();
        assert_eq!(
            function("0,5.012e+0,0,NAN,0,2,1,0,0,2,1521000"),
            Some(DmmFunction::DcVolts)
        );
        assert_eq!(
            function("9,NAN,0,NAN,0,2,1,0,0,28,9753000"),
            Some(DmmFunction::AcMillivolts)
        );
        assert_eq!(
            function("12,2.3e+1,0,NAN,0,0,-1,0,0,1,1"),
            Some(DmmFunction::Temperature)
        );
        assert_eq!(function("13,NAN,1,NAN,0,0,-1,0,0,0,0"), None);
        assert_eq!(super::function("14,NAN"), None);
        assert_eq!(super::function("NAN"), None);
    }

    #[test]
    fn readings_in_their_ranges() {
        let volts = read(
            Meter::Counts25000,
            "0,5.012e+0,0,NAN,0,2,1,0,0,9,1",
            "5.012e+0",
        );
        assert_eq!(
            (volts.digits, volts.decimals, volts.prefix),
            (Some(5012), 3, 0)
        );
        assert_eq!(volts.unit, "V");
        assert_eq!(volts.flags, ["DC", "AUTO"]);
        assert_eq!((volts.places, volts.leading_zeros), (5, false));
        assert_eq!(volts.value(), Some(5.012));

        let ohms = read(
            Meter::Counts25000,
            "2,4.712e+3,0,NAN,0,3,1,0,0,25,1",
            "4.712e+3",
        );
        assert_eq!(
            (ohms.digits, ohms.decimals, ohms.prefix),
            (Some(4712), 3, 3)
        );
        assert_eq!(ohms.unit, "Ohm");

        let farads = read(Meter::Counts25000, "5,1e-6,0,NAN,0,4,1,1,0,53,1", "1e-6");
        assert_eq!(
            (farads.digits, farads.decimals, farads.prefix),
            (Some(1000), 3, -6)
        );
        assert!(farads.has("HOLD") && !farads.has("REL"));

        let relative = read(
            Meter::Counts25000,
            "0,-1.4998e+0,0,NAN,0,1,1,0,1,56,1",
            "-1.4998e+0",
        );
        assert_eq!((relative.digits, relative.decimals), (Some(14998), 4));
        assert!(relative.negative && relative.has("REL"));

        // The ZT706S has other ranges.
        let volts = read(
            Meter::Counts66000,
            "0,5.012e+0,0,NAN,0,1,1,0,0,9,1",
            "5.012e+0",
        );
        assert_eq!((volts.digits, volts.decimals), (Some(50120), 4));
        assert_eq!(volts.value(), Some(5.012));
    }

    #[test]
    fn readings_without_a_range() {
        let diode = read(
            Meter::Counts25000,
            "4,6.119e-1,0,NAN,0,0,-1,0,0,37,1",
            "6.119e-1",
        );
        assert_eq!(
            (diode.digits, diode.decimals, diode.prefix),
            (Some(6119), 4, 0)
        );
        assert_eq!(diode.flags, ["DIOD"]);
        let continuity = read(
            Meter::Counts25000,
            "3,1.23e+1,0,NAN,0,0,-1,0,0,41,1",
            "1.23e+1",
        );
        assert_eq!((continuity.digits, continuity.decimals), (Some(123), 1));
        assert_eq!(continuity.unit, "Ohm");
        // A range that the meter does not tell is the first the value is
        // in.
        let amperes = read(
            Meter::Counts25000,
            "6,1.234e-1,0,NAN,0,0,0,0,0,1,1",
            "1.234e-1",
        );
        assert_eq!(
            (amperes.digits, amperes.decimals, amperes.prefix),
            (Some(1234), 4, 0)
        );
        assert!(!amperes.has("AUTO"));
    }

    #[test]
    fn overload() {
        let ohms = read(Meter::Counts25000, "2,NAN,0,NAN,0,3,1,0,0,29,1", "1E+9");
        assert_eq!((ohms.digits, ohms.value()), (None, None));
        assert_eq!((ohms.prefix, ohms.unit.as_str()), (3, "Ohm"));
        let continuity = read(Meter::Counts25000, "3,NAN,0,NAN,0,0,-1,0,0,38,1", "1E+9");
        assert_eq!(continuity.digits, None);
        assert!(!continuity.negative);
    }

    #[test]
    fn replies_that_are_not() {
        assert_eq!(reading(Meter::Counts25000, "0,5,0,NAN,0,2,1,0,0,9,1"), None);
        assert_eq!(reading(Meter::Counts25000, "0,5,0;5"), None);
        assert_eq!(
            reading(Meter::Counts25000, "13,NAN,1,NAN,0,0,-1,0,0,0,0;5"),
            None
        );
        // The range is one that the table has not.
        assert_eq!(
            reading(Meter::Counts25000, "0,5,0,NAN,0,9,1,0,0,9,1;5"),
            None
        );
    }
}
