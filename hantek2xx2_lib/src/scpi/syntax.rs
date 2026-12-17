//! How the firmware reads a line and writes a reply: the headers with
//! their short and long forms, the numbers with their units, and the
//! numbers of the replies. Taken from `src/scpi.rs` of hantek2xx2-fw as it
//! is there, so that the virtual device takes what the firmware takes,
//! refuses what it refuses and rounds as it rounds. Keep it in step with
//! the firmware; the tests at the end are the examples of its
//! `docs/scpi.md`.

use std::fmt;

/// Bytes of a line. A longer one is not executed.
pub(crate) const LINE: usize = 128;
/// Errors that are kept for `SYST:ERR?`.
pub(crate) const ERRORS: usize = 8;

pub(crate) const INVALID_CHARACTER: i16 = -101;
pub(crate) const DATA_TYPE: i16 = -104;
pub(crate) const MISSING_PARAMETER: i16 = -109;
pub(crate) const UNDEFINED_HEADER: i16 = -113;
pub(crate) const SUFFIX_OUT_OF_RANGE: i16 = -114;
pub(crate) const INVALID_UNIT: i16 = -131;
pub(crate) const CONFLICT: i16 = -221;
pub(crate) const OUT_OF_RANGE: i16 = -222;
pub(crate) const TOO_MUCH_DATA: i16 = -223;
pub(crate) const ILLEGAL_VALUE: i16 = -224;
pub(crate) const NO_DATA: i16 = -230;
pub(crate) const HARDWARE_MISSING: i16 = -241;
pub(crate) const CALIBRATION_FAILED: i16 = -340;
/// Of this device, as the positive ones are.
pub(crate) const NO_SIGNAL: i16 = 100;
pub(crate) const QUEUE_OVERFLOW: i16 = -350;

/// The text of an error, as the SCPI standard has it.
pub(crate) fn message(code: i16) -> &'static str {
    match code {
        0 => "No error",
        INVALID_CHARACTER => "Invalid character",
        DATA_TYPE => "Data type error",
        MISSING_PARAMETER => "Missing parameter",
        UNDEFINED_HEADER => "Undefined header",
        SUFFIX_OUT_OF_RANGE => "Header suffix out of range",
        INVALID_UNIT => "Invalid suffix",
        CONFLICT => "Settings conflict",
        OUT_OF_RANGE => "Data out of range",
        TOO_MUCH_DATA => "Too much data",
        ILLEGAL_VALUE => "Illegal parameter value",
        NO_DATA => "Data corrupt or stale",
        HARDWARE_MISSING => "Hardware missing",
        CALIBRATION_FAILED => "Calibration failed",
        NO_SIGNAL => "No signal found",
        QUEUE_OVERFLOW => "Queue overflow",
        _ => "Error",
    }
}

/// Bits of the standard event status register, `*ESR?`.
pub(crate) const ESR_OPERATION_COMPLETE: u8 = 0x01;
pub(crate) const ESR_DEVICE_ERROR: u8 = 0x08;
pub(crate) const ESR_EXECUTION_ERROR: u8 = 0x10;
pub(crate) const ESR_COMMAND_ERROR: u8 = 0x20;
/// Bits of the status byte, `*STB?`.
pub(crate) const STB_ERRORS: u8 = 0x04;
pub(crate) const STB_EVENTS: u8 = 0x20;

/// Units and their powers of ten. `M` is milli but for Hz, as in SCPI.
pub(crate) const TIME: [(&str, i32); 5] =
    [("S", 0), ("MS", -3), ("US", -6), ("NS", -9), ("PS", -12)];
pub(crate) const VOLTS: [(&str, i32); 3] = [("V", 0), ("MV", -3), ("UV", -6)];
pub(crate) const FREQUENCY: [(&str, i32); 3] = [("HZ", 0), ("KHZ", 3), ("MHZ", 6)];
pub(crate) const DECIBELS: [(&str, i32); 2] = [("DBV", 0), ("DB", 0)];
pub(crate) const PERCENT: [(&str, i32); 1] = [("%", 0)];

/// Whether `word` is the keyword `pattern`, in its short form (the
/// capitals) or the long one, in any case. With `#` at the end of the
/// pattern a number may follow the word; it is given back, 0 if there
/// is none.
pub(crate) fn keyword(pattern: &str, word: &str) -> Option<usize> {
    let (pattern, word, number) = match pattern.strip_suffix('#') {
        Some(pattern) => {
            let name = word.trim_end_matches(|c: char| c.is_ascii_digit());
            let number = match &word[name.len()..] {
                "" => 0,
                digits => digits.parse().ok()?,
            };
            (pattern, name, number)
        }
        None => (pattern, word, 0),
    };
    let short = pattern.trim_end_matches(|c: char| c.is_ascii_lowercase());
    (word.eq_ignore_ascii_case(short) || word.eq_ignore_ascii_case(pattern)).then_some(number)
}

/// The command of a header, without its `?`, in a table of patterns, and
/// the number in the header.
pub(crate) fn find<C: Copy>(commands: &[(&str, C)], header: &str) -> Option<(C, usize)> {
    commands.iter().find_map(|&(pattern, cmd)| {
        let mut words = header.split(':');
        let mut number = 0;
        for node in pattern.split(':') {
            number += keyword(node, words.next()?)?;
        }
        words.next().is_none().then_some((cmd, number))
    })
}

/// `a / b` to the nearest whole number; `b` is above 0.
pub(crate) fn div_round(a: i64, b: i64) -> i64 {
    if a >= 0 {
        (a + b / 2) / b
    } else {
        -((-a + b / 2) / b)
    }
}

/// A decimal number, with an exponent or one of `units` or neither, as a
/// whole number of 10^`exponent`: "1e-3", "2.5 ms", "500mV".
pub(crate) fn number(text: &str, units: &[(&str, i32)], exponent: i32) -> Result<i64, i16> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let negative = match bytes.first() {
        Some(b'-') => {
            at = 1;
            true
        }
        Some(b'+') => {
            at = 1;
            false
        }
        _ => false,
    };
    let mut mantissa: i64 = 0;
    let mut power = -exponent;
    let mut digits = 0;
    let mut fraction = false;
    while let Some(&b) = bytes.get(at) {
        match b {
            b'0'..=b'9' => {
                digits += 1;
                // What a 64 bit number holds; the rest only counts.
                if mantissa < 100_000_000_000_000_000 {
                    mantissa = mantissa * 10 + i64::from(b - b'0');
                    power -= i32::from(fraction);
                } else {
                    power += i32::from(!fraction);
                }
            }
            b'.' if !fraction => fraction = true,
            _ => break,
        }
        at += 1;
    }
    if digits == 0 {
        return Err(DATA_TYPE);
    }
    // An exponent, if digits follow the `e`: no unit begins with one.
    if let Some(b'e' | b'E') = bytes.get(at) {
        let rest = &text[at + 1..];
        let end = rest
            .char_indices()
            .find(|&(i, c)| !(c.is_ascii_digit() || i == 0 && (c == '-' || c == '+')))
            .map_or(rest.len(), |(i, _)| i);
        let given: i32 = rest[..end]
            .trim_start_matches('+')
            .parse()
            .map_err(|_| DATA_TYPE)?;
        power = power.saturating_add(given);
        at += 1 + end;
    }
    let unit = text[at..].trim();
    if !unit.is_empty() {
        let &(_, of_unit) = units
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(unit))
            .ok_or(INVALID_UNIT)?;
        power = power.saturating_add(of_unit);
    }
    let value = match power {
        0.. => 10i64
            .checked_pow(power as u32)
            .and_then(|p| mantissa.checked_mul(p))
            .ok_or(OUT_OF_RANGE)?,
        -18..0 => div_round(mantissa, 10i64.pow(power.unsigned_abs())),
        _ => 0,
    };
    Ok(if negative { -value } else { value })
}

/// A number of 10^exponent as SCPI writes it, with seven digits at the
/// most: "2.5e-03".
pub(crate) struct Sci(pub i64, pub i32);

impl fmt::Display for Sci {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut digits = [0u8; 20];
        let mut count = 0;
        let mut rest = self.0.unsigned_abs();
        while rest != 0 {
            digits[count] = b'0' + (rest % 10) as u8;
            rest /= 10;
            count += 1;
        }
        if count == 0 {
            return f.write_str("0.0e+00");
        }
        // The first digit is the last of `digits`.
        let exponent = self.1 + count as i32 - 1;
        let mut last = count.saturating_sub(7);
        while last + 1 < count && digits[last] == b'0' {
            last += 1;
        }
        let mut text = String::new();
        if self.0 < 0 {
            text.push('-');
        }
        text.push(char::from(digits[count - 1]));
        text.push('.');
        if last + 1 == count {
            text.push('0');
        }
        for &d in digits[last..count - 1].iter().rev() {
            text.push(char::from(d));
        }
        let sign = if exponent < 0 { '-' } else { '+' };
        write!(f, "{text}e{sign}{:02}", exponent.unsigned_abs())
    }
}

/// The index of the step nearest to `value`, of `count` steps that grow:
/// the nearest as a ratio, so that 3 is nearer to 2 than to 5.
pub(crate) fn nearest(value: u64, count: usize, step: impl Fn(usize) -> u64) -> usize {
    match (0..count).find(|&i| step(i) >= value) {
        None => count - 1,
        Some(0) => 0,
        Some(i) => {
            let square = u128::from(value) * u128::from(value);
            if square < u128::from(step(i - 1)) * u128::from(step(i)) {
                i - 1
            } else {
                i
            }
        }
    }
}

pub(crate) fn on_off(arg: &str) -> Result<bool, i16> {
    match arg {
        "1" => Ok(true),
        "0" => Ok(false),
        _ if keyword("ON", arg).is_some() => Ok(true),
        _ if keyword("OFF", arg).is_some() => Ok(false),
        _ => Err(ILLEGAL_VALUE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords() {
        assert_eq!(keyword("TRIGger", "TRIG"), Some(0));
        assert_eq!(keyword("TRIGger", "trigger"), Some(0));
        assert_eq!(keyword("TRIGger", "TRIGG"), None);
        assert_eq!(keyword("CHANnel#", "CHAN2"), Some(2));
        assert_eq!(keyword("CHANnel#", "channel"), Some(0));
        assert_eq!(keyword("CHANnel#", "CHAN2X"), None);
    }

    #[test]
    fn headers() {
        let table = [("CHANnel#:SCALe", 1), ("TIMebase:SCALe", 2), ("*IDN", 3)];
        assert_eq!(find(&table, "CHAN2:SCAL"), Some((1, 2)));
        assert_eq!(find(&table, "tim:scale"), Some((2, 0)));
        assert_eq!(find(&table, "*idn"), Some((3, 0)));
        assert_eq!(find(&table, "TIM"), None);
        assert_eq!(find(&table, "TIM:SCAL:X"), None);
    }

    #[test]
    fn numbers() {
        assert_eq!(number("1e-3", &TIME, -12), Ok(1_000_000_000));
        assert_eq!(number("1 ms", &TIME, -12), Ok(1_000_000_000));
        assert_eq!(number("500mV", &VOLTS, -6), Ok(500_000));
        assert_eq!(number("-2.5", &VOLTS, -3), Ok(-2500));
        assert_eq!(number("10 kHz", &FREQUENCY, 0), Ok(10_000));
        assert_eq!(number("1MHz", &FREQUENCY, 0), Ok(1_000_000));
        assert_eq!(number("0.4", &[], 0), Ok(0));
        assert_eq!(number("0.5", &[], 0), Ok(1));
        assert_eq!(number("ON", &[], 0), Err(DATA_TYPE));
        assert_eq!(number("1 parsec", &TIME, 0), Err(INVALID_UNIT));
        assert_eq!(number("1e30", &[], 0), Err(OUT_OF_RANGE));
    }

    #[test]
    fn replies() {
        assert_eq!(Sci(1, -3).to_string(), "1.0e-03");
        assert_eq!(Sci(2500, -6).to_string(), "2.5e-03");
        assert_eq!(Sci(-1234, -3).to_string(), "-1.234e+00");
        assert_eq!(Sci(0, -6).to_string(), "0.0e+00");
        assert_eq!(Sci(250_000_000_000_000, -6).to_string(), "2.5e+08");
        assert_eq!(Sci(123_456_789, 0).to_string(), "1.234567e+08");
    }

    #[test]
    fn steps() {
        let steps = [1u64, 2, 5, 10];
        let of = |value| nearest(value, steps.len(), |i| steps[i]);
        assert_eq!(of(0), 0);
        assert_eq!(of(3), 1);
        assert_eq!(of(4), 2);
        assert_eq!(of(100), 3);
    }
}
