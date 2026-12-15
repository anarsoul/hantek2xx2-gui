//! Values as they are told: with their units, and as many digits as are
//! of use.

use std::fmt::Display;

use hantek2xx2_lib::device::cfg::{Probe, Scale};

use crate::settings::probe_factor;

/// A time to wait, the way one says it: "15 s", "5 min 07 s", "4 h 16 min".
pub fn format_wait(secs: f64) -> String {
    let secs = secs.max(0.0).round() as u64;
    if secs < 60 {
        format!("{} s", secs)
    } else if secs < 3600 {
        format!("{} min {:02} s", secs / 60, secs % 60)
    } else {
        format!("{} h {:02} min", secs / 3600, secs % 3600 / 60)
    }
}

/// Turns the library's identifier-like names (`mv500`, `us20`) into `500 mV`,
/// `20 µs`.
pub fn pretty_unit(value: &impl Display) -> String {
    let raw = value.to_string();
    let split = raw.find(|c: char| c.is_ascii_digit()).unwrap_or(raw.len());
    let (unit, number) = raw.split_at(split);
    let unit = match unit {
        "mv" => "mV",
        "v" => "V",
        "ns" => "ns",
        "us" => "µs",
        "ms" => "ms",
        "s" => "s",
        _ => return raw,
    };
    format!("{} {}", number, unit)
}

/// What a division of a channel is worth with its probe, the way the device
/// shows it: `10 V` for 1 V with a x10 probe.
pub fn format_scale(scale: &Scale, probe: &Probe) -> String {
    let millivolts = (scale.raw_value() * probe_factor(probe) * 1000.0).round() as u64;
    match millivolts {
        0..1_000 => format!("{} mV", millivolts),
        1_000..1_000_000 => format!("{} V", millivolts / 1_000),
        _ => format!("{} kV", millivolts / 1_000_000),
    }
}

/// Volts as millivolts below 1 V, with two decimals below 10 V and with one
/// above. The range is chosen by the value as it is rounded: 0.9996 V is
/// `1.00 V`, not `1000 mV`, so that a value that wavers at the bound does
/// not jump between the two.
pub fn format_volts(volts: f32) -> String {
    let abs = volts.abs();
    if (abs * 1000.0).round() < 1000.0 {
        format!("{:.0} mV", volts * 1000.0)
    } else if (abs * 100.0).round() < 1000.0 {
        format!("{:.2} V", volts)
    } else {
        format!("{:.1} V", volts)
    }
}

/// Formats a value in a base unit with a fitting prefix and four significant
/// digits: `0.0123` V as `12.30 mV`. The prefix and the decimals are chosen
/// by the value rounded to those digits: 99999.9 Hz is `100.0 kHz`, not
/// `100.00 kHz`.
pub fn format_si(value: f64, unit: &str) -> String {
    let value = round_to_digits(value, 4);
    const PREFIXES: [(f64, &str); 6] = [
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
    ];
    let abs = value.abs();
    let (factor, prefix) = PREFIXES
        .iter()
        .find(|(factor, _)| abs >= *factor)
        .copied()
        .unwrap_or(if abs == 0.0 { (1.0, "") } else { (1e-9, "n") });
    let scaled = value / factor;
    let decimals = if scaled.abs() >= 100.0 {
        1
    } else if scaled.abs() >= 10.0 {
        2
    } else {
        3
    };
    format!("{:.*} {}{}", decimals, scaled, prefix, unit)
}

/// `value` rounded to `digits` significant digits.
fn round_to_digits(value: f64, digits: i32) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    let magnitude = value.abs().log10().floor() as i32;
    // Multiplied by a power of ten, not divided by one below 1, which is
    // not exact in binary.
    let exponent = digits - 1 - magnitude;
    if exponent >= 0 {
        let scale = 10f64.powi(exponent);
        (value * scale).round() / scale
    } else {
        let step = 10f64.powi(-exponent);
        (value / step).round() * step
    }
}

/// What is typed for volts: `0.5`, `500 mV`, `500m`, `-1.2 V`, `2 kV`. A
/// number alone is volts.
pub fn parse_volts(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_suffix(['V', 'v']).unwrap_or(text).trim_end();
    let (number, factor) = if let Some(number) = text.strip_suffix('m') {
        (number, 1e-3)
    } else if let Some(number) = text.strip_suffix(['k', 'K']) {
        (number, 1e3)
    } else {
        (text, 1.0)
    };
    let volts = number.trim().parse::<f64>().ok()? * factor;
    volts.is_finite().then_some(volts)
}

/// A value of the math trace: volts, or volts squared.
pub fn format_math(value: f32, unit: &str) -> String {
    if unit == "V" {
        return format_volts(value);
    }
    // Chosen by the value as it is rounded, as in `format_volts`.
    let abs = value.abs();
    let decimals = if (abs * 100.0).round() >= 10000.0 {
        0
    } else if (abs * 10000.0).round() >= 10000.0 {
        2
    } else {
        4
    };
    format!("{:.*} {}", decimals, value, unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volts_typed() {
        assert_eq!(parse_volts("0.5"), Some(0.5));
        assert_eq!(parse_volts(" 500 mV "), Some(0.5));
        assert_eq!(parse_volts("500m"), Some(0.5));
        assert_eq!(parse_volts("-1.2 V"), Some(-1.2));
        assert_eq!(parse_volts("2 kV"), Some(2000.0));
        assert_eq!(parse_volts("3v"), Some(3.0));
        assert_eq!(parse_volts("volts"), None);
        assert_eq!(parse_volts("inf"), None);
        assert_eq!(parse_volts(""), None);
        // What is told is taken back as it was.
        assert_eq!(parse_volts(&format_volts(3.04)), Some(3.04));
        assert_eq!(parse_volts(&format_volts(-0.12)), Some(-0.12));
    }

    #[test]
    fn volts_at_the_bounds_of_their_ranges() {
        assert_eq!(format_volts(0.9994), "999 mV");
        assert_eq!(format_volts(0.9996), "1.00 V");
        assert_eq!(format_volts(1.0004), "1.00 V");
        assert_eq!(format_volts(-0.9996), "-1.00 V");
        assert_eq!(format_volts(9.994), "9.99 V");
        assert_eq!(format_volts(9.996), "10.0 V");
        assert_eq!(format_math(0.99999, "V²"), "1.00 V²");
        assert_eq!(format_math(99.996, "V²"), "100 V²");
    }

    #[test]
    fn si_at_the_bounds_of_prefixes_and_decimals() {
        assert_eq!(format_si(0.0123, "V"), "12.30 mV");
        assert_eq!(format_si(99_999.9, "Hz"), "100.0 kHz");
        assert_eq!(format_si(100_000.4, "Hz"), "100.0 kHz");
        assert_eq!(format_si(9.9996, "Hz"), "10.00 Hz");
        assert_eq!(format_si(999.96, "Hz"), "1.000 kHz");
        assert_eq!(format_si(0.99996e-6, "s"), "1.000 µs");
        assert_eq!(format_si(-99_999.9, "Hz"), "-100.0 kHz");
        assert_eq!(format_si(0.0, "Hz"), "0.000 Hz");
    }

    #[test]
    fn scales_with_probes() {
        assert_eq!(format_scale(&Scale::mv10, &Probe::X1), "10 mV");
        assert_eq!(format_scale(&Scale::mv100, &Probe::X10), "1 V");
        assert_eq!(format_scale(&Scale::v1, &Probe::X10), "10 V");
        assert_eq!(format_scale(&Scale::mv500, &Probe::X100), "50 V");
        assert_eq!(format_scale(&Scale::v1, &Probe::X1000), "1 kV");
        assert_eq!(format_scale(&Scale::v10, &Probe::X1000), "10 kV");
    }

    #[test]
    fn waits() {
        assert_eq!(format_wait(15.4), "15 s");
        assert_eq!(format_wait(307.2), "5 min 07 s");
        assert_eq!(format_wait(15360.25), "4 h 16 min");
    }
}
