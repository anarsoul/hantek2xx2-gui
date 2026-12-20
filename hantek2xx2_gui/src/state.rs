//! What is remembered from one run of the program to the next.

use std::path::{Path, PathBuf};

use crate::analysis::Window;
use crate::app::{NETWORK_ADDRESS, SPECTRUM_DB_PER_DIV};
use crate::device::Target;
use crate::measure::Measure;
use crate::retain::Retain;

/// Nothing of this is worth a complaint if it can not be read or written:
/// the program then starts as if for the first time.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// Size of the window, in points.
    pub window: Option<[f32; 2]>,
    pub cursors_time_on: bool,
    pub cursors_time: [f32; 2],
    pub cursors_level_on: bool,
    pub cursors_level: [f32; 2],
    /// Where the last file was saved.
    pub export_dir: Option<PathBuf>,
    /// Whether the MCP server is on.
    pub mcp: bool,
    /// Whether the device is put into its remote mode while it captures.
    pub remote_mode: bool,
    /// What `Connect` connects to: the last that was chosen in its menu.
    pub target: Target,
    /// The address in that menu, `host:port`.
    pub network_address: String,
    pub retain: Retain,
    /// The retained traces in colours for how often they pass.
    pub retain_graded: bool,
    /// The measurements that are shown, in the order of their columns.
    pub measures: Vec<Measure>,
    /// Whether the measurements are shown, or leave their room to the
    /// screen.
    pub measures_on: bool,
    /// The histogram of the levels, and whether by its logarithm.
    pub histogram_on: bool,
    pub histogram_log: bool,
    /// What the samples are weighted with for the spectrum.
    pub spectrum_window: Window,
    /// How many dB a division of the spectrum is.
    pub spectrum_db_per_div: f32,
    /// The level at the top of the spectrum, if it was put there.
    pub spectrum_ref: Option<f32>,
    /// Where the markers of the spectrum were put, in Hz, and its cursors
    /// of levels, in its unit.
    pub spectrum_markers: Option<[f64; 2]>,
    pub spectrum_levels: Option<[f32; 2]>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            window: None,
            cursors_time_on: false,
            cursors_time: [-2.0, 2.0],
            cursors_level_on: false,
            cursors_level: [-1.0, 1.0],
            export_dir: None,
            mcp: false,
            remote_mode: true,
            target: Target::Serial(None),
            network_address: NETWORK_ADDRESS.to_owned(),
            retain: Retain::default(),
            retain_graded: false,
            measures: Measure::DEFAULT.to_vec(),
            measures_on: true,
            histogram_on: false,
            histogram_log: true,
            spectrum_window: Window::Hann,
            spectrum_db_per_div: 10.0,
            spectrum_ref: None,
            spectrum_markers: None,
            spectrum_levels: None,
        }
    }
}

fn pair(text: &str) -> Option<[f32; 2]> {
    let (a, b) = text.split_once(' ')?;
    let pair = [a.parse::<f32>().ok()?, b.parse::<f32>().ok()?];
    pair.iter().all(|value| value.is_finite()).then_some(pair)
}

impl State {
    /// A line for each value: its name, `=`, the value. What is missing or
    /// not understood stays as it is by default.
    fn from_text(text: &str) -> Self {
        let mut state = Self::default();
        state.take_text(text, |_| true);
        state
    }

    /// Takes the values of the lines whose names `of` lets through.
    pub fn take_text(&mut self, text: &str, of: impl Fn(&str) -> bool) {
        let state = self;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if !of(key) {
                continue;
            }
            match key {
                "window" => {
                    state.window = pair(value).filter(|size| size[0] > 0.0 && size[1] > 0.0)
                }
                "cursors_time_on" => state.cursors_time_on = value == "true",
                "cursors_time" => state.cursors_time = pair(value).unwrap_or(state.cursors_time),
                "cursors_level_on" => state.cursors_level_on = value == "true",
                "cursors_level" => state.cursors_level = pair(value).unwrap_or(state.cursors_level),
                "export_dir" if !value.is_empty() => state.export_dir = Some(PathBuf::from(value)),
                "mcp" => state.mcp = value == "true",
                "remote_mode" => state.remote_mode = value != "false",
                // Of before the virtual device was a program of its own.
                "target" if value == "virtual" => {
                    state.target = Target::Network(NETWORK_ADDRESS.to_owned())
                }
                "target" => state.target = Target::parse(value).unwrap_or(Target::Serial(None)),
                "network_address" if !value.trim().is_empty() => {
                    state.network_address = value.trim().to_owned()
                }
                "retain" => state.retain = Retain::from_name(value).unwrap_or(state.retain),
                "retain_graded" => state.retain_graded = value == "true",
                "measures_on" => state.measures_on = value != "false",
                "histogram" => state.histogram_on = value == "true",
                "histogram_log" => state.histogram_log = value != "false",
                "spectrum_window" => {
                    state.spectrum_window =
                        Window::from_name(value).unwrap_or(state.spectrum_window)
                }
                "spectrum_db_per_div" => {
                    state.spectrum_db_per_div = value
                        .parse()
                        .ok()
                        .filter(|db| SPECTRUM_DB_PER_DIV.contains(db))
                        .unwrap_or(state.spectrum_db_per_div)
                }
                "spectrum_ref" => {
                    state.spectrum_ref = value.parse().ok().filter(|top: &f32| top.is_finite())
                }
                "spectrum_markers" => {
                    state.spectrum_markers = pair(value)
                        .filter(|pair| pair.iter().all(|hz| *hz >= 0.0))
                        .map(|[a, b]| [a as f64, b as f64])
                }
                "spectrum_levels" => state.spectrum_levels = pair(value),
                "measures" => {
                    // None is a choice too. What is not known is left out,
                    // and they are in the order they are shown in, whatever
                    // the order they were written in.
                    let named: Vec<Measure> =
                        value.split(',').filter_map(Measure::from_name).collect();
                    state.measures = Measure::ALL
                        .into_iter()
                        .filter(|measure| named.contains(measure))
                        .collect();
                }
                _ => {}
            }
        }
    }

    /// What a preset has of it, as lines.
    pub fn preset_text(&self) -> String {
        self.to_text()
            .lines()
            .filter(|line| line.split_once('=').is_some_and(|(key, _)| of_preset(key)))
            .flat_map(|line| [line, "\n"])
            .collect()
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        if let Some([width, height]) = self.window {
            text += &format!("window={} {}\n", width, height);
        }
        text += &format!("cursors_time_on={}\n", self.cursors_time_on);
        text += &format!(
            "cursors_time={} {}\n",
            self.cursors_time[0], self.cursors_time[1]
        );
        text += &format!("cursors_level_on={}\n", self.cursors_level_on);
        text += &format!(
            "cursors_level={} {}\n",
            self.cursors_level[0], self.cursors_level[1]
        );
        // A path that is not text, or has a line break in it, is not kept.
        if let Some(dir) = self.export_dir.as_ref().and_then(|dir| dir.to_str())
            && !dir.contains('\n')
        {
            text += &format!("export_dir={}\n", dir);
        }
        text += &format!("mcp={}\n", self.mcp);
        text += &format!("remote_mode={}\n", self.remote_mode);
        // Nothing for the first oscilloscope found.
        let target = self.target.text();
        if !target.contains('\n') {
            text += &format!("target={target}\n");
        }
        if !self.network_address.contains('\n') {
            text += &format!("network_address={}\n", self.network_address);
        }
        text += &format!("retain={}\n", self.retain.name());
        text += &format!("retain_graded={}\n", self.retain_graded);
        let measures: Vec<&str> = self.measures.iter().map(|measure| measure.name()).collect();
        text += &format!("measures={}\n", measures.join(","));
        text += &format!("measures_on={}\n", self.measures_on);
        text += &format!("histogram={}\n", self.histogram_on);
        text += &format!("histogram_log={}\n", self.histogram_log);
        text += &format!("spectrum_window={}\n", self.spectrum_window.name());
        text += &format!("spectrum_db_per_div={}\n", self.spectrum_db_per_div);
        // Where they were never put that is told too: a preset is to put
        // them back.
        match self.spectrum_ref {
            Some(top) => text += &format!("spectrum_ref={top}\n"),
            None => text += "spectrum_ref=auto\n",
        }
        match self.spectrum_markers {
            Some([a, b]) => text += &format!("spectrum_markers={} {}\n", a as f32, b as f32),
            None => text += "spectrum_markers=peak\n",
        }
        match self.spectrum_levels {
            Some([a, b]) => text += &format!("spectrum_levels={a} {b}\n"),
            None => text += "spectrum_levels=auto\n",
        }
        text
    }

    /// Where the state is kept.
    fn path() -> Option<PathBuf> {
        Some(folder()?.join("gui.conf"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::from_text(&text))
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        if let Err(error) = write_whole(&path, &self.to_text()) {
            log::debug!("can not write {}: {}", path.display(), error);
        }
    }
}

/// Written next to it and put in its place, so that a program ended in the
/// middle of it leaves the last one whole.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// The folder of the program with the settings of the user's programs.
fn folder() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let dir = if cfg!(windows) {
        PathBuf::from(var("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(var("HOME")?).join("Library/Application Support")
    } else {
        match var("XDG_CONFIG_HOME") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(var("HOME")?).join(".config"),
        }
    };
    Some(dir.join("hantek2xx2-gui"))
}

/// Whether a value of a preset is one [`State::take_text`] understands.
/// What it does not it leaves as it was, or takes for what the value is
/// by default: fine for a file of another version, not for who sets it
/// and is told that it is set.
pub fn understood(key: &str, value: &str) -> bool {
    let switch = matches!(value, "true" | "false");
    match key {
        "cursors_time_on" | "cursors_level_on" | "retain_graded" | "measures_on" | "histogram"
        | "histogram_log" => switch,
        "cursors_time" | "cursors_level" => pair(value).is_some(),
        "retain" => Retain::from_name(value).is_some(),
        "spectrum_window" => Window::from_name(value).is_some(),
        "spectrum_db_per_div" => value
            .parse()
            .is_ok_and(|db| SPECTRUM_DB_PER_DIV.contains(&db)),
        "spectrum_ref" => value == "auto" || value.parse::<f32>().is_ok_and(|top| top.is_finite()),
        "spectrum_markers" => {
            value == "peak" || pair(value).is_some_and(|pair| pair.iter().all(|hz| *hz >= 0.0))
        }
        "spectrum_levels" => value == "auto" || pair(value).is_some(),
        "measures" => {
            value.is_empty()
                || value
                    .split(',')
                    .all(|name| Measure::from_name(name).is_some())
        }
        _ => true,
    }
}

/// Whether a value is of a preset: how the capture is shown. Not what is
/// of the program, the window and where files go.
fn of_preset(key: &str) -> bool {
    !matches!(
        key,
        "window" | "export_dir" | "mcp" | "remote_mode" | "target" | "network_address"
    )
}

/// The most characters the name of a preset has.
const PRESET_NAME_MOST: usize = 64;

/// The name of a preset as it is kept: what a file can be called on every
/// system, without the spaces around it.
pub fn preset_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A preset needs a name.".to_owned());
    }
    if name.chars().count() > PRESET_NAME_MOST {
        return Err(format!(
            "A preset name can have at most {PRESET_NAME_MOST} characters."
        ));
    }
    let bad = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
    if name.starts_with('.') || name.ends_with('.') || name.contains(bad) {
        return Err(
            r#"A preset name cannot contain / \ : * ? " < > | or start or end with a dot."#
                .to_owned(),
        );
    }
    // Windows has these for devices, in every folder, whatever the case
    // and whatever follows a dot after them: a file of that name is not
    // one.
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let numbered = |prefix: &str| {
        stem.len() == 4
            && stem.is_char_boundary(3)
            && stem[..3].eq_ignore_ascii_case(prefix)
            && stem[3..].chars().all(|c| c.is_ascii_digit())
    };
    if ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || numbered("COM")
        || numbered("LPT")
    {
        return Err(format!("`{stem}` is a reserved device name on Windows."));
    }
    Ok(name)
}

/// The presets: settings kept under a name, each a file of lines as those
/// of `gui.conf`, `NAME.conf` in `presets` next to it, to be copied and
/// given away.
pub struct Presets {
    dir: Option<PathBuf>,
}

impl Presets {
    const EXTENSION: &str = "conf";

    pub fn new() -> Self {
        Self {
            dir: folder().map(|folder| folder.join("presets")),
        }
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        let name = preset_name(name)?;
        let dir = self
            .dir
            .as_ref()
            .ok_or("No configuration folder was found to store presets in.")?;
        Ok(dir.join(format!("{name}.{}", Self::EXTENSION)))
    }

    /// The names of those there are, in order.
    pub fn names(&self) -> Vec<String> {
        let Some(files) = self
            .dir
            .as_ref()
            .and_then(|dir| std::fs::read_dir(dir).ok())
        else {
            return Vec::new();
        };
        let mut names: Vec<String> = files
            .flatten()
            .map(|file| file.path())
            .filter(|path| path.extension().is_some_and(|of| of == Self::EXTENSION))
            .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
            .filter(|name| preset_name(name) == Ok(name))
            .collect();
        names.sort_by_key(|name| (name.to_lowercase(), name.clone()));
        names
    }

    /// The name there is one kept under that is `name` but for the case of
    /// its letters: to the file systems of Windows and macOS they are the
    /// same file.
    pub fn kept_as(names: &[String], name: &str) -> Option<String> {
        let name = name.trim();
        let lower = name.to_lowercase();
        // The very name first: where the case counts there may be both.
        names
            .iter()
            .find(|kept| *kept == name)
            .or_else(|| names.iter().find(|kept| kept.to_lowercase() == lower))
            .cloned()
    }

    /// Keeps the lines of a preset under `name`, in place of one of that
    /// name, and tells the name it is kept under: that of the one it is in
    /// place of, which may be of other case.
    pub fn save(&self, name: &str, text: &str) -> Result<String, String> {
        let name = preset_name(name)?;
        let name = Self::kept_as(&self.names(), name).unwrap_or(name.to_owned());
        let path = self.path(&name)?;
        write_whole(&path, text)
            .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
        Ok(name)
    }

    /// The lines of the preset `name`.
    pub fn load(&self, name: &str) -> Result<String, String> {
        let path = self.path(name)?;
        std::fs::read_to_string(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("There is no preset named `{}`.", name.trim()),
            _ => format!("Cannot read {}: {error}", path.display()),
        })
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let path = self.path(name)?;
        std::fs::remove_file(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("There is no preset named `{}`.", name.trim()),
            _ => format!("Cannot delete {}: {error}", path.display()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets() {
        let dir =
            std::env::temp_dir().join(format!("hantek2xx2-gui-presets-{}", std::process::id()));
        let presets = Presets {
            dir: Some(dir.clone()),
        };
        assert!(presets.names().is_empty());
        let kept = State {
            window: Some([1300.0, 800.0]),
            mcp: true,
            remote_mode: false,
            measures_on: false,
            histogram_on: true,
            ..State::default()
        };
        assert_eq!(
            presets.save(" Audio ", &kept.preset_text()).unwrap(),
            "Audio"
        );
        presets.save("b", "histogram=false\n").unwrap();
        // In place of the one that differs by the case alone.
        assert_eq!(presets.save("audio", &kept.preset_text()).unwrap(), "Audio");
        assert_eq!(presets.names(), ["Audio", "b"]);

        // What is of the program and of the device stays as it is.
        let mut taken = State::default();
        taken.take_text(&presets.load("Audio").unwrap(), of_preset);
        let mut expected = kept.clone();
        expected.window = None;
        expected.mcp = false;
        expected.remote_mode = true;
        assert_eq!(taken, expected);
        // Also where a file has it.
        taken.take_text("window=5 5\nhistogram=false\n", of_preset);
        assert_eq!(taken.window, None);
        assert!(!taken.histogram_on);

        presets.delete("b").unwrap();
        assert!(presets.delete("b").is_err());
        assert!(presets.load("b").is_err());
        assert_eq!(presets.names(), ["Audio"]);
        std::fs::remove_dir_all(&dir).unwrap();

        for bad in ["", "  ", "a/b", "..", ".hidden", "a\\b", "what?", "a\nb"] {
            assert!(preset_name(bad).is_err(), "{bad:?}");
        }
        for device in ["NUL", "con", "Com1", "lpt9", "aux.old", "nul .x"] {
            assert!(preset_name(device).is_err(), "{device:?}");
        }
        for fine in ["null", "COM", "COM10", "comet", "x.nul", "CONé"] {
            assert_eq!(preset_name(fine), Ok(fine));
        }
        assert!(preset_name(&"a".repeat(65)).is_err());
        assert_eq!(preset_name(" 20 kHz, x10 "), Ok("20 kHz, x10"));
    }

    #[test]
    fn there_and_back() {
        let state = State {
            window: Some([1180.0, 720.5]),
            cursors_time_on: true,
            cursors_time: [-1.25, 3.5],
            cursors_level_on: false,
            cursors_level: [0.04, 2.0],
            export_dir: Some(PathBuf::from("/home/user/my captures=1")),
            mcp: true,
            remote_mode: false,
            target: Target::Network("scope.local:5025".to_owned()),
            network_address: "scope.local:5025".to_owned(),
            retain: Retain::Secs5,
            retain_graded: true,
            measures: vec![Measure::Vpp, Measure::Duty],
            measures_on: false,
            histogram_on: true,
            histogram_log: false,
            spectrum_window: Window::Rectangular,
            spectrum_db_per_div: 20.0,
            spectrum_ref: Some(-15.0),
            spectrum_markers: Some([1250.5, 3e6]),
            spectrum_levels: Some([-20.0, -47.5]),
        };
        assert_eq!(State::from_text(&state.to_text()), state);
        assert_eq!(
            State::from_text(&State::default().to_text()),
            State::default()
        );
        for target in [
            Target::Serial(Some("COM3".to_owned())),
            Target::Device("CN22040082065948-70".to_owned()),
        ] {
            let state = State {
                target,
                ..State::default()
            };
            assert_eq!(State::from_text(&state.to_text()), state);
        }
    }

    #[test]
    fn virtual_device_of_before() {
        let state = State::from_text("target=virtual\n");
        assert_eq!(state.target, Target::Network("127.0.0.1:5025".to_owned()));
    }

    #[test]
    fn measures() {
        let state = State::from_text("measures=duty,nonsense,vpp\n");
        assert_eq!(state.measures, [Measure::Vpp, Measure::Duty]);
        let state = State::from_text("measures=\n");
        assert!(state.measures.is_empty());
    }

    #[test]
    fn bad_text() {
        let state = State::from_text(
            "window=0 100\ncursors_time=1 nan\nnonsense\nwhat=ever\nretain=a while\n\
             spectrum_window=kaiser\nspectrum_db_per_div=3\nspectrum_ref=inf\n\
             spectrum_markers=-5 7\nspectrum_levels=1 inf\n",
        );
        assert_eq!(state, State::default());
    }

    #[test]
    fn values_understood() {
        // What the state tells of itself is understood.
        for line in State::default().preset_text().lines() {
            let (key, value) = line.split_once('=').unwrap();
            assert!(understood(key, value), "{line}");
        }
        for (key, value) in [
            ("cursors_time_on", "yes"),
            ("measures_on", "1"),
            ("cursors_time", "3"),
            ("retain", "always"),
            ("spectrum_window", "hamming"),
            ("spectrum_db_per_div", "7"),
            ("spectrum_ref", "abc"),
            ("spectrum_markers", "-1 5"),
            ("spectrum_levels", "low"),
            ("measures", "Vpp,Mean"),
        ] {
            assert!(!understood(key, value), "{key}={value}");
        }
        assert!(understood("measures", ""));
        assert!(understood("spectrum_ref", "-20"));
    }
}
