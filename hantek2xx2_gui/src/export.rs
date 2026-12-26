//! Saving what is on the screen: the samples as CSV, the picture as PNG;
//! and the tables of the arbitrary waveform, saved and opened.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

use eframe::egui::{self, ColorImage, Rect};

use hantek2xx2_lib::instrument::arbitrary::{CODE_MAX, POINTS};

use crate::analysis::Math;
use crate::screen::Trace;
use crate::settings::{Settings, probe_factor};

/// The samples on the screen as CSV: the time from the trigger point in
/// seconds, then the volts of each channel, then the math trace if there is
/// one.
///
/// Scaled with `settings`, as everything read off the screen is: they are
/// taken to be those the capture was made with.
pub fn csv(traces: &[Trace], settings: &Settings, math: Option<&Math>) -> String {
    let mut text = String::from("time_s");
    for trace in traces {
        let _ = write!(text, ",ch{}_v", trace.channel);
    }
    if let Some(math) = math {
        text += if math.unit == "V" {
            ",math_v"
        } else {
            ",math_v2"
        };
    }
    text.push('\n');

    let secs_per_div = settings.time_scale.secs_per_div();
    let volts_per_div: Vec<f32> = traces
        .iter()
        .map(|trace| {
            let channel = &settings.channels[trace.channel - 1];
            channel.scale.raw_value() * probe_factor(&channel.probe)
        })
        .collect();
    let Some(first) = traces.first() else {
        return text;
    };
    // There is one column for the time: that of the samples of the first
    // channel.
    let traces: Vec<_> = traces
        .iter()
        .map(|trace| trace.at_times_of(first))
        .collect();
    for idx in 0..first.divs.len() {
        let div = first.start_div + idx as f32 / first.per_div;
        let from_trigger = div - settings.h_divs() / 2.0 - settings.time_offset_div;
        let _ = write!(text, "{:.6e}", from_trigger as f64 * secs_per_div);
        for (trace, volts_per_div) in traces.iter().zip(&volts_per_div) {
            let offset = settings.channels[trace.channel - 1].offset_div;
            match trace.divs.get(idx) {
                Some(div) => {
                    let _ = write!(text, ",{:.5}", (div - offset) * volts_per_div);
                }
                None => text.push(','),
            }
        }
        if let Some(math) = math {
            match math.trace.divs.get(idx) {
                Some(div) => {
                    let _ = write!(text, ",{:.5}", div * math.per_div);
                }
                None => text.push(','),
            }
        }
        text.push('\n');
    }
    text
}

/// The part of a screenshot that is within `rect`, as a PNG file.
pub fn png(shot: &ColorImage, rect: Rect, pixels_per_point: f32) -> Result<Vec<u8>, String> {
    let whole = Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(shot.width() as f32, shot.height() as f32) / pixels_per_point,
    );
    let rect = rect.intersect(whole);
    if !rect.is_positive() {
        return Err("the scope screen is not within the window image".to_owned());
    }
    let part = shot.region(&rect, Some(pixels_per_point));
    let mut file = Vec::new();
    image::write_buffer_with_format(
        &mut std::io::Cursor::new(&mut file),
        part.as_raw(),
        part.width() as u32,
        part.height() as u32,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|err| err.to_string())?;
    Ok(file)
}

/// How saving a file ended: where it is now, `None` if the user did not want
/// it after all.
pub type Saved = Result<Option<PathBuf>, String>;

/// What a file is, for the dialog that asks where to save it: its title,
/// the name it is offered under, and its extension.
pub struct Kind {
    pub title: &'static str,
    pub name: &'static str,
    pub extension: &'static str,
}

pub const CAPTURE_CSV: Kind = Kind {
    title: "Save the capture",
    name: "capture",
    extension: "csv",
};
pub const CAPTURE_PNG: Kind = Kind {
    extension: "png",
    ..CAPTURE_CSV
};
pub const TABLE: Kind = Kind {
    title: "Save the arbitrary waveform",
    name: "waveform",
    extension: "csv",
};

/// As `tools/scpi.py --ufm` of the firmware names it, which takes such a
/// file for `--factory-load`.
pub const CALIBRATION_RECORD: Kind = Kind {
    title: "Save the calibration record",
    name: "ufm",
    extension: "bin",
};

/// Asks where to save `contents` and saves them. That takes the user a
/// while, so it is done by a thread of its own: the result goes to `done`.
pub fn save(
    contents: Vec<u8>,
    kind: Kind,
    directory: Option<PathBuf>,
    done: Sender<Saved>,
    ctx: egui::Context,
) {
    let Kind {
        title,
        name,
        extension,
    } = kind;
    std::thread::spawn(move || {
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .set_file_name(format!("{name}.{extension}"))
            .add_filter(extension.to_uppercase(), &[extension]);
        if let Some(directory) = directory {
            dialog = dialog.set_directory(directory);
        }
        let saved = match dialog.save_file() {
            Some(mut path) => {
                if path.extension().is_none() {
                    path.set_extension(extension);
                }
                std::fs::write(&path, contents)
                    .map(|()| Some(path.clone()))
                    .map_err(|err| format!("{}: {}", path.display(), err))
            }
            None => Ok(None),
        };
        let _ = done.send(saved);
        ctx.request_repaint();
    });
}

/// How opening a file ended: where it was and what it holds, `None` if
/// the user did not want one after all.
pub type Opened = Result<Option<(PathBuf, Vec<u8>)>, String>;

/// Asks for a table of the arbitrary waveform to open and reads it, in a
/// thread of its own as [`save`]: the result goes to `done`.
pub fn open_table(directory: Option<PathBuf>, done: Sender<Opened>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open an arbitrary waveform")
            .add_filter("CSV or text", &["csv", "txt"])
            .add_filter("All files", &["*"]);
        if let Some(directory) = directory {
            dialog = dialog.set_directory(directory);
        }
        let opened = match dialog.pick_file() {
            Some(path) => std::fs::read(&path)
                .map(|bytes| Some((path.clone(), bytes)))
                .map_err(|err| format!("{}: {}", path.display(), err)),
            None => Ok(None),
        };
        let _ = done.send(opened);
        ctx.request_repaint();
    });
}

/// A table of the arbitrary waveform as a file: one code a line.
pub fn table_csv(codes: &[u16]) -> String {
    let mut text = String::from("# One period of an arbitrary waveform: codes from 0 to 4095\n");
    for code in codes {
        let _ = writeln!(text, "{code}");
    }
    text
}

/// A table of the arbitrary waveform from a file: whole numbers from 0 to
/// 4095, as many as the device takes, apart by commas, semicolons, spaces
/// or line ends. A line that begins with `#` is a comment.
pub fn parse_table(text: &str) -> Result<Vec<u16>, String> {
    let mut codes = Vec::new();
    // Spreadsheets and editors on Windows put a byte order mark first, and
    // some programs end lines with CR alone.
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    for (number, line) in (1..).zip(text.split(['\n', '\r'])) {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let values = line
            .split([',', ';', ' ', '\t'])
            .filter(|value| !value.is_empty());
        for value in values {
            match value.trim().parse::<u16>() {
                Ok(code) if code <= CODE_MAX => codes.push(code),
                _ => {
                    return Err(format!(
                        "line {number}: `{value}` is not a whole number from 0 to {CODE_MAX}"
                    ));
                }
            }
        }
    }
    if !POINTS.contains(&codes.len()) {
        return Err(format!(
            "the file has {} values; a table has {} to {}",
            codes.len(),
            POINTS.start(),
            POINTS.end()
        ));
    }
    Ok(codes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{MathOp, Volts, math};
    use crate::cfg::{Scale, TimeScale};
    use crate::screen::{decode_at, test_frame};

    #[test]
    fn tables() {
        let codes = [0, 4095, 2048];
        assert_eq!(parse_table(&table_csv(&codes)), Ok(codes.to_vec()));
        assert_eq!(
            parse_table("1, 2;3\r\n\t4 5\n# 9999\n"),
            Ok(vec![1, 2, 3, 4, 5])
        );
        assert!(
            parse_table("1,4096")
                .unwrap_err()
                .starts_with("line 1: `4096`")
        );
        assert!(
            parse_table("1\n-2")
                .unwrap_err()
                .starts_with("line 2: `-2`")
        );
        assert!(parse_table("x,1").is_err());
        assert_eq!(parse_table("\u{feff}1,2\r\n3"), Ok(vec![1, 2, 3]));
        assert_eq!(parse_table("# 9\r1\r2\r"), Ok(vec![1, 2]));
        assert!(parse_table("7").unwrap_err().contains("has 1 values"));
        assert_eq!(
            parse_table(&"1\n".repeat(1024)).map(|it| it.len()),
            Ok(1024)
        );
        assert!(parse_table(&"1\n".repeat(1025)).is_err());
    }

    #[test]
    fn csv_columns() {
        let mut settings = Settings {
            time_scale: TimeScale::us1,
            time_offset_div: 1.0,
            ..Default::default()
        };
        settings.channels[0].scale = Scale::v1;
        settings.channels[0].offset_div = 0.0;
        settings.channels[1].scale = Scale::mv100;
        settings.channels[1].offset_div = -1.0;

        // Channel 1 at the centre of the screen, channel 2 a division up.
        let frame = test_frame(&[(1, vec![128; 1200]), (2, vec![153; 1200])], 100.0);
        let traces = decode_at(&frame, 1.0, 0.0, false);
        let text = csv(&traces, &settings, None);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1201);
        assert_eq!(lines[0], "time_s,ch1_v,ch2_v");
        // The trigger point is a division right of the centre.
        assert_eq!(lines[1], "-7.000000e-6,0.00000,0.20000");
        assert_eq!(lines[701], "0.000000e0,0.00000,0.20000");
        assert_eq!(lines[1200], "4.990000e-6,0.00000,0.20000");

        let volts = |per_div| Volts {
            offset_div: 0.0,
            per_div,
        };
        let math = math(
            MathOp::Sub,
            [(&traces[0], volts(1.0)), (&traces[1], volts(0.1))],
        );
        let text = csv(&traces, &settings, math.as_ref());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "time_s,ch1_v,ch2_v,math_v");
        assert_eq!(lines[1], "-7.000000e-6,0.00000,0.20000,-0.10000");
    }

    /// Channel 2 half a sample earlier than channel 1, as a Hantek takes it:
    /// a ramp on both is the same in every row.
    #[test]
    fn channels_at_the_same_time() {
        let settings = Settings {
            time_scale: TimeScale::us1,
            ..Default::default()
        };
        // More than the 1200 samples of the screen, as a capture has.
        let ramp: Vec<u8> = (0..1500).map(|i| (i / 6) as u8).collect();
        let mut frame = test_frame(&[(1, ramp.clone()), (2, ramp)], 100.0);
        let interval = frame.channels[1].preamble.x_increment;
        frame.channels[1].preamble.x_origin -= interval / 2.0;
        let traces = decode_at(&frame, 1.0, 0.0, false);
        // It is on the screen from another sample on, and has another count.
        assert_ne!(traces[0].start_div, traces[1].start_div);
        assert_ne!(traces[0].divs.len(), traces[1].divs.len());

        // Six samples to a count of 0.04 divisions: half a sample is a
        // twelfth of that where the ramp is between two counts.
        let moved = traces[1].at_times_of(&traces[0]);
        assert_eq!(moved.divs.len(), traces[0].divs.len());
        assert_eq!(moved.start_div, traces[0].start_div);
        for (at, &value) in moved.divs.iter().enumerate().take(1190) {
            let [a, b] = [at, at + 1].map(|at| traces[1].whole[moved.first + at]);
            assert!((value - (a + b) / 2.0).abs() < 1e-5, "{at}: {value}");
        }

        let volts = Volts {
            offset_div: 0.0,
            per_div: 1.0,
        };
        let math = math(MathOp::Sub, [(&traces[0], volts), (&traces[1], volts)]);
        let math = math.expect("the math trace is there");
        assert_eq!(math.trace.divs.len(), traces[0].divs.len());
        let text = csv(&traces, &settings, Some(&math));
        assert_eq!(text.lines().count(), traces[0].divs.len() + 1);
        assert!(
            text.lines()
                .all(|line| line.split(',').all(|field| !field.is_empty()))
        );

        // Sampled together, nothing is made anew.
        let same = traces[0].at_times_of(&traces[0]);
        assert!(matches!(same, std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn csv_empty() {
        assert_eq!(csv(&[], &Settings::default(), None), "time_s\n");
    }

    #[test]
    fn png_crop() {
        let shot = ColorImage::filled([40, 20], egui::Color32::RED);
        let rect = Rect::from_min_max(egui::pos2(5.0, 5.0), egui::pos2(15.0, 30.0));
        let file = png(&shot, rect, 2.0).unwrap();
        let picture = image::load_from_memory(&file).unwrap();
        assert_eq!((picture.width(), picture.height()), (20, 10));
        let outside = Rect::from_min_max(egui::pos2(50.0, 5.0), egui::pos2(60.0, 30.0));
        assert!(png(&shot, outside, 2.0).is_err());
    }
}
