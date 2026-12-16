//! The reading of the multimeter as the window shows it: the four digits
//! of the screen of the device.

use hantek2xx2_lib::instrument;

use crate::cfg::DmmMode;

/// One position of the multimeter display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmDigit {
    Digit(u8),
    /// The `L` of the overload indication, `0L`.
    Overload,
    Blank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmPrefix {
    Nano,
    Micro,
    Milli,
    None,
    Kilo,
    Mega,
}

impl DmmPrefix {
    pub fn factor(&self) -> f64 {
        match self {
            Self::Nano => 1e-9,
            Self::Micro => 1e-6,
            Self::Milli => 1e-3,
            Self::None => 1.0,
            Self::Kilo => 1e3,
            Self::Mega => 1e6,
        }
    }

    pub fn symbol(&self) -> &'static str {
        match self {
            Self::Nano => "n",
            Self::Micro => "µ",
            Self::Milli => "m",
            Self::None => "",
            Self::Kilo => "k",
            Self::Mega => "M",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmUnit {
    Ampere,
    Volt,
    Ohm,
    Farad,
    None,
}

impl DmmUnit {
    pub fn symbol(&self) -> &'static str {
        match self {
            Self::Ampere => "A",
            Self::Volt => "V",
            Self::Ohm => "Ω",
            Self::Farad => "F",
            Self::None => "",
        }
    }
}

/// What the multimeter shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmmReading {
    /// The function of the multimeter the reading is of.
    pub mode: Option<DmmMode>,
    /// `Some(true)` for AC, `Some(false)` for DC.
    pub ac: Option<bool>,
    pub negative: bool,
    /// Number of digits after the decimal point.
    pub decimals: u8,
    pub digits: [DmmDigit; 4],
    pub prefix: DmmPrefix,
    pub unit: DmmUnit,
    /// The device holds the reading.
    pub hold: bool,
    /// The reading is the difference to a reference.
    pub relative: bool,
}

impl DmmReading {
    pub fn is_overload(&self) -> bool {
        self.digits.contains(&DmmDigit::Overload)
    }

    /// The reading in the base unit (volts, amperes, ohms or farads), or
    /// `None` on overload and when the display is blank.
    pub fn value(&self) -> Option<f64> {
        if self.is_overload() || self.digits.iter().all(|d| *d == DmmDigit::Blank) {
            return None;
        }
        let number = self.digits.iter().fold(0u32, |acc, digit| {
            acc * 10
                + match digit {
                    DmmDigit::Digit(d) => *d as u32,
                    _ => 0,
                }
        });
        let value = number as f64 / 10f64.powi(self.decimals as i32) * self.prefix.factor();
        Some(if self.negative { -value } else { value })
    }

    /// The digits as displayed, with sign and decimal point: `-12.34`, `0L.`.
    pub fn digits_string(&self) -> String {
        let mut out = String::new();
        if self.negative {
            out.push('-');
        }
        for (idx, digit) in self.digits.iter().enumerate() {
            if self.decimals > 0 && idx == self.digits.len() - self.decimals as usize {
                out.push('.');
            }
            match digit {
                DmmDigit::Digit(d) => out.push((b'0' + d) as char),
                DmmDigit::Overload => out.push('L'),
                DmmDigit::Blank => {}
            }
        }
        out
    }

    /// Prefix and unit: `mV`, `kΩ`.
    pub fn unit_string(&self) -> String {
        format!("{}{}", self.prefix.symbol(), self.unit.symbol())
    }
}

impl std::fmt::Display for DmmReading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.digits_string(), self.unit_string())?;
        match self.ac {
            Some(true) => write!(f, " AC"),
            Some(false) => write!(f, " DC"),
            None => Ok(()),
        }
    }
}

impl DmmReading {
    /// What the device tells of its screen, in the function `mode`.
    pub fn of(mode: DmmMode, read: &instrument::DmmReading) -> Self {
        let digits = match read.digits {
            Some(number) => {
                [1000, 100, 10, 1].map(|place| DmmDigit::Digit((number / place % 10) as u8))
            }
            // `0L`, as the screen has it.
            None => [
                DmmDigit::Blank,
                DmmDigit::Digit(0),
                DmmDigit::Overload,
                DmmDigit::Blank,
            ],
        };
        Self {
            mode: Some(mode),
            ac: match (read.has("AC"), read.has("DC")) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            },
            negative: read.negative,
            decimals: read.decimals.min(3) as u8,
            digits,
            prefix: match read.prefix {
                -9 => DmmPrefix::Nano,
                -6 => DmmPrefix::Micro,
                -3 => DmmPrefix::Milli,
                3 => DmmPrefix::Kilo,
                6 => DmmPrefix::Mega,
                _ => DmmPrefix::None,
            },
            unit: match read.unit.as_str() {
                "A" => DmmUnit::Ampere,
                "V" => DmmUnit::Volt,
                "Ohm" => DmmUnit::Ohm,
                "F" => DmmUnit::Farad,
                _ => DmmUnit::None,
            },
            hold: read.has("HOLD"),
            relative: read.has("REL"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(
        digits: Option<u32>,
        decimals: u32,
        prefix: i32,
        unit: &str,
        flags: &str,
    ) -> DmmReading {
        DmmReading::of(
            DmmMode::DcV,
            &instrument::DmmReading {
                digits,
                negative: flags.contains("NEG"),
                decimals,
                places: 4,
                leading_zeros: true,
                prefix,
                unit: unit.to_string(),
                flags: flags.split_whitespace().map(str::to_string).collect(),
            },
        )
    }

    #[test]
    fn readings() {
        let reading = read(Some(3300), 3, 0, "V", "DC AUTO");
        assert_eq!(reading.to_string(), "3.300 V DC");
        assert_eq!(reading.value(), Some(3.3));
        let reading = read(Some(47), 1, 3, "Ohm", "AUTO");
        assert_eq!(reading.to_string(), "004.7 kΩ");
        assert_eq!(reading.value(), Some(4700.0));
        let reading = read(Some(1234), 2, -3, "V", "AC NEG");
        assert_eq!(reading.to_string(), "-12.34 mV AC");
        assert!(!reading.hold && !reading.relative);
        let reading = read(Some(1), 3, 0, "V", "DC HOLD REL");
        assert!(reading.hold && reading.relative);
        let over = read(None, 0, 6, "Ohm", "");
        assert!(over.is_overload());
        assert_eq!((over.value(), over.digits_string().as_str()), (None, "0L"));
    }
}
