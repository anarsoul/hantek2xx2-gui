use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::cfg::{AwgType, DeviceFunction, DmmMode, Scale, TimeScale, TriggerMode};
use eframe::egui::{self, Color32, RichText};
use remote::Remote;

use crate::analysis::{self, Math, MathOp, Spectrum, SpectrumAverage, Volts, Window};
use crate::cfg::{BANDWIDTH_LIMITED_HZ, model_bandwidth_hz};
use crate::device::{
    self, AcquireMode, Applied, Command, DeviceHandle, Event, Found, Target, TestSignal,
};
use crate::export::{self, Saved};
use crate::format::{format_math, format_scale, format_si, format_volts, pretty_unit};
use crate::histogram::Histogram;
use crate::measure::{self, Measure};
use crate::reading::DmmReading;
use crate::retain::{self, Retain, Retained};
use crate::screen::{
    self, CHANNEL_COLORS, Graph, GraphLine, MATH_CHANNEL, Marker, Over, ScreenInfo, Trace,
};
use crate::settings::{Action, AwgSettings, Settings, V_DIVS, probe_factor};
use crate::state::State;
use hantek2xx2_lib::instrument::{DmmStatistics, TriggerState};

mod awg;
mod connect;
mod controls;
mod dmm;
mod presets;
mod readout;
mod remote;
mod settings_window;
mod spectrum;
mod wheel;

pub use connect::NETWORK_ADDRESS;
use presets::PresetsState;
pub use remote::Options as RemoteOptions;
pub use spectrum::SPECTRUM_DB_PER_DIV;
use spectrum::{PeakOf, SpectrumMarks, SpectrumOf};
use wheel::{Turned, Wheel, stepped};

const OK_COLOR: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x6a);
const WARN_COLOR: Color32 = Color32::from_rgb(0xe0, 0xa0, 0x30);
const ERROR_COLOR: Color32 = Color32::from_rgb(0xe0, 0x5a, 0x4f);
const IDLE_COLOR: Color32 = Color32::from_rgb(0x90, 0x98, 0xa0);

/// After the multimeter mode is changed here, readings can report the old
/// mode for a moment. Only later a different mode means it was changed on
/// the device.
const DMM_MODE_SETTLE: Duration = Duration::from_millis(1500);

/// How long the window gets to close by itself when the program is told to
/// end with a signal.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// The version of the program: see `build.rs`.
pub const VERSION: &str = env!("VERSION");

/// The program and the system, a line for each, for a log or a bug report.
pub fn versions() -> String {
    format!(
        "hantek2xx2-gui {VERSION}\n{} {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// What is told of the firmware of a device.
fn firmware_told(version: &str) -> String {
    format!("firmware {version}")
}

/// What a bug report is to tell: the versions and the device, if one is
/// connected.
fn info(device: Option<(&str, &str)>) -> String {
    let device = match device {
        Some((name, firmware)) => format!("{name}, {}", firmware_told(firmware)),
        None => "no device connected".to_owned(),
    };
    format!("{}{device}\n", versions())
}

/// What to do at the start without being asked.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Start {
    Idle,
    Connect,
    /// Connect, and capture.
    Run,
}

/// What the scope screen shows of a capture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// Volts over time.
    Time,
    /// Channel 2 over channel 1.
    Xy,
    /// Levels over frequency.
    Spectrum,
}

#[derive(PartialEq)]
enum Link {
    Disconnected,
    Connecting,
    Connected(String),
}

/// What is shown may be of a signal too fast for the sample rate.
struct Aliasing {
    /// Half of the sample rate.
    nyquist_hz: f64,
    /// What the input lets through, if that is known of the model.
    bandwidth_hz: Option<f64>,
    /// One of the last captures looked like it: see
    /// [`analysis::looks_aliased`].
    likely: bool,
}

/// For how many captures after one that looked aliased the screen goes on
/// saying so. Not every capture of such a signal looks like it, and what
/// the screen says is not to change with each.
const ALIASED_CAPTURES: u8 = 16;

pub struct ScopeApp {
    device: DeviceHandle,
    link: Link,

    settings: Settings,
    /// What the device has been told so far.
    applied: Option<Settings>,
    awg: AwgSettings,
    /// What the device has been told so far, once it has told what it is set
    /// to: nothing is sent before.
    awg_applied: Option<AwgSettings>,
    /// The tables of the arbitrary waveform.
    tables: awg::Tables,
    /// Whether the output of the generator is on, as the device told or as
    /// it was turned on or off here. Not known until the device has told.
    awg_output: Option<bool>,
    /// Whether the device has a generator, if it tells. One that has none
    /// puts out a square instead, the test signal.
    has_generator: Option<bool>,
    /// How many captures more are taken for aliased: see
    /// [`ALIASED_CAPTURES`].
    aliased_lately: u8,
    /// The version of the firmware of the device.
    firmware: String,
    test_signal: TestSignal,
    /// What the device has been told so far, once it has told what it is set
    /// to: nothing is sent before.
    test_signal_applied: Option<TestSignal>,

    /// The device is finding its settings by itself and answers nothing
    /// meanwhile.
    auto_setting: bool,

    mode: AcquireMode,
    sent_acquire: Option<AcquireMode>,
    waiting: bool,
    /// The scope was stopped at the device, with its `Run/Stop` key, while
    /// it captures for the program: nothing comes until it is started
    /// there or from here.
    halted: bool,
    /// The time base of the captures that were looked at for aliasing.
    capture_scale: TimeScale,

    traces: Vec<Trace>,
    /// The measurements below the screen, and the capture, settings and
    /// math they were last added of: other settings start them anew.
    /// The measurements that are shown, in the order of their columns.
    measures: Vec<Measure>,
    /// Whether they are shown, or leave their room to the screen.
    measures_on: bool,
    readout: measure::Readout,
    readout_of: Option<(u64, Settings, MathOp)>,
    /// The same for the highest peak of the spectrum, and what the spectrum
    /// was of: the channel, its volts to the division, the math and of how
    /// many captures it is the mean.
    peak_readout: measure::Readout,
    peak_readout_of: Option<(u64, PeakOf)>,
    /// Where the markers of the spectrum were put, in Hz: on the highest
    /// peak and twice its frequency until then.
    spectrum_markers: Option<[f64; 2]>,
    /// Where its cursors of levels were put, in its unit.
    spectrum_levels: Option<[f32; 2]>,
    /// What both read, for the rows of the cursors.
    spectrum_marks: SpectrumMarks,
    error: Option<String>,
    /// What went well, for the status bar.
    notice: Option<String>,

    /// Where the scope screen was in the last frame, to cut it out of a
    /// picture of the window.
    screen_rect: Option<egui::Rect>,
    /// How wide the right of the toolbar was in the last frame: it goes
    /// to a line of its own when the rest leaves too little room.
    toolbar_right_width: f32,
    /// How much higher than one line each the rows below the screen were
    /// in the last frame, wrapped in a narrow window. The screen leaves
    /// that much more room for them.
    rows_wrapped: f32,
    /// Pictures of the window that were asked for arrive here.
    shots: (
        Sender<Arc<egui::ColorImage>>,
        Receiver<Arc<egui::ColorImage>>,
    ),
    /// How saving a file ended arrives here.
    saves: (Sender<Saved>, Receiver<Saved>),
    /// The user is being asked where to save a file.
    saving: bool,
    /// The calibration record of the device, read to be saved to a file.
    record_to_save: Option<Vec<u8>>,
    /// Tables of the arbitrary waveform opened from a file arrive here.
    table_files: (Sender<export::Opened>, Receiver<export::Opened>),
    /// The user is being asked for a table to open.
    opening: bool,
    /// Where the last file was saved: the next is offered to go there, too.
    export_dir: Option<PathBuf>,

    /// What is remembered for the next run, as it was last written, and
    /// when to write it again.
    saved: State,
    save_at: Option<Instant>,
    /// The same as it is now.
    current: State,

    /// Cursors on the scope screen, in divisions from its centre. They are
    /// of this program alone, the device knows nothing of them.
    cursors_time_on: bool,
    cursors_time: [f32; 2],
    cursors_level_on: bool,
    cursors_level: [f32; 2],
    /// Draw a curve through the samples where they are far apart.
    smooth: bool,
    /// How long the traces of past captures stay on the screen.
    retain: Retain,
    /// The retained traces in colours for how often they pass a place, not
    /// in those of their channels.
    retain_graded: bool,
    retained: Retained,
    /// How often the place passed most was passed, for the legend of the
    /// graded picture: as of when the picture was made.
    retained_most: f32,
    /// What the retained traces are of: the settings they were captured at,
    /// and how they were drawn. Captures of anything else do not belong
    /// next to them.
    retained_of: Option<(Settings, bool, MathOp)>,
    /// The retained traces as the screen draws them, and whether they
    /// changed since that was made.
    retained_texture: Option<egui::TextureHandle>,
    retained_changed: bool,
    /// The histogram of the levels, gathered of the captures at the
    /// settings and between the cursors of `histogram_of`.
    histogram: Histogram,
    histogram_of: Option<HistogramOf>,
    histogram_on: bool,
    histogram_log: bool,
    /// What the wheel of the mouse turns where the pointer is, as the
    /// screen that was drawn tells it, and what is left of its turning.
    turned: Option<Turned>,
    /// The presets, and the window that asks for the name of one.
    presets: PresetsState,
    /// What is under the pointer on the screen, each part in its colour,
    /// for the status bar: of the draw before.
    pointed: Vec<(Color32, String)>,
    /// The window that tells the keys and what the mouse does is shown.
    help: bool,
    /// The window of the settings of the program and the device is shown.
    settings_open: bool,
    wheel: Wheel,
    view: View,
    math: MathOp,
    /// The channel the spectrum is of, or `MATH_CHANNEL`.
    spectrum_of: usize,
    /// Of how many captures the spectrum shown is the mean: 1 for the last
    /// one alone.
    spectrum_captures: usize,
    /// What the samples are weighted with for the spectrum.
    spectrum_window: Window,
    /// How many dB a division of the spectrum is.
    spectrum_db_per_div: f32,
    /// The level at the top of the spectrum, if it was put there: else it
    /// is found.
    spectrum_ref: Option<f32>,
    /// The level at the top as it was drawn last, and as it was when the
    /// levels began to be dragged.
    spectrum_top: f32,
    spectrum_drag_from: Option<f32>,
    spectrum_average: SpectrumAverage,
    /// The capture the last spectrum in the mean is of, by `captures`, and
    /// what it was made of: the channel, its volts to the division, and the
    /// math trace if it was that.
    spectrum_averaged: Option<(u64, SpectrumOf)>,
    /// The spectrum of one capture, kept for as long as it is drawn: the
    /// capture by `captures`, what it was made of, the seconds per division
    /// as bits.
    spectrum_single: Option<((u64, SpectrumOf, u64), Spectrum)>,
    /// How many captures have come.
    captures: u64,
    /// The last change of a time base, a scale or a probe, as the count of
    /// changes sent with it: a capture asked for before is in other units
    /// than the settings shown, to be neither drawn nor measured.
    rescaled_at: Applied,
    /// The changes the device had carried out before the capture shown.
    traces_applied: Applied,

    dmm_mode: DmmMode,
    /// The mode was chosen here and the device has not been told yet.
    dmm_mode_pending: bool,
    /// Whether the device was told to keep reading the multimeter.
    sent_dmm_read: Option<bool>,
    /// The function that `sync` saw last: `mode` is of the scope, which
    /// is followed anew when it is turned back to.
    function_was: DeviceFunction,
    /// Whether the window had the focus and the pointer in the last frame.
    attention: (bool, bool),
    dmm_mode_changed: Instant,
    dmm_reading: Option<DmmReading>,
    /// What the device tells of its readings.
    dmm_stats: Option<DmmStatistics>,

    /// Functions the connected device turned out not to have.
    unavailable: Vec<DeviceFunction>,
    /// Whether the MCP server is on, as it is remembered, and the server.
    mcp: bool,
    remote: Remote,
    /// Whether the device is put into its remote mode while it captures,
    /// as it is remembered: the worker is told when it changes.
    remote_mode: bool,
    /// What the device is connected through: the serial port or the
    /// address.
    through: String,
    /// What `Connect` connects to, the last that was chosen in its menu,
    /// and the address in the menu: both remembered.
    preferred: Target,
    network_address: String,
    /// What there is to connect to, as the worker found it.
    found: Found,

    rate_since: Instant,
    rate_count: u32,
    rate: f32,
}

impl ScopeApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        state: State,
        start: Start,
        target: Option<Target>,
        remote: RemoteOptions,
    ) -> Self {
        // For a fault of drawing: what draws, and with which driver.
        if let Some(render) = &cc.wgpu_render_state {
            let adapter = render.adapter.get_info();
            log::info!(
                "GPU adapter: {}, backend {:?}, device type {:?}, driver {:?}, {:?}",
                adapter.name,
                adapter.backend,
                adapter.device_type,
                adapter.driver,
                adapter.driver_info
            );
        }
        if let Some(gl) = &cc.gl {
            use eframe::glow::HasContext as _;
            // The context is the one of the window, current while the app
            // is made.
            let told = |name| unsafe { gl.get_parameter_string(name) };
            log::info!(
                "OpenGL renderer: {}, version {}, vendor {}",
                told(eframe::glow::RENDERER),
                told(eframe::glow::VERSION),
                told(eframe::glow::VENDOR)
            );
        }

        let device = DeviceHandle::spawn(cc.egui_ctx.clone());

        // Asked to end from outside, with a signal or by a closing terminal:
        // the device is not to stay locked. Closing the window does all
        // that is needed and ends the program before this gets any further.
        // A window that is not shown may not get to it, though: then the
        // device is left in order from here, and the program ended the hard
        // way, which the rest of it may not take well.
        let quit = device.quitter();
        let ctx = cc.egui_ctx.clone();
        let handler = ctrlc::set_handler(move || {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
            quit();
            std::thread::sleep(CLOSE_TIMEOUT);
            std::process::exit(0);
        });
        if let Err(error) = handler {
            log::warn!("can not catch signals: {}", error);
        }

        // The worker takes it to be on.
        if !state.remote_mode {
            device.send(Command::RemoteMode(false));
        }

        let mut app = Self {
            device,
            saved: state.clone(),
            save_at: None,
            current: state.clone(),
            link: Link::Disconnected,
            settings: Settings::default(),
            applied: None,
            awg: AwgSettings::default(),
            awg_applied: None,
            tables: awg::Tables::default(),
            awg_output: None,
            has_generator: None,
            aliased_lately: 0,
            firmware: String::new(),
            test_signal: TestSignal {
                frequency_hz: 1000,
                duty: 50,
            },
            test_signal_applied: None,
            auto_setting: false,
            mode: AcquireMode::Stop,
            sent_acquire: None,
            waiting: false,
            halted: false,
            capture_scale: TimeScale::ms1,
            traces: Vec::new(),
            measures: state.measures.clone(),
            measures_on: state.measures_on,
            readout: measure::Readout::default(),
            readout_of: None,
            peak_readout: measure::Readout::default(),
            peak_readout_of: None,
            spectrum_markers: state.spectrum_markers,
            spectrum_levels: state.spectrum_levels,
            spectrum_marks: SpectrumMarks::default(),
            cursors_time_on: state.cursors_time_on,
            cursors_time: state.cursors_time,
            cursors_level_on: state.cursors_level_on,
            cursors_level: state.cursors_level,
            smooth: true,
            retain: state.retain,
            retain_graded: state.retain_graded,
            retained: Retained::default(),
            retained_most: 0.0,
            retained_of: None,
            retained_texture: None,
            retained_changed: false,
            histogram: Histogram::default(),
            histogram_of: None,
            histogram_on: state.histogram_on,
            histogram_log: state.histogram_log,
            turned: None,
            help: false,
            settings_open: false,
            pointed: Vec::new(),
            presets: PresetsState::new(),
            wheel: Wheel::default(),
            view: View::Time,
            math: MathOp::Off,
            spectrum_of: 1,
            spectrum_captures: 1,
            spectrum_window: state.spectrum_window,
            spectrum_db_per_div: state.spectrum_db_per_div,
            spectrum_ref: state.spectrum_ref,
            spectrum_top: 0.0,
            spectrum_drag_from: None,
            spectrum_average: SpectrumAverage::default(),
            spectrum_averaged: None,
            spectrum_single: None,
            rescaled_at: 0,
            traces_applied: 0,
            captures: 0,
            error: None,
            notice: None,
            screen_rect: None,
            toolbar_right_width: 0.0,
            rows_wrapped: 0.0,
            shots: channel(),
            saves: channel(),
            saving: false,
            record_to_save: None,
            table_files: channel(),
            opening: false,
            export_dir: state.export_dir,
            dmm_mode: DmmMode::DcV,
            dmm_mode_pending: false,
            sent_dmm_read: None,
            function_was: DeviceFunction::Scope,
            attention: (false, false),
            dmm_mode_changed: Instant::now(),
            dmm_reading: None,
            dmm_stats: None,
            unavailable: Vec::new(),
            mcp: state.mcp,
            remote: Remote::new(remote),
            remote_mode: state.remote_mode,
            through: String::new(),
            preferred: state.target.clone(),
            network_address: state.network_address.clone(),
            found: Found::default(),
            rate_since: Instant::now(),
            rate_count: 0,
            rate: 0.0,
        };
        if start >= Start::Connect {
            app.connect(target.unwrap_or(Target::Serial(None)));
        }
        // The worker starts once there is a device.
        if start == Start::Run {
            app.mode = AcquireMode::Run;
        }
        app
    }

    fn connected(&self) -> bool {
        matches!(self.link, Link::Connected(_))
    }

    fn connect(&mut self, target: Target) {
        // Nothing would answer, and the window would wait for good.
        if self.device.gone() {
            self.error = Some(crate::device::failed());
            return;
        }
        self.error = None;
        self.link = Link::Connecting;
        self.sent_acquire = None;
        self.sent_dmm_read = None;
        self.device.send(Command::Connect(target));
    }

    fn disconnect(&mut self) {
        self.device.send(Command::Disconnect);
    }

    fn handle_events(&mut self) {
        let events: Vec<Event> = self.device.poll().collect();
        for event in events {
            match event {
                Event::Found(found) => self.found = found,
                Event::Connected(info, raw, has_generator, through, can) => {
                    self.link = Link::Connected(info);
                    self.through = through;
                    // Show what the device is set to. If that is not known,
                    // nothing is sent until it is: see `sync`.
                    self.unavailable.clear();
                    self.has_generator = has_generator;
                    self.test_signal_applied = None;
                    if has_generator == Some(false) || !can.generator {
                        self.unavailable.push(DeviceFunction::AWG);
                    }
                    if !can.multimeter {
                        self.unavailable.push(DeviceFunction::DMM);
                    }
                    if self.settings.can != can {
                        self.settings.can = can;
                        self.settings.fit();
                        self.retained.set_width(self.settings.h_divs());
                        self.limit_cursors();
                    }
                    self.awg_applied = None;
                    self.awg_output = None;
                    self.tables = awg::Tables::default();
                    // Connecting switches the device to the scope.
                    self.settings.function = DeviceFunction::Scope;
                    let stopped = raw
                        .as_ref()
                        .is_some_and(|raw| raw.state == TriggerState::Stopped);
                    self.applied = raw.map(|raw| {
                        self.settings.apply(&raw);
                        self.settings.clone()
                    });
                    self.traces.clear();
                    self.clear_retained();
                    // The scope says whether it captures, from the start:
                    // one that runs is captured from, one that is stopped
                    // is left so, until its key or `Run` starts it. Not
                    // one that waits for its single capture.
                    if self.applied.is_some()
                        && self.mode == AcquireMode::Stop
                        && self.settings.trigger_mode != TriggerMode::Single
                    {
                        self.mode = AcquireMode::Run;
                        self.function_was = DeviceFunction::Scope;
                        self.sent_acquire = Some(AcquireMode::Run);
                        // As it was read on connecting: the worker tells
                        // what it is a moment later.
                        self.halted = stopped;
                        self.device.send(Command::Follow);
                    }
                }
                Event::Firmware(version) => self.firmware = version,
                Event::Disconnected => {
                    self.link = Link::Disconnected;
                    // What this device did not have the next one may.
                    self.unavailable.clear();
                    self.has_generator = None;
                    self.firmware.clear();
                    self.auto_setting = false;
                    self.mode = AcquireMode::Stop;
                    self.sent_acquire = None;
                    self.sent_dmm_read = None;
                    self.dmm_reading = None;
                    self.dmm_stats = None;
                    self.waiting = false;
                    self.halted = false;
                }
                // One from before a change that is on its way: it has the
                // hold, the relative mode or the statistics of before.
                Event::Dmm(_, _, applied) if !self.device.is_current(applied) => {}
                Event::Dmm(reading, statistics, _) => {
                    // Follow a change of mode made on the device.
                    if let Some(mode) = reading.mode
                        && mode != self.dmm_mode
                        && !self.dmm_mode_pending
                        && self.dmm_mode_changed.elapsed() > DMM_MODE_SETTLE
                    {
                        self.dmm_mode = mode;
                    }
                    self.dmm_stats = statistics;
                    self.dmm_reading = Some(reading);
                }
                Event::Function(function, applied) => {
                    // As with the settings: not while a change is on its way.
                    if self.device.is_current(applied) {
                        self.settings.function = function;
                        // The settings that come next make them known.
                        if self.applied.is_some() {
                            self.applied = Some(self.settings.clone());
                        }
                    }
                }
                Event::Awg(read, applied) => match &self.awg_applied {
                    None => {
                        self.awg = AwgSettings::from_readback(&read);
                        self.awg_applied = Some(self.awg.clone());
                        self.awg_output = Some(read.output);
                    }
                    // Not while a change made here is still on its way.
                    Some(_) if self.device.is_current(applied) => {
                        self.awg.follow(&read);
                        self.awg_applied = Some(self.awg.clone());
                        self.awg_output = Some(read.output);
                    }
                    Some(_) => {}
                },
                Event::Arbitrary(read, applied) => self.tables.take(read, applied),
                // Not while a change made here is still on its way.
                Event::TestSignal(read, applied) => {
                    if self.test_signal_applied.is_none() || self.device.is_current(applied) {
                        // As far as the controls go: what they would
                        // bring within would be sent to the device as a
                        // change nobody made.
                        let read = TestSignal {
                            frequency_hz: read
                                .frequency_hz
                                .clamp(1, AwgType::Square.max_frequency()),
                            duty: read.duty.min(100),
                        };
                        self.test_signal = read;
                        self.test_signal_applied = Some(read);
                    }
                }
                Event::FunctionUnavailable(function) => {
                    self.unavailable.push(function.clone());
                    self.error = Some(format!(
                        "This device has no {}.",
                        function_name(&function).to_lowercase()
                    ));
                }
                Event::Settings(raw, applied) => {
                    // Follow what was changed on the device itself, with its
                    // controls or as a consequence of a change made here:
                    // moving a channel moves its trigger level along. Not
                    // while a change made here is still on its way, though.
                    if self.applied.is_none() {
                        // The first that could be read: whatever was
                        // changed in the window meanwhile was not sent.
                        self.settings.apply(&raw);
                        self.applied = Some(self.settings.clone());
                    } else if self.device.is_current(applied) {
                        self.settings.follow(&raw);
                        self.applied = Some(self.settings.clone());
                    }
                }
                Event::Capture(capture) => {
                    if capture.applied < self.rescaled_at {
                        continue;
                    }
                    self.traces_applied = capture.applied;
                    self.traces = screen::decode(&capture.frame, &self.settings);
                    // Of a capture that is still taken its parts come, each
                    // with what the one before had: only the whole counts.
                    // Nor does one of other channels than are on: the
                    // first after a channel was turned on or off may be of
                    // before that, and would stay in what is gathered.
                    let whole =
                        (self.settings.roll || capture.complete) && self.traces_of_enabled();
                    self.captures += 1;
                    self.aliased_lately = if self
                        .traces
                        .iter()
                        // Not of the lowest and highest of stretches:
                        // those go up and down all the time.
                        .any(|trace| trace.peaks.is_none() && analysis::looks_aliased(&trace.whole))
                    {
                        ALIASED_CAPTURES
                    } else {
                        self.aliased_lately.saturating_sub(1)
                    };
                    if whole && self.retain != Retain::Off {
                        self.keep_retained();
                        let math = self.math_trace();
                        self.retained.add(
                            self.traces
                                .iter()
                                .chain(math.as_ref().map(|math| &math.trace)),
                            self.smooth,
                            self.retain,
                            Instant::now(),
                        );
                        self.retained_changed = true;
                    }
                    if whole && self.gathers() {
                        self.keep_histogram();
                        self.add_to_histogram();
                    }
                    self.waiting = false;
                    self.rate_count += 1;
                }
                Event::Waiting => self.waiting = true,
                Event::Halted(halted) => self.halted = halted,
                Event::SingleTaken => {
                    self.waiting = false;
                    self.followed();
                }
                Event::AutoSetDone => self.auto_setting = false,
                Event::AcquireStopped => {
                    self.mode = AcquireMode::Stop;
                    self.waiting = false;
                    if let Some(sent) = &mut self.sent_acquire {
                        *sent = AcquireMode::Stop;
                    }
                }
                Event::CalibrationRecord(record) => self.record_to_save = Some(record),
                Event::Error(message) => {
                    if self.link == Link::Connecting {
                        self.link = Link::Disconnected;
                        // Run asked for at the start, with no device to
                        // run: it is not to go on once one is connected.
                        self.mode = AcquireMode::Stop;
                    }
                    self.error = Some(message);
                }
            }
        }

        let elapsed = self.rate_since.elapsed().as_secs_f32();
        if elapsed >= 1.0 {
            self.rate = self.rate_count as f32 / elapsed;
            self.rate_count = 0;
            self.rate_since = Instant::now();
        }
    }

    /// Reads the device back when the user turns to the window: it may have
    /// been changed with its own controls meanwhile. That is not done all
    /// the time because the device throws away the first key pressed on it
    /// after every command it gets.
    fn sync_on_attention(&mut self, ctx: &egui::Context) {
        let attention = ctx.input(|input| (input.focused, input.pointer.has_pointer()));
        let turned_to = (attention.0 && !self.attention.0) || (attention.1 && !self.attention.1);
        self.attention = attention;
        if turned_to && self.connected() {
            self.device.send(Command::Sync);
        }
    }

    /// Sends whatever changed in the UI to the device.
    fn sync(&mut self) {
        if !self.connected() {
            return;
        }
        // Until the device has told its settings there is nothing to
        // compare with: to send all of them would change what the user
        // did not change.
        if let Some(applied) = &self.applied {
            self.settings.carry_trigger_level(applied);
            let actions = self.settings.diff(Some(applied));
            let rescales =
                applied.time_scale != self.settings.time_scale
                    || applied.channels.iter().zip(&self.settings.channels).any(
                        |(applied, now)| applied.scale != now.scale || applied.probe != now.probe,
                    );
            let changed = *applied != self.settings;
            if !actions.is_empty() {
                self.device.send(Command::Apply(actions));
                if rescales {
                    self.rescaled_at = self.device.applies();
                }
            }
            if changed {
                self.applied = Some(self.settings.clone());
            }
        }

        if self.settings.function == DeviceFunction::AWG
            && let Some(applied) = &self.awg_applied
        {
            let actions = self.awg.diff(Some(applied));
            if !actions.is_empty() {
                self.device.send(Command::Apply(actions));
                self.awg_applied = Some(self.awg.clone());
            }
        }

        if let Some(applied) = self.test_signal_applied
            && applied != self.test_signal
        {
            let signal = self.test_signal;
            let mut actions: Vec<Action> = Vec::new();
            if signal.frequency_hz != applied.frequency_hz {
                actions.push(Box::new(move |d| {
                    d.set_frequency(f64::from(signal.frequency_hz))
                }));
            }
            if signal.duty != applied.duty {
                actions.push(Box::new(move |d| d.set_duty_cycle(f64::from(signal.duty))));
            }
            self.device.send(Command::Apply(actions));
            self.test_signal_applied = Some(signal);
        }

        // Run and Stop are what the `Run/Stop` key of the device is in
        // each function: of the scope, the hold of the multimeter, the
        // output of the generator. `mode` is of the scope alone, and kept
        // while the device is something else.
        let scope = self.settings.function == DeviceFunction::Scope;
        let dmm = self.settings.function == DeviceFunction::DMM;
        let mut follow = false;
        if self.settings.function != self.function_was {
            // A single capture that was waited for is given up.
            if self.function_was == DeviceFunction::Scope && self.mode == AcquireMode::Single {
                self.mode = AcquireMode::Stop;
            }
            self.function_was = self.settings.function.clone();
            // Back to the scope: it is followed as after connecting. One
            // that runs is captured from, one that was stopped with its
            // key is left so, and none is started for its single capture.
            if scope && self.mode == AcquireMode::Run {
                if self.settings.trigger_mode == TriggerMode::Single {
                    self.mode = AcquireMode::Stop;
                } else {
                    self.sent_acquire = Some(AcquireMode::Run);
                    follow = true;
                }
            }
        }
        // Of the capture it was stopped in. Kept while the device is
        // something else: the scope is still stopped when it is turned
        // back to, until the worker tells otherwise.
        if self.mode == AcquireMode::Stop {
            self.halted = false;
        }

        if dmm && self.dmm_mode_pending {
            let mode = self.dmm_mode;
            self.device.send(Command::Apply(vec![Box::new(move |d| {
                d.set_dmm_function(mode.function())
            })]));
            self.dmm_mode_pending = false;
            self.dmm_mode_changed = Instant::now();
            self.dmm_stats = None;
        }
        // The multimeter is read while the device is it: that takes
        // neither its keys nor its screen.
        let dmm_read = dmm;
        if self.sent_dmm_read != Some(dmm_read) {
            self.device.send(Command::Dmm(dmm_read));
            self.sent_dmm_read = Some(dmm_read);
            self.dmm_stats = None;
            self.dmm_reading = None;
        }
        // After the multimeter is no longer read: the worker ends the
        // remote mode with that, which capturing begins.
        if follow {
            self.device.send(Command::Follow);
        }

        // With the trigger mode Single the device stops after a capture, but
        // reading that capture starts it again: left to itself, Run would
        // go on and on. It is to end after the one capture then.
        let single = self.settings.trigger_mode == TriggerMode::Single;
        let acquire = match self.mode {
            // The scope stands still in the other functions: there is no
            // capture to ask for.
            _ if !scope => AcquireMode::Stop,
            AcquireMode::Run if single => AcquireMode::Single,
            mode => mode,
        };
        if self.sent_acquire.as_ref() != Some(&acquire) {
            self.device.send(Command::Acquire(acquire));
            self.sent_acquire = Some(acquire);
        }
    }

    // ------------------------------------------------------------------ UI

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            match &self.link {
                Link::Disconnected => self.connect_controls(ui),
                Link::Connecting => {
                    ui.add_enabled(false, egui::Button::new("Connect"));
                    ui.spinner();
                }
                Link::Connected(info) => {
                    let info = info.clone();
                    if ui.button("Disconnect").clicked() {
                        self.disconnect();
                    }
                    let name = ui.colored_label(OK_COLOR, info);
                    if !self.through.is_empty() {
                        name.on_hover_text(format!("Connected through {}.", self.through));
                    }
                }
            }

            ui.separator();

            for function in [
                DeviceFunction::Scope,
                DeviceFunction::DMM,
                DeviceFunction::AWG,
            ] {
                let label = function_name(&function);
                // Some are known only once the device has refused them.
                let available = !self.unavailable.contains(&function);
                // Each button straight in the row: a row wraps only the
                // widgets that are its own, not those of a `Ui` inside it.
                let selected = self.settings.function == function;
                if ui
                    .add_enabled(available, egui::Button::selectable(selected, label))
                    .on_disabled_hover_text(self.unavailable_hint(&function))
                    .clicked()
                {
                    self.settings.function = function;
                }
            }

            ui.separator();

            let scope = self.settings.function == DeviceFunction::Scope;
            // Also while a single capture is waited for: it can take
            // minutes at the slow time bases.
            let running = self.running();
            let label = if running { "Stop" } else { "Run" };
            // What the `Run/Stop` key of the device does in the function.
            let hint = match self.settings.function {
                DeviceFunction::Scope => "Start or stop continuous capture. Key: Space",
                DeviceFunction::DMM => {
                    "Hold or release the reading, as the device's Run/Stop key does. \
                     Key: Space"
                }
                DeviceFunction::AWG => {
                    "Turn the generator's output on or off, as the device's Run/Stop key \
                     does. Key: Space"
                }
            };
            if ui
                .add_enabled(
                    self.can_acquire(),
                    egui::Button::new(label)
                        .selected(running)
                        .min_size(egui::vec2(64.0, 0.0)),
                )
                .on_hover_text(hint)
                .clicked()
            {
                self.toggle_run();
            }
            if ui
                .add_enabled(self.can_single(), egui::Button::new("Single"))
                .on_hover_text(
                    "Take one capture and stop. While running, stop after the next \
                     capture. Key: S",
                )
                .clicked()
            {
                self.single();
            }
            if ui
                .add_enabled(self.can_auto(), egui::Button::new("Auto"))
                .on_hover_text(
                    "Let the device's auto set choose settings that show the signal. \
                     Key: A",
                )
                .clicked()
            {
                self.auto_set();
            }
            if self.auto_setting {
                ui.spinner();
                ui.label("Auto set in progress on the device…");
            }

            if scope {
                ui.separator();
                ui.selectable_value(&mut self.view, View::Time, "Time")
                    .on_hover_text("Voltage vs. time.");
                ui.selectable_value(&mut self.view, View::Xy, "XY")
                    .on_hover_text("Channel 2 (Y) vs. channel 1 (X).");
                ui.selectable_value(&mut self.view, View::Spectrum, "Spectrum")
                    .on_hover_text("Frequency spectrum (FFT) of the capture.");
            }

            // What keeps, away from what captures: at the right, on a line
            // of its own if the rest leaves too little room.
            let width = self.toolbar_right_width;
            if ui.available_rect_before_wrap().width() < width {
                ui.end_row();
            }
            ui.add_space((ui.available_rect_before_wrap().width() - width).max(0.0));
            let right = ui.horizontal(|ui| {
                self.presets_menu(ui);
                if scope {
                    ui.add_enabled_ui(self.can_export(), |ui| {
                        ui.menu_button("Export", |ui| {
                            if ui
                                .add(egui::Button::new("CSV…").shortcut_text("Ctrl+S"))
                                .on_hover_text(
                                    "Save the samples on screen: time relative to the \
                                     trigger and the voltage of each channel.",
                                )
                                .clicked()
                            {
                                self.export_csv(ui.ctx());
                            }
                            if ui
                                .add(egui::Button::new("PNG…").shortcut_text("Ctrl+P"))
                                .on_hover_text("Save an image of the scope screen.")
                                .clicked()
                            {
                                self.export_png(ui.ctx());
                            }
                        })
                        .response
                        .on_hover_text("Save the capture as CSV data or a PNG image.");
                    });
                }
                if ui
                    .add(egui::Button::new("⚙").selected(self.settings_open))
                    .on_hover_text(
                        "Device and program settings: test signal, MCP server, version info.",
                    )
                    .clicked()
                {
                    self.settings_open = !self.settings_open;
                    self.help = false;
                }
                // Both windows are in the middle: one of them at a time.
                if ui
                    .add(egui::Button::new("?").selected(self.help))
                    .on_hover_text("Keyboard and mouse shortcuts. Key: ? or F1")
                    .clicked()
                {
                    self.help = !self.help;
                    self.settings_open &= !self.help;
                }
            });
            let measured = right.response.rect.width();
            if measured != width {
                self.toolbar_right_width = measured;
                ui.ctx().request_repaint();
            }
        });
    }

    /// The keys and what the mouse does, in a window of its own.
    fn help_window(&mut self, ctx: &egui::Context) {
        let rows = |ui: &mut egui::Ui, id: &str, rows: &[(&str, &str)]| {
            egui::Grid::new(id)
                .num_columns(2)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    for (what, does) in rows {
                        ui.label(RichText::new(*what).strong());
                        ui.label(*does);
                        ui.end_row();
                    }
                });
        };
        egui::Window::new("Keys and mouse")
            .open(&mut self.help)
            .collapsible(false)
            .resizable(false)
            // In the middle, not over the toolbar its button is in.
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                rows(ui, "keys", &KEYS);
                ui.separator();
                rows(ui, "mouse", &MOUSE);
            });
    }

    /// Whether Run and Stop are to be had, and with the scope Single and
    /// Auto.
    fn can_acquire(&self) -> bool {
        self.connected()
            && !self.auto_setting
            && match self.settings.function {
                DeviceFunction::Scope => !self.settings.enabled_channels().is_empty(),
                // Without a reading too: one that was held before its
                // first reading came has none until it is released, and
                // Run does that.
                DeviceFunction::DMM => true,
                // Once the device has told whether it is on.
                DeviceFunction::AWG => self.awg_output.is_some(),
            }
    }

    fn can_single(&self) -> bool {
        self.can_acquire() && self.settings.function == DeviceFunction::Scope
    }

    /// Not while capturing: it is not known what the device does with Auto
    /// while it is locked.
    fn can_auto(&self) -> bool {
        self.can_acquire() && !self.running() && self.settings.function == DeviceFunction::Scope
    }

    fn can_export(&self) -> bool {
        self.settings.function == DeviceFunction::Scope
            && !self.traces.is_empty()
            && !self.traces_stale()
            && !self.saving
    }

    /// Whether the capture shown has the channels that are on, and no
    /// others.
    fn traces_of_enabled(&self) -> bool {
        let channels: Vec<usize> = self.traces.iter().map(|trace| trace.channel).collect();
        channels == self.settings.enabled_channels()
    }

    /// Whether the capture shown was taken at another time base, scale or
    /// probe than the settings are now.
    fn traces_stale(&self) -> bool {
        self.traces_applied < self.rescaled_at
    }

    /// Whether the keys of the device work while the program captures:
    /// with a device that has the remote mode, and is not put into it.
    fn keys_work(&self) -> bool {
        self.settings.can.remote_mode && !self.remote_mode
    }

    /// Whether it runs, as the LED of the device's `Run/Stop` key tells
    /// in each function: the scope captures, and not while it is stopped
    /// at the device; the reading of the multimeter is not held; the
    /// output of the generator is on. The last two are what the device
    /// told: it does not keep the hold when its function changes.
    fn running(&self) -> bool {
        match self.settings.function {
            DeviceFunction::Scope => self.mode != AcquireMode::Stop && !self.halted,
            DeviceFunction::DMM => self.dmm_reading.as_ref().is_some_and(|it| !it.hold),
            DeviceFunction::AWG => self.awg_output == Some(true),
        }
    }

    fn toggle_run(&mut self) {
        if self.running() {
            self.stop();
        } else {
            self.run();
        }
    }

    /// Stops the scope, as its `Run/Stop` key does: the program goes on
    /// following it, and captures again when it is started there. A
    /// single capture that is waited for is given up. With the
    /// multimeter the reading is held, with the generator the output is
    /// turned off, as that key does there.
    fn stop(&mut self) {
        let connected = self.connected();
        match self.settings.function {
            // Only a reading that there is: see `can_acquire`.
            DeviceFunction::DMM if connected => {
                if self.can_hold() {
                    self.set_hold(true);
                }
            }
            DeviceFunction::AWG if connected => self.set_awg_output(false),
            DeviceFunction::Scope if connected && self.mode != AcquireMode::Stop => {
                if !self.halted {
                    self.device.send(Command::Halt);
                }
                self.followed();
            }
            _ => self.mode = AcquireMode::Stop,
        }
    }

    /// The scope is stopped and the worker follows it, after `Stop` or a
    /// single capture: as the worker was asked for it, so that it is not
    /// asked again, which would start the scope.
    fn followed(&mut self) {
        self.halted = true;
        self.mode = AcquireMode::Run;
        let single = self.settings.trigger_mode == TriggerMode::Single;
        self.sent_acquire = Some(if single {
            AcquireMode::Single
        } else {
            AcquireMode::Run
        });
    }

    /// Starts continuous capture, and the scope if it was stopped at the
    /// device. With the multimeter the reading is released, with the
    /// generator the output is turned on.
    fn run(&mut self) {
        match self.settings.function {
            DeviceFunction::DMM => return self.set_hold(false),
            DeviceFunction::AWG => return self.set_awg_output(true),
            DeviceFunction::Scope => {}
        }
        if self.halted {
            // Asked for again: the worker starts the scope then.
            self.halted = false;
            self.sent_acquire = None;
        }
        self.mode = AcquireMode::Run;
    }

    fn single(&mut self) {
        // Make sure the request is seen as a new one.
        self.sent_acquire = None;
        self.halted = false;
        self.mode = AcquireMode::Single;
    }

    fn auto_set(&mut self) {
        self.auto_setting = true;
        self.device.send(Command::AutoSet);
    }

    fn export_csv(&mut self, ctx: &egui::Context) {
        let math = self.math_trace();
        let text = export::csv(&self.traces, &self.settings, math.as_ref());
        self.save(ctx, text.into_bytes(), export::CAPTURE_CSV);
    }

    fn export_png(&mut self, ctx: &egui::Context) {
        // The picture is taken of the next frame. Where it goes is asked
        // once it is there, so it shows the moment it was asked for.
        self.saving = true;
        let shots = self.shots.0.clone();
        let repaint = ctx.clone();
        ctx.request_screenshot(move |shot| {
            let _ = shots.send(shot);
            repaint.request_repaint();
        });
    }

    /// What is to be remembered for the next run, as it is now.
    fn state(&self, ctx: &egui::Context) -> State {
        // The size the window has when it is not made as large as the
        // screen: that is not a size to start with.
        let window = ctx.input(|input| {
            let viewport = input.viewport();
            let plain = viewport.maximized != Some(true)
                && viewport.fullscreen != Some(true)
                && viewport.minimized != Some(true);
            viewport
                .inner_rect
                .filter(|_| plain)
                .map(|rect| [rect.width(), rect.height()])
        });
        State {
            window: window.or(self.saved.window),
            ..self.shown_state()
        }
    }

    /// The state as it is now, with the window as it was remembered: the
    /// fields themselves, where `current` is of the draw before.
    fn shown_state(&self) -> State {
        State {
            window: self.saved.window,
            cursors_time_on: self.cursors_time_on,
            cursors_time: self.cursors_time,
            cursors_level_on: self.cursors_level_on,
            cursors_level: self.cursors_level,
            export_dir: self.export_dir.clone(),
            mcp: self.mcp,
            remote_mode: self.remote_mode,
            target: self.preferred.clone(),
            network_address: self.network_address.clone(),
            retain: self.retain,
            retain_graded: self.retain_graded,
            histogram_on: self.histogram_on,
            histogram_log: self.histogram_log,
            measures: self.measures.clone(),
            measures_on: self.measures_on,
            spectrum_window: self.spectrum_window,
            spectrum_db_per_div: self.spectrum_db_per_div,
            spectrum_ref: self.spectrum_ref,
            spectrum_markers: self.spectrum_markers,
            spectrum_levels: self.spectrum_levels,
        }
    }

    /// Writes what is to be remembered once it has changed and then stayed
    /// for a moment: not for every step of a window being resized.
    fn remember(&mut self, ctx: &egui::Context) {
        const SETTLE: Duration = Duration::from_secs(1);
        self.current = self.state(ctx);
        if self.current == self.saved {
            self.save_at = None;
            return;
        }
        match self.save_at {
            Some(at) if Instant::now() >= at => {
                self.current.save();
                self.saved = self.current.clone();
                self.save_at = None;
            }
            Some(_) => {}
            None => self.save_at = Some(Instant::now() + SETTLE),
        }
        ctx.request_repaint_after(SETTLE);
    }

    /// The keys that do what the buttons do. Not while something is being
    /// typed in.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = |modifiers: egui::Modifiers, key: egui::Key| {
            ctx.input_mut(|input| input.consume_key(modifiers, key))
        };
        let plain = egui::Modifiers::NONE;
        let command = egui::Modifiers::COMMAND;
        let scope = self.settings.function == DeviceFunction::Scope;

        if pressed(plain, egui::Key::Questionmark) || pressed(plain, egui::Key::F1) {
            self.help = !self.help;
            self.settings_open &= !self.help;
        }
        if (self.help || self.settings_open) && pressed(plain, egui::Key::Escape) {
            self.help = false;
            self.settings_open = false;
        }

        if pressed(command, egui::Key::S) && self.can_export() {
            self.export_csv(ctx);
        }
        if pressed(command, egui::Key::P) && self.can_export() {
            self.export_png(ctx);
        }
        if pressed(plain, egui::Key::Space) && self.can_acquire() {
            self.toggle_run();
        }
        if pressed(plain, egui::Key::S) && self.can_single() {
            self.single();
        }
        if pressed(plain, egui::Key::A) && self.can_auto() {
            self.auto_set();
        }
        if scope && pressed(plain, egui::Key::H) {
            self.histogram_on = !self.histogram_on;
            if self.histogram_on {
                self.view = View::Time;
            }
        }
        if scope && pressed(plain, egui::Key::M) {
            self.measures_on = !self.measures_on;
        }
        if self.settings.function == DeviceFunction::DMM {
            if pressed(plain, egui::Key::H) && self.can_hold() {
                self.toggle_hold();
            }
            if pressed(plain, egui::Key::R) && self.can_relative() {
                self.toggle_relative();
            }
        }
        if !scope || self.auto_setting {
            return;
        }

        if pressed(plain, egui::Key::ArrowRight) {
            self.step_time_base(1);
        }
        if pressed(plain, egui::Key::ArrowLeft) {
            self.step_time_base(-1);
        }
        if pressed(plain, egui::Key::ArrowUp) {
            self.step_scale(self.scale_channel(), 1);
        }
        if pressed(plain, egui::Key::ArrowDown) {
            self.step_scale(self.scale_channel(), -1);
        }
        if pressed(plain, egui::Key::T) && self.can_trigger_at_half() {
            self.trigger_at_half();
        }
        for (key, channel) in [egui::Key::Num1, egui::Key::Num2].into_iter().zip(0..) {
            if pressed(plain, key) {
                let enabled = &mut self.settings.channels[channel].enabled;
                *enabled = !*enabled;
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match (&self.error, &self.notice) {
                (Some(message), _) => {
                    ui.colored_label(ERROR_COLOR, format!("Error: {}", message));
                    if ui.small_button("Dismiss").clicked() {
                        self.error = None;
                    }
                }
                (None, notice) => {
                    self.state_hint(ui);
                    if let Some(notice) = notice {
                        ui.separator();
                        ui.label(notice);
                    }
                }
            }
            // From the right: how fast the captures come, and left of it
            // what is under the pointer. The screen that is drawn after
            // this tells it anew.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // The multimeter has no captures.
                if self.mode == AcquireMode::Run
                    && !self.halted
                    && self.settings.function == DeviceFunction::Scope
                {
                    ui.label(format!("{:.1} captures/s", self.rate));
                    if !self.pointed.is_empty() {
                        ui.separator();
                    }
                }
                for (color, text) in self.pointed.drain(..).rev() {
                    ui.colored_label(color, text);
                }
            });
        });
    }

    /// Whether the device is put into its remote mode while it captures:
    /// at once if it captures now.
    fn set_remote_mode(&mut self, on: bool) {
        if on != self.remote_mode {
            self.remote_mode = on;
            self.device.send(Command::RemoteMode(on));
        }
    }

    /// What state the program is in and what to do about it.
    fn state_hint(&self, ui: &mut egui::Ui) {
        if !self.connected() {
            ui.weak(
                "Plug in a Hantek 2xx2 handheld oscilloscope and press Connect. To try the \
                 program without one, start the virtual oscilloscope hantek2xx2-sim first.",
            );
            return;
        }
        if self.applied.is_none() {
            ui.weak("Reading the settings from the device.");
            return;
        }
        if self.halted && self.settings.function == DeviceFunction::Scope {
            ui.label(RichText::new("Stopped.").strong().color(WARN_COLOR));
            ui.weak(
                "The scope is stopped and the device's own keys work. Press Run or the \
                 device's Run/Stop key to capture.",
            );
            return;
        }
        let stopped = match self.settings.function {
            DeviceFunction::Scope => self.mode == AcquireMode::Stop,
            // Held, which is what `Stop` does there.
            DeviceFunction::DMM => self.dmm_reading.as_ref().is_some_and(|it| it.hold),
            DeviceFunction::AWG => false,
        };
        if stopped && self.settings.function == DeviceFunction::Scope {
            ui.label(RichText::new("Stopped.").strong().color(WARN_COLOR));
        }
        let can = self.settings.can;
        let keys_work = can.keys_while_capturing || self.keys_work();
        ui.weak(match (&self.settings.function, stopped) {
            (DeviceFunction::Scope, true) if keys_work => "Press Run to capture.",
            (DeviceFunction::Scope, false) if keys_work => "Running. The device's own keys work.",
            (DeviceFunction::Scope, true) => {
                "The device's own keys work. Press Run to capture here; this locks the \
                 device's keys and screen until Stop. To capture without locking them, \
                 turn off Remote mode in Settings."
            }
            (DeviceFunction::Scope, false) => {
                "Running. The device's keys and screen are locked until Stop."
            }
            // The device is locked for the scope alone: its message would
            // be over the reading.
            (DeviceFunction::DMM, true) => {
                "The reading is held. Press Run or the device's Run/Stop key to release it."
            }
            (DeviceFunction::DMM, false) => "Reading the multimeter. The device's own keys work.",
            (DeviceFunction::AWG, _) => "Ready",
        });
    }

    /// Asks the user where to save `contents` and saves them there.
    fn save(&mut self, ctx: &egui::Context, contents: Vec<u8>, kind: export::Kind) {
        self.saving = true;
        self.notice = None;
        export::save(
            contents,
            kind,
            self.export_dir.clone(),
            self.saves.0.clone(),
            ctx.clone(),
        );
    }

    /// Takes what the export was waiting for: a picture of the window to
    /// save, or word of a file being saved.
    fn handle_export(&mut self, ctx: &egui::Context) {
        // One that was asked for twice is saved once.
        if let Some(record) = self.record_to_save.take()
            && !self.saving
        {
            self.save(ctx, record, export::CALIBRATION_RECORD);
        }
        while let Ok(shot) = self.shots.1.try_recv() {
            self.saving = false;
            let png = match self.screen_rect {
                Some(rect) => export::png(&shot, rect, ctx.pixels_per_point()),
                None => Err("the scope screen is not visible".to_owned()),
            };
            match png {
                Ok(file) => self.save(ctx, file, export::CAPTURE_PNG),
                Err(message) => self.error = Some(format!("could not create the image: {message}")),
            }
        }
        while let Ok(saved) = self.saves.1.try_recv() {
            self.saving = false;
            match saved {
                Ok(Some(path)) => {
                    self.notice = Some(format!("Saved {}", path.display()));
                    self.export_dir = path.parent().map(PathBuf::from);
                }
                Ok(None) => {}
                Err(message) => self.error = Some(format!("could not save the file: {message}")),
            }
        }
    }

    fn clear_retained(&mut self) {
        if self.retained.captures() > 0 {
            self.retained.clear();
            self.retained_changed = true;
        }
        // The texture is written only where the new traces pass: one kept
        // would show the old ones elsewhere, if a capture is added before
        // the screen is next drawn.
        self.retained_texture = None;
    }

    /// The wheel of the mouse over the screen: a step for each notch, up for
    /// closer. The time base, or with Shift the scale of a channel.
    fn turn_wheel(&mut self, ctx: &egui::Context) {
        let Some(turned) = self.turned.take().filter(|_| !self.auto_setting) else {
            self.wheel.away();
            return;
        };
        let steps = self.wheel.turn(Wheel::moved(ctx));
        if steps == 0 {
            return;
        }
        let shift = ctx.input(|input| input.modifiers.shift);
        match turned {
            Turned::Scale(channel) => self.step_scale(channel, steps),
            Turned::TimeBase if shift => self.step_scale(self.scale_channel(), steps),
            Turned::TimeBase => self.step_time_base(steps),
        }
    }

    /// The time base `by` steps faster than it is.
    fn step_time_base(&mut self, by: i32) {
        // In order, the fastest first.
        let scales: Vec<TimeScale> = TimeScale::offered(self.settings.can).collect();
        if let Some(at) = scales.iter().position(|s| *s == self.settings.time_scale) {
            self.settings.time_scale = scales[stepped(scales.len(), at, -by)].clone();
        }
    }

    /// The scale of a channel, 1-based, `by` steps smaller than it is: the
    /// trace as much larger.
    fn step_scale(&mut self, channel: usize, by: i32) {
        // In order, the smallest first.
        let scales: Vec<Scale> = Scale::offered(self.settings.can).collect();
        let scale = &mut self.settings.channels[channel - 1].scale;
        if let Some(at) = scales.iter().position(|s| s == scale) {
            *scale = scales[stepped(scales.len(), at, -by)].clone();
        }
    }

    /// Puts the trigger level halfway between the least and the most of
    /// the channel the trigger is of, as it is on the screen.
    fn trigger_at_half(&mut self) {
        let middle = self
            .trace_of(self.settings.trigger_source)
            .and_then(Trace::middle);
        if let Some(middle) = middle {
            let limit = V_DIVS / 2.0;
            let units = self.settings.units_per_div();
            self.settings.trigger_level_div =
                ((middle * units).round() / units).clamp(-limit, limit);
        }
    }

    /// Whether there is a trigger level to put anywhere: not while the
    /// device finds one, nor without a capture of its channel.
    fn can_trigger_at_half(&self) -> bool {
        !self.auto_setting && self.trace_of(self.settings.trigger_source).is_some()
    }

    /// The channel whose scale the keys and the wheel with Shift are of:
    /// the one the trigger is of, or the one that is on if that is not.
    fn scale_channel(&self) -> usize {
        let source = self.settings.trigger_source;
        if self.settings.channels[source - 1].enabled {
            return source;
        }
        self.settings
            .channels
            .iter()
            .position(|channel| channel.enabled)
            .map_or(source, |idx| idx + 1)
    }

    /// Keeps the time cursors on the screen of the device.
    fn limit_cursors(&mut self) {
        let limit = self.settings.h_divs() / 2.0;
        self.cursors_time = self.cursors_time.map(|div| div.clamp(-limit, limit));
    }

    /// Why a function is not to be had.
    fn unavailable_hint(&self, function: &DeviceFunction) -> &'static str {
        if device::has_function(self.settings.can, function) {
            "Not available on this device."
        } else {
            "Not supported by this program for this device yet."
        }
    }

    /// Whether the histogram of the levels is gathered now: where it is
    /// shown.
    fn gathers(&self) -> bool {
        self.histogram_on && self.view == View::Time
    }

    /// Where on the screen the histogram counts the samples, in divisions
    /// from the left: between the time cursors if they are on.
    fn histogram_window(&self) -> Option<[f32; 2]> {
        self.cursors_time_on.then(|| {
            let [a, b] = self
                .cursors_time
                .map(|div| div + self.settings.h_divs() / 2.0);
            [a.min(b), a.max(b)]
        })
    }

    /// Keeps the histogram only as long as it is of what is captured now,
    /// as the retained traces are, and of the same window.
    fn keep_histogram(&mut self) {
        let of = self.gathers().then(|| HistogramOf {
            settings: self.settings.clone(),
            math: self.math,
            window: self.histogram_window(),
        });
        if of != self.histogram_of {
            self.histogram.clear();
            self.histogram_of = of;
        }
    }

    /// Counts the traces of the capture shown.
    fn add_to_histogram(&mut self) {
        let window = self
            .histogram_window()
            .unwrap_or([0.0, self.settings.h_divs()]);
        let math = self.math_trace();
        self.histogram.add(
            self.traces
                .iter()
                .chain(math.as_ref().map(|math| &math.trace)),
            window,
        );
    }

    /// What the histogram tells, below the screen: of how many captures,
    /// and the mean and the spread of each trace.
    fn histogram_label(&self, math: Option<&Math>) -> Vec<(Color32, String)> {
        let mut lines = vec![(
            IDLE_COLOR,
            match self.histogram.captures() {
                1 => "Histogram of 1 capture:".to_owned(),
                n => format!("Histogram of {n} captures:"),
            },
        )];
        for counts in self.histogram.traces() {
            let (Some(mean), Some(spread)) = (counts.mean(), counts.spread()) else {
                continue;
            };
            let (name, mean, spread) = if counts.channel == MATH_CHANNEL {
                let Some(math) = math else { continue };
                (
                    "M".to_owned(),
                    format_math(mean * math.per_div, math.unit),
                    format_math(spread * math.per_div, math.unit),
                )
            } else {
                let channel = &self.settings.channels[counts.channel - 1];
                let per_div = channel.scale.raw_value() * probe_factor(&channel.probe);
                (
                    format!("CH{}", counts.channel),
                    format_volts((mean - channel.offset_div) * per_div),
                    format_volts(spread * per_div),
                )
            };
            lines.push((
                screen::color_of(counts.channel),
                format!("{name}  mean {mean}   σ {spread}"),
            ));
        }
        lines
    }

    /// Keeps the retained traces only as long as they are of what is
    /// captured now: at other settings the traces are elsewhere on the
    /// screen, and mean something else.
    fn keep_retained(&mut self) {
        let same = self.retain != Retain::Off
            && self
                .retained_of
                .as_ref()
                .is_some_and(|(settings, smooth, math)| {
                    *settings == self.settings && *smooth == self.smooth && *math == self.math
                });
        if !same {
            self.clear_retained();
            self.retained_of = (self.retain != Retain::Off)
                .then(|| (self.settings.clone(), self.smooth, self.math));
        }
    }

    /// The retained traces for the screen, made anew only if there is
    /// another capture in them.
    fn retained_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if self.retained.captures() == 0 {
            self.retained_texture = None;
            self.retained_changed = false;
            return None;
        }
        let options = egui::TextureOptions::LINEAR;
        if self.retained_changed || self.retained_texture.is_none() {
            // Once: it goes over the whole picture.
            let picture = self.retained.image(self.retain_graded);
            self.retained_most = picture.most.unwrap_or(0.0);
            let texture = self.retained_texture.get_or_insert_with(|| {
                let clear = egui::ColorImage::filled(retain::SIZE, Color32::TRANSPARENT);
                ctx.load_texture("retained", clear, options)
            });
            // Only the rows traces passed: the rest stays clear until the
            // picture is cleared, and that drops the texture.
            if !picture.rows.is_empty() {
                texture.set_partial([0, picture.rows.start], picture.image, options);
            }
        }
        self.retained_changed = false;
        self.retained_texture.as_ref().map(|texture| texture.id())
    }

    fn scope(&mut self, ui: &mut egui::Ui) {
        self.keep_retained();
        // A histogram started anew while nothing comes in has what is
        // shown in it.
        // Not if a channel was turned on or off since it was taken: the
        // histogram would keep a channel that is off.
        self.keep_histogram();
        if self.gathers()
            && self.histogram.captures() == 0
            && !self.traces.is_empty()
            && self.traces_of_enabled()
        {
            self.add_to_histogram();
        }
        let retained = if self.view == View::Time {
            self.retained_texture(ui.ctx())
        } else {
            None
        };

        let settings = &self.settings;

        let mut caption = String::new();
        for (idx, channel) in settings.channels.iter().enumerate() {
            if channel.enabled {
                let scale = format_scale(&channel.scale, &channel.probe);
                caption += &format!("CH{} {}/div    ", idx + 1, scale);
            }
        }
        caption += &format!("H {}/div", pretty_unit(&settings.time_scale));
        if self.retain != Retain::Off && self.view == View::Time {
            caption += &format!("    {} retained", self.retained.captures());
        }

        // A change of the time base makes the device start over.
        if self.capture_scale != settings.time_scale {
            self.capture_scale = settings.time_scale.clone();
            self.aliased_lately = 0;
        }
        let (state, state_color) = match (&self.link, self.mode, self.waiting) {
            (Link::Connected(_), AcquireMode::Stop, _) => ("STOP".to_owned(), ERROR_COLOR),
            (Link::Connected(_), _, _) if self.halted => ("STOP".to_owned(), ERROR_COLOR),
            (Link::Connected(_), _, waiting) => {
                if waiting {
                    ("WAIT".to_owned(), WARN_COLOR)
                } else {
                    ("RUN".to_owned(), OK_COLOR)
                }
            }
            _ => ("OFFLINE".to_owned(), IDLE_COLOR),
        };

        let offsets: Vec<Marker> = settings
            .channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| channel.enabled)
            .map(|(idx, channel)| Marker {
                channel: idx + 1,
                div: channel.offset_div,
                told: format!(
                    "CH{} {:+.2} div, {}",
                    idx + 1,
                    channel.offset_div,
                    format_volts(
                        channel.offset_div
                            * channel.scale.raw_value()
                            * probe_factor(&channel.probe)
                    )
                ),
            })
            .collect();

        // The level of the trigger is on the screen, not in volts: what it
        // is in those is by the scale and the position of its channel.
        let trigger_told = {
            let source = &settings.channels[settings.trigger_source - 1];
            let per_div = source.scale.raw_value() * probe_factor(&source.probe);
            format!(
                "Trigger {}",
                format_volts((settings.trigger_level_div - source.offset_div) * per_div)
            )
        };

        let math = self.math_trace();
        if let Some(math) = &math {
            caption += &format!("    M {}/div", format_math(math.per_div, math.unit));
        }

        // The measurements of each trace, the row of how it is shown, and
        // the two rows of cursors, which XY has none of.
        let cursors = if self.view == View::Xy { 0 } else { 2 };
        let table = self.readout_table(ui, math.as_ref(), ui.available_width());
        // What the histogram found has one too.
        let rows = self.readout_lines(&table) + 1 + cursors + self.gathers() as usize;
        let readout_height = 24.0 * rows as f32 + self.rows_wrapped;
        let mut size = ui.available_size();
        size.y = (size.y - readout_height).max(100.0);

        self.screen_rect = Some(egui::Rect::from_min_size(ui.cursor().min, size));
        if self.view != View::Spectrum {
            self.spectrum_averaged = None;
        }
        match self.view {
            View::Xy => self.xy_view(ui, size, &state, state_color),
            View::Spectrum => {
                self.spectrum_view(ui, size, math.as_ref(), &state, state_color);
            }
            View::Time => {
                let action = screen::show(
                    ui,
                    size,
                    &ScreenInfo {
                        traces: &self.traces,
                        math: math.as_ref().map(|math| &math.trace),
                        h_divs: settings.h_divs() as usize,
                        units_per_div: settings.units_per_div(),
                        offsets: &offsets,
                        trigger: Some(Marker {
                            channel: settings.trigger_source,
                            div: settings.trigger_level_div,
                            told: trigger_told,
                        }),
                        time_div: settings.time_offset_div,
                        cursors_time: self.cursors_time_on.then_some(self.cursors_time),
                        cursors_level: self.cursors_level_on.then_some(self.cursors_level),
                        smooth: self.smooth,
                        retained,
                        retained_alone: self.retain_graded,
                        histogram: self.gathers().then_some(&self.histogram),
                        histogram_log: self.histogram_log,
                        caption: &caption,
                        state: &state,
                        state_color,
                        stale: !self.connected(),
                    },
                );

                // Under the pointer: the time from the trigger point, and
                // what each trace would be at there.
                if let Some([x, y]) = action.pointer {
                    let settings = &self.settings;
                    let time =
                        (x - settings.time_offset_div) as f64 * settings.time_scale.secs_per_div();
                    self.pointed
                        .push((IDLE_COLOR, format!("t {}", format_si(time, "s"))));
                    for (idx, channel) in settings.channels.iter().enumerate() {
                        if !channel.enabled {
                            continue;
                        }
                        let per_div = channel.scale.raw_value() * probe_factor(&channel.probe);
                        self.pointed.push((
                            CHANNEL_COLORS[idx],
                            format!(
                                "CH{} {}",
                                idx + 1,
                                format_volts((y - channel.offset_div) * per_div)
                            ),
                        ));
                    }
                    if let Some(math) = &math {
                        self.pointed.push((
                            screen::color_of(MATH_CHANNEL),
                            format!("M {}", format_math(y * math.per_div, math.unit)),
                        ));
                    }
                }
                // The wheel is of the time base, and of the scale of the
                // channel whose marker the pointer is over.
                match action.over {
                    Some(Over::Screen) => self.turned = Some(Turned::TimeBase),
                    Some(Over::Channel(channel)) => self.turned = Some(Turned::Scale(channel)),
                    None => {}
                }
                // What was dragged on the screen. The sync that follows every frame
                // sends it to the device.
                if let Some((channel, div)) = action.channel_offset {
                    self.settings.channels[channel - 1].offset_div = div;
                }
                if let Some(div) = action.trigger_level {
                    self.settings.trigger_level_div = div;
                }
                if let Some(div) = action.time_div {
                    self.settings.time_offset_div = div;
                }

                if let Some((idx, div)) = action.cursor_time {
                    self.cursors_time[idx] = div;
                }
                if let Some((idx, div)) = action.cursor_level {
                    self.cursors_level[idx] = div;
                }
            }
        }

        if let Some(outer) = self.screen_rect {
            self.aliasing_badge(ui, outer, &state);
            if retained.is_some() && self.retain_graded {
                self.graded_legend(ui, outer, &caption);
            }
        }

        self.turn_wheel(ui.ctx());
        self.measure(ui.ctx(), math.as_ref());
        self.readout(ui, math.as_ref(), &table);
        let mut wrapped = self.shown_row(ui);
        if self.gathers() {
            let row = ui.horizontal_wrapped(|ui| {
                for (color, text) in self.histogram_label(math.as_ref()) {
                    ui.colored_label(color, text);
                }
            });
            wrapped += beyond_line(ui, row.response.rect);
        }
        if self.view != View::Xy {
            wrapped += self.cursor_readout(ui);
        }
        if wrapped != self.rows_wrapped {
            self.rows_wrapped = wrapped;
            ui.ctx().request_repaint();
        }
    }

    /// Whether what is shown may be of a signal too fast for the rate it
    /// was sampled at, which the device does not keep out: see
    /// [`model_bandwidth_hz`].
    fn aliasing(&self) -> Option<Aliasing> {
        let model_hz = match &self.link {
            Link::Connected(info) => model_bandwidth_hz(info),
            _ => model_bandwidth_hz(""),
        };
        let time_scale = self.settings.time_scale.secs_per_div();
        let mut found: Option<Aliasing> = None;
        for trace in &self.traces {
            let Some(channel) = self.settings.channels.get(trace.channel.wrapping_sub(1)) else {
                continue;
            };
            let aliasing = Aliasing {
                nyquist_hz: trace.captured_per_div() as f64 / time_scale / 2.0,
                bandwidth_hz: if channel.bw_limit {
                    Some(BANDWIDTH_LIMITED_HZ)
                } else {
                    model_hz
                },
                likely: self.aliased_lately > 0,
            };
            if aliasing
                .bandwidth_hz
                .is_some_and(|bandwidth_hz| aliasing.nyquist_hz >= bandwidth_hz)
            {
                continue;
            }
            // Of the channels shown, the one that lets the most through.
            let worse = found
                .as_ref()
                .is_none_or(|found| aliasing.bandwidth_hz > found.bandwidth_hz);
            if worse {
                found = Some(aliasing);
            }
        }
        found
    }

    /// What the colours of the graded picture stand for, in the header of
    /// the screen after its caption: so it is in a PNG of the screen too.
    fn graded_legend(&self, ui: &mut egui::Ui, outer: egui::Rect, caption: &str) {
        const BAR: egui::Vec2 = egui::vec2(72.0, 8.0);
        const STEPS: usize = 24;

        let font = egui::FontId::proportional(12.0);
        let painter = ui.painter();
        let width = |text: &str| {
            painter
                .layout_no_wrap(text.to_owned(), font.clone(), IDLE_COLOR)
                .size()
                .x
        };
        // The caption begins at the left edge of the graticule, 18 from
        // that of the screen.
        let mut x = outer.left() + 18.0 + width(caption) + 16.0;
        let top = outer.top() + 5.0;
        let start = x;
        x = painter
            .text(
                egui::pos2(x, top),
                egui::Align2::LEFT_TOP,
                "1",
                font.clone(),
                IDLE_COLOR,
            )
            .right()
            + 5.0;
        let step = BAR.x / STEPS as f32;
        for idx in 0..STEPS {
            painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(x + idx as f32 * step, top + 4.0),
                    egui::vec2(step + 0.5, BAR.y),
                ),
                0.0,
                retain::grade(idx as f32 / (STEPS - 1) as f32),
            );
        }
        x += BAR.x + 5.0;
        let most = retain::graded_most(self.retained_most);
        let end = painter.text(
            egui::pos2(x, top),
            egui::Align2::LEFT_TOP,
            format!("{most:.0}"),
            font,
            IDLE_COLOR,
        );
        let rect = egui::Rect::from_min_max(egui::pos2(start, top), end.max);
        ui.interact(rect, ui.scope_id().with("graded"), egui::Sense::hover())
            .on_hover_text(
                "Colour scale: how many retained traces passed through each point. The \
                 scale is logarithmic.",
            );
    }

    /// Says in the header of the screen, left of the state, at what rate
    /// the device samples, dim, and as a warning instead that what is shown
    /// is aliased if a capture looks like it. That it only can be is so at
    /// most time bases and is no news: pointing at the rate tells it.
    fn aliasing_badge(&self, ui: &mut egui::Ui, outer: egui::Rect, state: &str) {
        // A screen less wide has no room for all of it beside the caption.
        const WIDE: f32 = 900.0;

        let Some(trace) = self.traces.first() else {
            return;
        };
        let rate_hz = trace.captured_per_div() as f64 / self.settings.time_scale.secs_per_div();
        let rate = format_si(rate_hz, "Sa/s");
        let stretches = trace.peaks.is_some();
        let band = self.traces.iter().any(Trace::is_band);
        let aliasing = self.aliasing();
        let (text, color) = match &aliasing {
            _ if band => ("Min/max only".to_owned(), WARN_COLOR),
            Some(aliasing) if aliasing.likely => {
                let text = match aliasing.bandwidth_hz {
                    Some(bandwidth_hz) if outer.width() >= WIDE => format!(
                        "Aliasing likely: Fs/2 {} < {} input",
                        format_si(aliasing.nyquist_hz, "Hz"),
                        format_si(bandwidth_hz, "Hz")
                    ),
                    _ => "Aliasing likely".to_owned(),
                };
                (text, WARN_COLOR)
            }
            _ if stretches => (format!("{rate}, min/max"), IDLE_COLOR),
            _ => (rate.clone(), IDLE_COLOR),
        };
        let font = egui::FontId::proportional(12.0);
        let painter = ui.painter();
        // Room for the widest of the states, so that this does not move
        // when the state goes from RUN to WAIT and back.
        let state_width = [state, "OFFLINE", "STOP", "WAIT", "RUN"]
            .into_iter()
            .map(|state| {
                painter
                    .layout_no_wrap(state.to_owned(), font.clone(), color)
                    .size()
                    .x
            })
            .fold(0.0, f32::max);
        // The state is at the right end of the header, 18 from the edge.
        let at = egui::pos2(outer.right() - 18.0 - state_width - 16.0, outer.top() + 5.0);
        let rect = painter.text(at, egui::Align2::RIGHT_TOP, text, font, color);
        let mut hover = match &aliasing {
            Some(aliasing) => {
                let nyquist = format_si(aliasing.nyquist_hz, "Hz");
                let bandwidth = match aliasing.bandwidth_hz {
                    Some(hz) => format!(", and the input bandwidth is {}", format_si(hz, "Hz")),
                    None => String::new(),
                };
                format!(
                    "Sampled at {rate}: signal content above {nyquist} (the Nyquist \
                     frequency) aliases to a lower frequency{bandwidth}. A faster time base \
                     samples faster.",
                )
            }
            None => format!(
                "Sampled at {rate}: the input bandwidth is below the Nyquist frequency, {}, \
                 so no aliasing.",
                format_si(rate_hz / 2.0, "Hz"),
            ),
        };
        if stretches {
            hover += "\n\nThe capture has more samples than are read: the trace shows the \
                 minimum and maximum of each interval.";
        }
        if band {
            hover += " The signal is too fast for this time base: only Vpp, Min and Max are \
                 measured. Choose a faster time base for the other measurements and the \
                 spectrum.";
        }
        ui.interact(rect, ui.scope_id().with("aliasing"), egui::Sense::hover())
            .on_hover_text(hover);
    }

    /// How the samples of a channel, 1 or 2, become volts.
    fn volts_of(&self, channel: usize) -> Volts {
        let settings = &self.settings.channels[channel - 1];
        Volts {
            offset_div: settings.offset_div,
            per_div: settings.scale.raw_value() * probe_factor(&settings.probe),
        }
    }

    /// The colour of a trace as it is drawn: dim with no device, which
    /// the capture on the screen is then not of any more.
    fn live(&self, color: Color32) -> Color32 {
        if self.connected() {
            color
        } else {
            screen::stale(color)
        }
    }

    fn trace_of(&self, channel: usize) -> Option<&Trace> {
        self.traces.iter().find(|trace| trace.channel == channel)
    }

    /// The math trace, if it is on and both channels are captured.
    fn math_trace(&self) -> Option<Math> {
        analysis::math(
            self.math,
            [
                (self.trace_of(1)?, self.volts_of(1)),
                (self.trace_of(2)?, self.volts_of(2)),
            ],
        )
    }

    /// Channel 2 over channel 1.
    fn xy_view(&mut self, ui: &mut egui::Ui, size: egui::Vec2, state: &str, state_color: Color32) {
        // What a sample can be reaches a little beyond the eight divisions
        // of the screen: ten take all of it.
        const DIVS: usize = 10;
        let mut lines = Vec::new();
        if let (Some(x), Some(y)) = (self.trace_of(1), self.trace_of(2)) {
            let y = &*y.at_times_of(x);
            let (x, y) = if self.smooth && !x.curve.is_empty() && x.curve.len() == y.curve.len() {
                (&x.curve, &y.curve)
            } else {
                (&x.divs, &y.divs)
            };
            lines.push(GraphLine {
                color: self.live(CHANNEL_COLORS[1]),
                points: x
                    .iter()
                    .zip(y)
                    .map(|(x, y)| [x + DIVS as f32 / 2.0, y + V_DIVS / 2.0])
                    .collect(),
            });
        }
        let scale = |idx: usize| {
            let channel = &self.settings.channels[idx];
            format_scale(&channel.scale, &channel.probe)
        };
        let caption = format!("X CH1 {}/div    Y CH2 {}/div", scale(0), scale(1));
        let action = screen::show_graph(
            ui,
            size,
            &Graph {
                h_divs: DIVS,
                v_divs: V_DIVS as usize,
                square: true,
                axes: true,
                lines: &lines,
                mark: None,
                mark_label: None,
                x_labels: &[],
                y_labels: &[],
                message: lines
                    .is_empty()
                    .then_some("XY needs a capture of both channels."),
                caption: &caption,
                state,
                state_color,
                levels_movable: false,
                markers: None,
                marked: [None; 2],
                cursors_level: None,
            },
        );
        if action.over {
            self.turned = Some(Turned::TimeBase);
        }
        // Under the pointer: what each channel would be at there.
        if let Some(pointer) = action.pointer {
            let centre = [DIVS as f32 / 2.0, V_DIVS / 2.0];
            for (idx, channel) in self.settings.channels.iter().enumerate() {
                let per_div = channel.scale.raw_value() * probe_factor(&channel.probe);
                let volts = (pointer[idx] - centre[idx] - channel.offset_div) * per_div;
                self.pointed.push((
                    CHANNEL_COLORS[idx],
                    format!("CH{} {}", idx + 1, format_volts(volts)),
                ));
            }
        }
    }

    /// The row below the measurements: how the capture is shown, what
    /// there is to choose for the view.
    fn shown_row(&mut self, ui: &mut egui::Ui) -> f32 {
        let row = ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.measures_on, "")
                .on_hover_text("Show or hide the measurements. Key: M");
            self.measure_menu(ui);
            ui.separator();

            if self.view == View::Spectrum {
                self.spectrum_choices(ui);
                return;
            }

            ui.checkbox(&mut self.smooth, "Smooth").on_hover_text(
                "Draw a sin(x)/x interpolated curve through the samples instead of \
                     straight lines.",
            );
            if self.view != View::Time {
                return;
            }
            ui.separator();
            ui.label("Retain");
            egui::ComboBox::from_id_salt("retain")
                .selected_text(self.retain.label())
                .width(48.0)
                .show_ui(ui, |ui| {
                    for retain in Retain::ALL {
                        ui.selectable_value(&mut self.retain, retain, retain.label());
                    }
                })
                .response
                .on_hover_text(
                    "Persistence: keep previous traces on screen for this long (or \
                     forever), brighter where they overlap more often. Good for eye \
                     diagrams and catching rare glitches.",
                );
            if self.retain != Retain::Off
                && ui
                    .checkbox(&mut self.retain_graded, "Graded")
                    .on_hover_text(
                        "Colour the retained traces by how often they pass each point, from \
                         violet (once) to red (most often), instead of in the channel \
                         colours.",
                    )
                    .changed()
            {
                self.retained_changed = true;
            }
            ui.separator();
            ui.checkbox(&mut self.histogram_on, "Histogram")
                .on_hover_text(
                    "Show how often each trace is at each level, as bars to the right of \
                     the screen, accumulated over captures until Clear. With the time \
                     cursors on, only the samples between them count. Key: H",
                );
            if self.histogram_on {
                ui.checkbox(&mut self.histogram_log, "Log")
                    .on_hover_text("Logarithmic bar lengths.");
            }
            if self.retain != Retain::Off || self.gathers() {
                ui.separator();
                if ui
                    .button("Clear")
                    .on_hover_text("Clear the retained traces and reset the histogram.")
                    .clicked()
                {
                    self.clear_retained();
                    self.histogram.clear();
                }
            }
        });
        beyond_line(ui, row.response.rect)
    }

    fn cursor_readout(&mut self, ui: &mut egui::Ui) -> f32 {
        let name = |text: &str| RichText::new(text).color(screen::CURSOR_COLOR);

        // On the spectrum the cursors of times are markers of frequencies,
        // and those of volts are of its levels.
        let spectrum = self.view == View::Spectrum;
        let times = ui.horizontal_wrapped(|ui| {
            if spectrum {
                ui.checkbox(&mut self.cursors_time_on, name("Markers"))
                    .on_hover_text("Two frequency markers to drag along the spectrum.");
                if self.cursors_time_on {
                    self.marker_readout(ui);
                }
                return;
            }
            ui.checkbox(&mut self.cursors_time_on, name("Time cursors"))
                .on_hover_text(
                    "Two vertical cursors to drag on the screen. Times are relative to the \
                     trigger point.",
                );
            if self.cursors_time_on {
                let secs_per_div = self.settings.time_scale.secs_per_div();
                let time = |div: f32| (div - self.settings.time_offset_div) as f64 * secs_per_div;
                let [x1, x2] = self.cursors_time.map(time);
                ui.label(format!("X1 {}", format_si(x1, "s")));
                ui.separator();
                ui.label(format!("X2 {}", format_si(x2, "s")));
                ui.separator();
                let delta = x2 - x1;
                ui.label(format!("Δt {}", format_si(delta, "s")));
                ui.separator();
                if delta == 0.0 {
                    ui.weak("1/Δt —");
                } else {
                    ui.label(format!("1/Δt {}", format_si(1.0 / delta.abs(), "Hz")));
                }
            }
        });

        let levels = ui.horizontal_wrapped(|ui| {
            if spectrum {
                ui.checkbox(&mut self.cursors_level_on, name("Level cursors"))
                    .on_hover_text(
                        "Two horizontal cursors to drag on the spectrum, read in its unit.",
                    );
                let marks = &self.spectrum_marks;
                if self.cursors_level_on
                    && let Some([y1, y2]) = marks.levels
                {
                    ui.label(format!("Y1 {y1:.1} {}", marks.unit));
                    ui.separator();
                    ui.label(format!("Y2 {y2:.1} {}", marks.unit));
                    ui.separator();
                    ui.label(format!("ΔY {:.1} dB", y2 - y1));
                }
                return;
            }
            ui.checkbox(&mut self.cursors_level_on, name("Level cursors"))
                .on_hover_text(
                    "Two horizontal cursors to drag on the screen, read in each channel's \
                     scale.",
                );
            if self.cursors_level_on {
                let [y1, y2] = self.cursors_level;
                for (idx, channel) in self.settings.channels.iter().enumerate() {
                    if !channel.enabled {
                        continue;
                    }
                    let volts_per_div = channel.scale.raw_value() * probe_factor(&channel.probe);
                    let volts = |div: f32| (div - channel.offset_div) * volts_per_div;
                    ui.colored_label(
                        CHANNEL_COLORS[idx],
                        RichText::new(format!("CH{}", idx + 1)).strong(),
                    );
                    ui.label(format!("Y1 {}", format_volts(volts(y1))));
                    ui.separator();
                    ui.label(format!("Y2 {}", format_volts(volts(y2))));
                    ui.separator();
                    ui.label(format!("ΔV {}", format_volts((y2 - y1) * volts_per_div)));
                    ui.add_space(12.0);
                }
            }
        });
        beyond_line(ui, times.response.rect) + beyond_line(ui, levels.response.rect)
    }
}

impl Drop for ScopeApp {
    /// What changed in the last moment is to be remembered, too.
    fn drop(&mut self) {
        if self.current != self.saved {
            self.current.save();
        }
    }
}

/// The keys, as the help window tells them. Those of the scope alone do
/// nothing with the multimeter or the generator.
/// How much higher than one line a row that wraps came out: none while
/// it fits on one.
fn beyond_line(ui: &egui::Ui, rect: egui::Rect) -> f32 {
    let line = ui.spacing().interact_size.y;
    let beyond = rect.height() - line;
    if beyond < line / 2.0 { 0.0 } else { beyond }
}

const KEYS: [(&str, &str); 14] = [
    (
        "Space",
        "Run or stop; multimeter: hold the reading; generator: output on or off",
    ),
    ("S", "Single capture"),
    ("A", "Auto set"),
    ("← →", "Slower or faster time base"),
    ("↑ ↓", "Smaller or larger V/div of the trigger source"),
    ("1 2", "Turn channel 1 or 2 on or off"),
    ("T", "Set the trigger level to the middle of the signal"),
    ("H", "Histogram on or off"),
    ("M", "Show or hide the measurements"),
    ("H", "Multimeter: hold the reading"),
    ("R", "Multimeter: relative mode on or off"),
    ("Ctrl+S", "Save as CSV"),
    ("Ctrl+P", "Save as PNG"),
    ("? F1", "Show or hide this window"),
];

/// What the mouse does on the screen.
const MOUSE: [(&str, &str); 7] = [
    ("Wheel", "Time base"),
    ("Shift+Wheel", "V/div of the trigger source"),
    ("Wheel on a channel marker", "V/div of that channel"),
    (
        "Drag a marker",
        "Move a channel position, the trigger level or the trigger point",
    ),
    ("Double-click a marker", "Centre it"),
    ("Drag a cursor", "Move it"),
    (
        "Drag the spectrum's level scale",
        "Move its top; double-click to fit it",
    ),
];

/// What the histogram is of: `window` as `ScopeApp::histogram_window`
/// has it.
#[derive(Clone, PartialEq)]
struct HistogramOf {
    settings: Settings,
    math: MathOp,
    window: Option<[f32; 2]>,
}

impl eframe::App for ScopeApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // wgpu keeps the views and bind groups of a texture that is gone
        // in a list it only empties in `poll`, and nothing else calls
        // that: the texture of the retained traces goes at every change
        // of the settings, and what was of it stayed for good.
        if let Some(render) = frame.wgpu_render_state() {
            let _ = render.device.poll(eframe::wgpu::PollType::Poll);
        }
        self.handle_events();
        self.handle_remote(ui.ctx());
        self.handle_export(ui.ctx());
        self.handle_table_files();
        // Where the screen of the scope was is of the draw before: it is
        // there again only if this one draws it.
        self.screen_rect = None;
        self.sync_on_attention(ui.ctx());
        self.shortcuts(ui.ctx());
        self.remember(ui.ctx());
        self.help_window(ui.ctx());
        self.settings_window(ui.ctx());
        self.preset_window(ui.ctx());

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(4.0);
            self.toolbar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.add_space(2.0);
            self.status_bar(ui);
            ui.add_space(2.0);
        });
        // The multimeter has its few controls in its view.
        if self.settings.function != DeviceFunction::DMM {
            egui::Panel::right("controls")
                .resizable(false)
                .exact_size(300.0)
                .show(ui, |ui| {
                    // Nothing gets through to the device while it is busy,
                    // nor before it has told its settings.
                    let known = self.applied.is_some() || !self.connected();
                    ui.add_enabled_ui(!self.auto_setting && known, |ui| {
                        match self.settings.function {
                            DeviceFunction::AWG => self.awg_controls(ui),
                            _ => self.controls(ui),
                        }
                    });
                });
        }
        egui::CentralPanel::default().show(ui, |ui| match self.settings.function {
            DeviceFunction::DMM => self.dmm_view(ui),
            DeviceFunction::AWG => self.awg_view(ui),
            DeviceFunction::Scope => self.scope(ui),
        });
        if self.settings.function != DeviceFunction::Scope {
            self.spectrum_averaged = None;
        }

        self.sync();
    }
}

// ------------------------------------------------------------------ helpers

fn function_name(function: &DeviceFunction) -> &'static str {
    match function {
        DeviceFunction::Scope => "Scope",
        DeviceFunction::DMM => "Multimeter",
        DeviceFunction::AWG => "Generator",
    }
}

/// A frequency in Hz to drag or type, with buttons to go a decade down or
/// up, from 1 Hz to `max`.
fn frequency_control(ui: &mut egui::Ui, frequency: &mut u32, max: u32) {
    ui.horizontal(|ui| {
        if ui
            .add_enabled(*frequency >= 10, egui::Button::new("÷10"))
            .clicked()
        {
            *frequency /= 10;
        }
        // A hundredth at a time, whatever the decade.
        let speed = (*frequency as f64 * 0.01).max(0.2);
        ui.add(
            egui::DragValue::new(frequency)
                .range(1..=max)
                .speed(speed)
                .suffix(" Hz"),
        );
        if ui
            .add_enabled(*frequency < max, egui::Button::new("×10"))
            .clicked()
        {
            *frequency = frequency.saturating_mul(10).min(max);
        }
    });
}

fn section(
    ui: &mut egui::Ui,
    title: &str,
    color: Option<Color32>,
    contents: impl FnOnce(&mut egui::Ui),
) {
    let mut text = RichText::new(title).strong();
    if let Some(color) = color {
        text = text.color(color);
    }
    egui::CollapsingHeader::new(text)
        .id_salt(title)
        .default_open(true)
        .show(ui, contents);
}

fn grid(ui: &mut egui::Ui, id: impl egui::AsIdSalt, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, contents);
}

/// A combo box with buttons to go to the previous and next value, for
/// settings that are a ladder of values.
fn stepper<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    value: &mut T,
    options: impl Iterator<Item = T>,
    label: impl Fn(&T) -> String,
) {
    let options: Vec<T> = options.collect();
    let position = options.iter().position(|option| option == value);

    ui.horizontal(|ui| {
        let previous = position.and_then(|p| p.checked_sub(1));
        if ui
            .add_enabled(previous.is_some(), egui::Button::new("-"))
            .clicked()
        {
            *value = options[previous.unwrap()].clone();
        }

        egui::ComboBox::from_id_salt(id)
            .width(110.0)
            .selected_text(label(value))
            .show_ui(ui, |ui| {
                for option in &options {
                    ui.selectable_value(value, option.clone(), label(option));
                }
            });

        let next = position.map(|p| p + 1).filter(|&p| p < options.len());
        if ui
            .add_enabled(next.is_some(), egui::Button::new("+"))
            .clicked()
        {
            *value = options[next.unwrap()].clone();
        }
    });
}
