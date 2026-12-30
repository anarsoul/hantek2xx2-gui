//! What another program does at the window, through the MCP server: the
//! tools it has, and what each does with the `ScopeApp`.
//!
//! A tool does what a button or a control does, through the same code, and
//! is answered where the events of the worker are taken: nothing here
//! waits. What takes its time, a capture or a connection, is kept in
//! `Remote::waiting` and answered by a later frame.
//!
//! The settings are told and taken as a preset has them, by the same code:
//! a name and a value for each.

use crate::settings::AWG_MAX_LEVEL;
use std::time::{Duration, Instant};

use crate::cfg::{
    AwgType, Coupling, DeviceFunction, DmmMode, MaxSampleRate, Probe, Scale, TimeScale,
    TriggerMode, TriggerSlope,
};
use eframe::egui;
use hantek2xx2_lib::instrument::Capabilities;
use hantek2xx2_lib::tcp::VIRTUAL_DEVICE;
use serde_json::{Map, Value, json};

use super::{Link, ScopeApp, VERSION};
use crate::analysis::{self, MathOp, Spectrum};
use crate::device::{AcquireMode, Command, Target, TestSignal, is_address};
use crate::export;
use crate::mcp::{Answer, Call, Content, Server};
use crate::measure::{self, Value as Measured};
use crate::screen::{MATH_CHANNEL, Trace};
use crate::settings::{Action, AwgSettings, INTERLEAVE_KEY, NUM_CHANNELS};
use hantek2xx2_lib::instrument::arbitrary::{self, CODE_MAX, SLOTS};

use super::awg::Tables;
use crate::state;

/// What a client is told of the server when it connects.
const INSTRUCTIONS: &str = "Controls hantek2xx2-gui, an oscilloscope program for the Hantek 2xx2 \
     handheld oscilloscopes (2C42, 2C72, 2D42, 2D72): two channels, 8 bits, 1200 samples per \
     screen, up to 250 MSa/s. Everything a tool does is shown in the window as if the user \
     had done it. Typical order: `connect` (with `address` set to `virtual_device` of `get_state` \
     for the virtual oscilloscope when there is no hardware); `set` the channels, time base and trigger, or call `acquire` with mode \
     `auto` to let the device choose them; then `acquire` with mode `single`, or with mode \
     `run` followed by `wait_for_capture`; then `get_measurements`, `get_samples`, \
     `get_spectrum` or `screenshot`. `get_state` returns all settings and the acquisition \
     status. Each capture takes the device a quarter of a second plus 3072 sample periods: \
     about half a minute at 1 s/div. The oscilloscope of the ZOYI ZT703S and ZT706S with the \
     OpenOSC firmware works too, with 10 divisions and other scales and time bases; its \
     multimeter and generator are not supported.";

/// How long a tool waits for what it asked for, in seconds, unless told
/// with `timeout_s`, and the most it can be told: less than the server
/// gives the window to answer.
const TIMEOUT_S: f64 = 10.0;
const TIMEOUT_MOST_S: f64 = 50.0;

/// How many rows of samples `get_samples` gives unless told, and at most:
/// they are for something that reads them, a few thousand tokens each
/// hundred.
const POINTS: u64 = 300;
const POINTS_MOST: u64 = 1200;

/// How many peaks of a spectrum `get_spectrum` tells unless told, and at
/// most.
const PEAKS: u64 = 10;
const PEAKS_MOST: u64 = 100;

/// How long after a port could not be had it is tried again.
const RETRY: Duration = Duration::from_secs(2);

/// What the command line told of the server, for this run.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// On or off whatever is remembered.
    pub forced: Option<bool>,
    pub port: u16,
}

/// The MCP server of the window.
pub(super) struct Remote {
    options: Options,
    server: Option<Server>,
    /// Why there is none though it is on.
    error: Option<String>,
    /// When to try again for one: the port may be free by then.
    retry: Option<Instant>,
    /// Calls that are answered once what they asked for has happened.
    waiting: Vec<Waiting>,
}

struct Waiting {
    call: Call,
    wait: Wait,
    /// When it is answered whatever happened.
    until: Instant,
}

/// What a call waits for.
enum Wait {
    /// A device connected, or not.
    Linked,
    Unlinked,
    /// The single capture.
    Single,
    /// A reading of the multimeter after a change of it.
    Multimeter,
    /// The device having found its settings.
    Auto,
    /// A capture after so many, made with the settings as they are.
    Capture(u64),
    /// The device having told what its generator is set to.
    Generator,
    /// The device having told its tables of the arbitrary waveform after
    /// a change of them; the answer has the codes of one if it is to.
    Arbitrary {
        codes: Codes,
    },
}

/// What a tool does with a call.
enum Reply {
    Now(Vec<Content>),
    When(Wait),
}

impl Remote {
    pub(super) fn new(options: Options) -> Self {
        Self {
            options,
            server: None,
            error: None,
            retry: None,
            waiting: Vec::new(),
        }
    }

    /// Whether the command line has it on or off, and not the box.
    pub(super) fn forced(&self) -> Option<bool> {
        self.options.forced
    }

    /// Where it is to be reached, if it is.
    pub(super) fn url(&self) -> Option<String> {
        self.server.as_ref().map(Server::url)
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

fn text(value: &Value) -> Vec<Content> {
    vec![Content::Text(value.to_string())]
}

impl ScopeApp {
    /// Has the server be there or not, as it is set, and takes its calls.
    pub(super) fn handle_remote(&mut self, ctx: &egui::Context) {
        let wanted = self.remote.options.forced.unwrap_or(self.mcp);
        if !wanted {
            // Calls that wait are dropped: their clients are told that
            // the server was turned off.
            self.remote.server = None;
            self.remote.error = None;
            self.remote.retry = None;
            self.remote.waiting.clear();
            return;
        }
        // A port that is taken is tried again now and then: the program
        // that has it may end, and with `--mcp` the box is not there to
        // turn it off and on again.
        let now = Instant::now();
        if self.remote.server.is_none() && self.remote.retry.is_none_or(|retry| now >= retry) {
            let wake = ctx.clone();
            let port = self.remote.options.port;
            match Server::start(port, tools(), INSTRUCTIONS, move || wake.request_repaint()) {
                Ok(server) => {
                    log::info!("MCP server at {}", server.url());
                    self.remote.server = Some(server);
                    self.remote.error = None;
                    self.remote.retry = None;
                }
                Err(error) => {
                    let error = format!("Cannot listen on port {port}: {error}");
                    // Once, not with each try.
                    if self.remote.error.as_ref() != Some(&error) {
                        log::warn!("MCP server: {error}");
                    }
                    self.remote.error = Some(error);
                    self.remote.retry = Some(now + RETRY);
                }
            }
        }
        // Drawn again for the next try, if for nothing else.
        if let Some(retry) = self.remote.retry {
            ctx.request_repaint_after(retry.saturating_duration_since(now));
        }
        let calls: Vec<Call> = match &self.remote.server {
            Some(server) => server.calls().collect(),
            None => Vec::new(),
        };
        for call in calls {
            // Not what the client was told already was not done.
            if !call.given_up() {
                self.call(ctx, call);
            }
        }
        self.answer_waiting(ctx);
    }

    fn call(&mut self, ctx: &egui::Context, call: Call) {
        // Answered by whatever makes the picture, once it has.
        if call.tool == "screenshot" {
            return self.remote_screenshot(ctx, call);
        }
        // Before the tool does anything: a call that is refused for its
        // time is to have done nothing.
        let secs = match call.arguments.get("timeout_s") {
            Some(secs) => match number(secs, "timeout_s", 0.0..=TIMEOUT_MOST_S) {
                Ok(secs) => secs,
                Err(fault) => return call.answer(Err(fault)),
            },
            None => TIMEOUT_S,
        };
        match self.tool(&call.tool, &call.arguments) {
            Ok(Reply::Now(content)) => call.answer(Ok(content)),
            Ok(Reply::When(wait)) => self.remote.waiting.push(Waiting {
                call,
                wait,
                until: Instant::now() + Duration::from_secs_f64(secs),
            }),
            Err(fault) => call.answer(Err(fault)),
        }
    }

    fn tool(&mut self, tool: &str, arguments: &Value) -> Result<Reply, String> {
        match tool {
            "get_state" => Ok(Reply::Now(text(&self.state_json()))),
            "connect" => {
                let map = object(
                    arguments,
                    "connect",
                    &["port", "serial_number", "address", "timeout_s"],
                )?;
                let target = connect_target(map)?;
                if self.link != Link::Disconnected {
                    return Err(
                        "A device is already connected. Call `disconnect` first.".to_owned()
                    );
                }
                self.connect(target);
                Ok(Reply::When(Wait::Linked))
            }
            "disconnect" => {
                if self.link == Link::Disconnected {
                    return Ok(Reply::Now(text(&self.state_json())));
                }
                self.disconnect();
                Ok(Reply::When(Wait::Unlinked))
            }
            "acquire" => self.remote_acquire(arguments),
            "set" => self.remote_set(arguments),
            "preset" => {
                let map = object(arguments, "preset", &["action", "name"])?;
                let name = || {
                    map.get("name")
                        .and_then(Value::as_str)
                        .ok_or("name is required: the name of the preset.".to_owned())
                };
                match map.get("action").and_then(Value::as_str) {
                    Some("list") => {}
                    Some("load") => {
                        self.load_preset(name()?)?;
                        self.sync();
                        return Ok(Reply::Now(text(&self.state_json())));
                    }
                    Some("save") => self.save_preset(name()?)?,
                    Some("delete") => self.delete_preset(name()?)?,
                    _ => {
                        return Err("action must be one of: list, load, save, delete.".to_owned());
                    }
                }
                Ok(Reply::Now(text(&json!({"presets": self.preset_names()}))))
            }
            "wait_for_capture" => {
                object(arguments, "wait_for_capture", &["timeout_s"])?;
                self.scope_connected()?;
                if !self.running() {
                    return Err("Capturing is stopped. Call `acquire` first.".to_owned());
                }
                Ok(self.wait(Wait::Capture(self.captures)))
            }
            "get_measurements" => self.remote_measurements().map(Reply::Now),
            "get_samples" => self.remote_samples(arguments).map(Reply::Now),
            "get_spectrum" => self.remote_spectrum(arguments).map(Reply::Now),
            "arbitrary" => self.remote_arbitrary(arguments),
            other => Err(format!("Unknown tool `{other}`.")),
        }
    }

    /// A call that is answered once what it started has happened, or with
    /// the error that kept it from happening: not with one that was there
    /// before, of something else, and is still shown.
    fn wait(&mut self, wait: Wait) -> Reply {
        self.error = None;
        Reply::When(wait)
    }

    /// Whether there is a device, and it is the scope.
    fn scope_connected(&self) -> Result<(), String> {
        if !self.connected() {
            return Err("No device is connected. Call `connect` first.".to_owned());
        }
        if self.settings.function != DeviceFunction::Scope {
            return Err(
                "The device is not in scope mode. Call `set` with function `scope`.".to_owned(),
            );
        }
        Ok(())
    }

    fn remote_acquire(&mut self, arguments: &Value) -> Result<Reply, String> {
        let map = object(arguments, "acquire", &["mode", "timeout_s"])?;
        let mode = map
            .get("mode")
            .and_then(Value::as_str)
            .ok_or("mode must be one of: run, stop, single, auto.")?;
        if mode == "stop" {
            if self.connected() && self.settings.function == DeviceFunction::DMM && !self.can_hold()
            {
                return Err(
                    "No reading has arrived yet to hold. Call `get_state` to see the next \
                     one."
                        .to_owned(),
                );
            }
            self.stop();
            self.sync();
            return Ok(Reply::Now(text(&self.state_json())));
        }
        if !self.connected() {
            return Err("No device is connected. Call `connect` first.".to_owned());
        }
        if self.auto_setting {
            return Err("Auto is running on the device. Wait for it to finish.".to_owned());
        }
        match mode {
            "run" => {
                if !self.can_acquire() {
                    return Err(match self.settings.function {
                        DeviceFunction::Scope => {
                            "Cannot capture: no channel is enabled. Enable a channel with \
                             `set`."
                        }
                        // Never refused: see `can_acquire`.
                        DeviceFunction::DMM => "The multimeter cannot be read now.",
                        DeviceFunction::AWG => {
                            "The device has not reported its generator settings yet. Call \
                             `get_state` to see them."
                        }
                    }
                    .to_owned());
                }
                self.run();
                self.sync();
                Ok(Reply::Now(text(&self.state_json())))
            }
            "single" => {
                self.scope_connected()?;
                if !self.can_single() {
                    return Err("No channel is enabled. Enable one with `set`.".to_owned());
                }
                self.single();
                self.sync();
                Ok(self.wait(Wait::Single))
            }
            "auto" => {
                self.scope_connected()?;
                if !self.can_auto() {
                    return Err(
                        "Auto needs capturing stopped and at least one channel enabled. \
                         Call `acquire` with mode `stop` first."
                            .to_owned(),
                    );
                }
                self.auto_set();
                Ok(self.wait(Wait::Auto))
            }
            other => Err(format!(
                "mode: `{other}` is not valid. Use one of: run, stop, single, auto."
            )),
        }
    }

    /// Sets what `set` was given: all of it or none.
    fn remote_set(&mut self, arguments: &Value) -> Result<Reply, String> {
        let map = object(
            arguments,
            "set",
            &[
                "function",
                "settings",
                "multimeter_mode",
                "multimeter",
                "generator",
                "test_signal",
                "remote_mode",
                "timeout_s",
            ],
        )?;
        let remote_mode = match map.get("remote_mode") {
            Some(_) if self.connected() && !self.settings.can.remote_mode => {
                return Err("remote_mode: this device has no remote mode.".to_owned());
            }
            Some(value) => Some(boolean(value, "remote_mode")?),
            None => None,
        };
        if !self.connected() {
            // Of the program, not of the device: set without one too.
            let alone = map
                .keys()
                .all(|key| key == "remote_mode" || key == "timeout_s");
            return match remote_mode {
                Some(on) if alone => {
                    self.set_remote_mode(on);
                    Ok(Reply::Now(text(&self.state_json())))
                }
                _ => Err("Settings are read from the device. Call `connect` first.".to_owned()),
            };
        }
        if self.auto_setting {
            return Err("Auto is running on the device. Wait for it to finish.".to_owned());
        }
        if self.applied.is_none() {
            return Err(
                "The device has not reported its settings yet. Retry in a moment.".to_owned(),
            );
        }
        let function = match map.get("function") {
            Some(value) => Some(choice(value, "function", &FUNCTIONS)?),
            None => None,
        };
        if let Some(function) = &function
            && self.unavailable.contains(function)
        {
            return Err(self.unavailable_hint(function).to_owned());
        }

        // The settings as the lines of a preset.
        let mut lines = String::new();
        if let Some(settings) = map.get("settings") {
            let scope = function.as_ref().unwrap_or(&self.settings.function).clone();
            if scope != DeviceFunction::Scope {
                return Err(
                    "settings are scope settings. The function must be `scope`, or be set \
                     to `scope` in the same call."
                        .to_owned(),
                );
            }
            let known = self.settings_json();
            let settings = settings.as_object().ok_or(
                "settings must be an object of names and values, as `get_state` returns them.",
            )?;
            for (key, value) in settings {
                if !known.contains_key(key) {
                    let keys: Vec<&str> = known.keys().map(String::as_str).collect();
                    return Err(format!(
                        "settings: unknown key `{key}`. Valid keys: {}.",
                        keys.join(", ")
                    ));
                }
                let value = match value {
                    Value::String(text) => text.clone(),
                    Value::Bool(_) | Value::Number(_) => value.to_string(),
                    _ => {
                        return Err(format!(
                            "settings: `{key}` must be a string, a number or a boolean."
                        ));
                    }
                };
                if value.contains('\n') {
                    return Err(format!("settings: `{key}` must be a single line."));
                }
                lines += &format!("{key}={value}\n");
            }
            // What is not understood would stay as it was, without a word.
            let mut tried = self.settings.clone();
            for line in lines.lines() {
                let (key, value) = line.split_once('=').unwrap_or_default();
                let understood = tried.take(key, value).unwrap_or_else(|| match key {
                    "view" => VIEWS.contains(&value),
                    "math" => MathOp::from_name(value).is_some(),
                    "smooth" => matches!(value, "true" | "false"),
                    _ => state::understood(key, value),
                });
                // Nor what this device does not have.
                let mut fitted = tried.clone();
                fitted.fit();
                if !understood || fitted != tried {
                    return Err(format!(
                        "settings: `{value}` is not a valid value for `{key}`. {}",
                        values_hint(key, self.settings.can)
                    ));
                }
            }
            // As in the window: the device refuses a source that is off,
            // and would trigger on the other channel.
            let source = tried.trigger_source;
            if settings.contains_key("trigger_source") && !tried.channels[source - 1].enabled {
                return Err(format!(
                    "settings: CH{source} is off. Turn it on to trigger on it: set \
                     `ch{source}_enabled` to true in the same call."
                ));
            }
        }

        let dmm_mode = match map.get("multimeter_mode") {
            Some(value) => Some(choice(value, "multimeter_mode", &DMM_MODES)?),
            None => None,
        };
        if dmm_mode.is_some()
            && *function.as_ref().unwrap_or(&self.settings.function) != DeviceFunction::DMM
        {
            return Err(
                "multimeter_mode needs the function `multimeter`. Set it before, or in \
                 the same call."
                    .to_owned(),
            );
        }
        if let Some(mode) = dmm_mode
            && !self.settings.can.dmm_functions.contains(&mode.function())
        {
            let names: Vec<&str> = DMM_MODES
                .iter()
                .filter(|(mode, _)| self.settings.can.dmm_functions.contains(&mode.function()))
                .map(|(_, name)| *name)
                .collect();
            return Err(format!(
                "multimeter_mode `{}` cannot be set on this device. Select it on the device, \
                 or choose one of: {}.",
                name_of(&mode, &DMM_MODES),
                names.join(", ")
            ));
        }

        let mut dmm_actions: Vec<Action> = Vec::new();
        if let Some(value) = map.get("multimeter") {
            let reading = self.dmm_reading.as_ref();
            let Some(reading) = reading.filter(|_| function.is_none() && dmm_mode.is_none()) else {
                return Err(
                    "multimeter needs a reading in the present mode. Set the function and \
                     `multimeter_mode` in a separate call first."
                        .to_owned(),
                );
            };
            let given = object(
                value,
                "multimeter",
                &["hold", "relative", "reset_statistics"],
            )?;
            let flag = |name: &str| {
                given
                    .get(name)
                    .map(|value| {
                        value
                            .as_bool()
                            .ok_or_else(|| format!("multimeter: `{name}` must be true or false."))
                    })
                    .transpose()
            };
            if let Some(relative) = flag("relative")? {
                if relative && !reading.relative && reading.value().is_none() {
                    return Err(
                        "multimeter: `relative` needs a reading within the range.".to_owned()
                    );
                }
                dmm_actions.push(Box::new(move |d| d.set_dmm_relative(relative)));
            }
            if let Some(hold) = flag("hold")? {
                dmm_actions.push(Box::new(move |d| d.set_dmm_hold(hold)));
            }
            if flag("reset_statistics")? == Some(true) {
                dmm_actions.push(Box::new(|d| d.reset_dmm_statistics()));
            }
        }

        // The generator is set from what the device told of it: nothing
        // is sent before that is known.
        let mut awg = self.awg.clone();
        let mut output = None;
        if let Some(value) = map.get("generator") {
            let stays = function
                .as_ref()
                .is_none_or(|function| *function == DeviceFunction::AWG);
            if !stays || self.settings.function != DeviceFunction::AWG {
                return Err(
                    "generator: the device is not in generator mode. First call `set` \
                     with only the function `generator`: that call returns once the device \
                     has reported its generator settings."
                        .to_owned(),
                );
            }
            if self.awg_applied.is_none() {
                return Err(
                    "generator: the device has not reported its generator settings yet. \
                     Retry in a moment."
                        .to_owned(),
                );
            }
            output = set_generator(&mut awg, value)?;
            if awg.waveform == AwgType::Arb
                && self.awg.waveform != AwgType::Arb
                && !self.tables.has_loaded()
            {
                return Err(
                    "waveform `arbitrary` needs a loaded table. Load one with the \
                     `arbitrary` tool first, with action `load` or `recall`."
                        .to_owned(),
                );
            }
        }

        // The square a device without a generator puts out instead, which
        // it takes in any of its functions.
        let mut test_signal = self.test_signal;
        if let Some(value) = map.get("test_signal") {
            if self.has_generator != Some(false) {
                return Err(
                    "test_signal is only available on models without a generator (2C42, \
                     2C72). On models with a generator, use `generator`."
                        .to_owned(),
                );
            }
            if self.test_signal_applied.is_none() {
                return Err(
                    "test_signal: the device has not reported its test signal settings \
                     yet. Retry in a moment."
                        .to_owned(),
                );
            }
            set_test_signal(&mut test_signal, value)?;
        }

        // From here on nothing fails.
        if let Some(on) = remote_mode {
            self.set_remote_mode(on);
        }
        let to_generator =
            function == Some(DeviceFunction::AWG) && self.settings.function != DeviceFunction::AWG;
        if let Some(function) = function {
            self.settings.function = function;
        }
        // What the generator was set to when the device was it last may
        // not be what it is set to now: its keys change it. The call waits
        // for what the device tells this time.
        if to_generator {
            self.awg_applied = None;
            self.awg_output = None;
        }
        // Sent also where it is the mode shown: that is the one of the
        // device only once a reading of it has come.
        if let Some(mode) = dmm_mode {
            self.dmm_mode = mode;
            self.dmm_mode_pending = true;
            // What was read is of the mode before.
            self.dmm_reading = None;
            self.dmm_stats = None;
        }
        // Answered with the first reading after the change.
        let dmm_changed = !dmm_actions.is_empty();
        if dmm_changed {
            self.device.send(Command::Apply(dmm_actions));
            self.dmm_reading = None;
            self.dmm_stats = None;
        }
        self.awg = awg;
        self.test_signal = test_signal;
        // Off before anything else of it is changed.
        if output == Some(false) {
            self.set_awg_output(false);
        }
        if !lines.is_empty() {
            self.take_settings(&lines);
        }
        // Now, not at the end of the draw: a capture waited for is to be
        // one asked for after this.
        self.sync();
        // On only after what it is to put out was sent: what is on the
        // output is not to get the amplitude that was set before.
        if output == Some(true) {
            self.set_awg_output(true);
        }
        if to_generator {
            return Ok(self.wait(Wait::Generator));
        }
        if dmm_changed {
            return Ok(self.wait(Wait::Multimeter));
        }
        Ok(Reply::Now(text(&self.state_json())))
    }

    /// Answers the calls whose wait is over, one way or the other.
    fn answer_waiting(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        for waiting in std::mem::take(&mut self.remote.waiting) {
            if let Some(answer) = self.waited(&waiting.wait) {
                waiting.call.answer(answer);
            } else if now >= waiting.until {
                let what = match waiting.wait {
                    Wait::Linked => "The device is not connected yet.",
                    Wait::Unlinked => "The device is not disconnected yet.",
                    Wait::Single => {
                        "No capture yet: the device is slow at this time base, or the signal \
                         has not crossed the trigger level. The program is still waiting for \
                         it. Call `get_state` to see whether it has stopped, or `acquire` \
                         with mode `stop` to cancel."
                    }
                    Wait::Auto => "Auto has not finished yet and is still running.",
                    Wait::Multimeter => {
                        "The setting was sent, but no reading has arrived since. Call \
                         `get_state` to see the next one."
                    }
                    Wait::Generator => {
                        "The device has not reported its generator settings. It may have no \
                         generator. Call `get_state` to see its current function."
                    }
                    Wait::Arbitrary { .. } => {
                        "The change was sent, but the device has not reported its arbitrary \
                         waveforms since. Call `arbitrary` with action `read` to see them."
                    }
                    Wait::Capture(_) => {
                        "No capture yet: the device is slow at this time base, or, in \
                         trigger mode Normal, the signal has not crossed the trigger level."
                    }
                };
                waiting.call.answer(Err(what.to_owned()));
            } else {
                // Looked at again when its time is over, if nothing else
                // has the window drawn before.
                ctx.request_repaint_after(waiting.until - now);
                self.remote.waiting.push(waiting);
            }
        }
    }

    /// The answer to a call that waited, if what it waited for is there.
    fn waited(&self, wait: &Wait) -> Option<Answer> {
        let done = match wait {
            Wait::Linked => match &self.link {
                Link::Connecting => false,
                // With what a device without a generator puts out instead:
                // it tells that a moment after it is connected, and what
                // follows may be to set it.
                Link::Connected(_) => {
                    self.has_generator != Some(false) || self.test_signal_applied.is_some()
                }
                Link::Disconnected => {
                    let fault = self.error.clone();
                    return Some(Err(
                        fault.unwrap_or_else(|| "The device is not connected.".to_owned())
                    ));
                }
            },
            Wait::Unlinked => self.link == Link::Disconnected,
            _ if !self.connected() => {
                let fault = self.error.clone();
                return Some(Err(
                    fault.unwrap_or_else(|| "The device was disconnected.".to_owned())
                ));
            }
            Wait::Single => {
                // Followed on after its capture, and after a `stop`: only
                // an error or a change of function leaves it at `Stop`.
                if self.mode == AcquireMode::Stop {
                    let fault = self.error.clone();
                    return Some(Err(fault.unwrap_or_else(|| {
                        "Capturing stopped before a capture was taken.".to_owned()
                    })));
                }
                self.mode != AcquireMode::Single
            }
            // The worker tells an error before the end. That there is no
            // signal is none.
            Wait::Auto => {
                if !self.auto_setting
                    && let Some(fault) = &self.error
                {
                    return Some(Err(fault.clone()));
                }
                !self.auto_setting
            }
            Wait::Multimeter => {
                // It is read while the device is the multimeter.
                if self.settings.function != DeviceFunction::DMM {
                    let fault = self.error.clone();
                    return Some(Err(fault.unwrap_or_else(|| {
                        "The device left the multimeter function before a reading arrived."
                            .to_owned()
                    })));
                }
                // The one there was is told with the new relative mode until
                // the next comes, the first in the statistics: those began
                // anew. Not waited for where it is not counted.
                self.dmm_reading.as_ref().is_some_and(|reading| {
                    reading.hold
                        || reading.value().is_none()
                        || self.dmm_stats.is_none_or(|it| it.count > 0)
                })
            }
            // A device that has none refuses, and is the scope again.
            Wait::Generator => {
                if self.settings.function != DeviceFunction::AWG {
                    let fault = self.error.clone();
                    return Some(Err(fault.unwrap_or_else(|| {
                        "The device did not switch to the generator.".to_owned()
                    })));
                }
                self.awg_applied.is_some()
            }
            // Of what failed the device tells only after it was read.
            Wait::Arbitrary { codes } => {
                if !self.tables.fresh {
                    return None;
                }
                if let Some(fault) = &self.error {
                    return Some(Err(fault.clone()));
                }
                return Some(Ok(text(&arbitrary_json(&self.tables, *codes))));
            }
            Wait::Capture(after) => {
                // One that was asked for after all that was set.
                let came = self.captures > *after
                    && !self.traces_stale()
                    && self.device.is_current(self.traces_applied);
                // The capture first: with the trigger mode Single it and
                // the stop after it are taken in one draw.
                if !came && !self.running() {
                    let fault = self.error.clone();
                    return Some(Err(fault.unwrap_or_else(|| {
                        "Capturing stopped before a capture was taken.".to_owned()
                    })));
                }
                came
            }
        };
        done.then(|| Ok(text(&self.state_json())))
    }

    /// The settings of the scope and how the capture is shown, a value for
    /// each name: what a preset has, and what the device keeps.
    fn settings_json(&self) -> Map<String, Value> {
        self.settings_text()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.to_owned(), json!(value)))
            .collect()
    }

    fn state_json(&self) -> Value {
        let mut state = json!({
            "program": format!("hantek2xx2-gui {VERSION}"),
            "connected": self.connected(),
            // Stopped with the `Run/Stop` key of the device as well. With
            // the multimeter whether the reading is not held, with the
            // generator whether the output is on.
            "acquiring": match self.mode {
                AcquireMode::Single
                    if !self.halted && self.settings.function == DeviceFunction::Scope =>
                {
                    "single"
                }
                _ if self.running() => "run",
                _ => "stop",
            },
            "captures": self.captures,
        });
        if self.link == Link::Connecting {
            state["connecting"] = json!(true);
        }
        if let Some(error) = &self.error {
            state["error"] = json!(error);
        }
        let Link::Connected(name) = &self.link else {
            // What there is to connect to.
            let ports: Vec<Value> = self
                .found
                .ports
                .iter()
                .map(|port| {
                    json!({
                        "port": port.path,
                        "serial_number": port.serial_number,
                        "model": port.model,
                    })
                })
                .collect();
            state["ports"] = json!(ports);
            if self.found.virtual_device {
                state["virtual_device"] = json!(VIRTUAL_DEVICE);
            }
            state["remote_mode"] = json!(self.remote_mode);
            return state;
        };
        state["device"] = json!(name);
        if !self.through.is_empty() {
            state["connected_through"] = json!(self.through);
        }
        state["function"] = json!(name_of(&self.settings.function, &FUNCTIONS));
        state["finding_settings"] = json!(self.auto_setting);
        if self.settings.can.remote_mode {
            state["remote_mode"] = json!(self.remote_mode);
        }
        if self.running() {
            // No capture came in time: the device waits for a trigger, or
            // is slow at this time base.
            state["waiting"] = json!(self.waiting);
            if self.settings.function == DeviceFunction::Scope {
                state["captures_per_s"] = json!(round(self.rate as f64, 1));
            }
        }
        // Until the device has told them, those of the window are not its.
        if self.settings.function == DeviceFunction::Scope && self.applied.is_some() {
            state["settings"] = Value::Object(self.settings_json());
        }
        if self.settings.function == DeviceFunction::DMM {
            state["multimeter_mode"] = json!(name_of(&self.dmm_mode, &DMM_MODES));
        }
        // Not one of another mode than is set: the device takes a moment
        // to change.
        if self.settings.function == DeviceFunction::DMM
            && let Some(reading) = &self.dmm_reading
            && reading.mode == Some(self.dmm_mode)
        {
            state["multimeter"] = json!({
                "shown": reading.to_string(),
                "value": reading.value(),
                "unit": reading.unit.symbol(),
                "hold": reading.hold,
                "relative": reading.relative,
            });
            if let Some(statistics) = &self.dmm_stats {
                let mut told = json!({"count": statistics.count});
                if let Some(values) = &statistics.values {
                    told["min"] = json!(values.min);
                    told["max"] = json!(values.max);
                    told["mean"] = json!(values.mean);
                }
                state["multimeter"]["statistics"] = told;
            }
        }
        if self.settings.function == DeviceFunction::AWG && self.awg_applied.is_some() {
            state["generator"] = generator_json(&self.awg, self.awg_output);
            if self.tables.known() {
                state["generator"]["arbitrary"] = arbitrary_json(&self.tables, Codes::None);
            }
        }
        if self.has_generator == Some(false) && self.test_signal_applied.is_some() {
            state["test_signal"] = test_signal_json(&self.test_signal);
        }
        state
    }

    /// Whether there is a capture to tell of, in the units of the settings.
    fn captured(&self) -> Result<(), String> {
        self.scope_connected()?;
        if self.traces.is_empty() {
            return Err("No capture yet. Call `acquire` first.".to_owned());
        }
        if self.traces_stale() {
            return Err(
                "The capture was taken with a different time base or scale than is set \
                 now. Call `wait_for_capture`, or `acquire` with mode `single`."
                    .to_owned(),
            );
        }
        Ok(())
    }

    /// What is measured of the capture shown: of it alone, not the mean of
    /// some as the table below the screen has it.
    fn remote_measurements(&mut self) -> Result<Vec<Content>, String> {
        self.captured()?;
        let math = self.math_trace();
        let rows = measure::rows(
            &self.traces,
            |channel| self.volts_of(channel),
            self.settings.time_scale.secs_per_div(),
            math.as_ref(),
            self.smooth,
        );
        let mut told = Map::new();
        for (channel, values) in rows {
            let mut row = Map::new();
            for (measured, name) in MEASURED {
                if let Some(value) = measured.of(&values) {
                    row.insert(name.to_owned(), json!(tidy(value)));
                }
            }
            if let Some(period) = Measured::Period.of(&values).filter(|period| *period > 0.0) {
                row.insert("frequency_hz".to_owned(), json!(tidy(1.0 / period)));
            }
            if channel == MATH_CHANNEL {
                row.insert(
                    "unit".to_owned(),
                    json!(math.as_ref().map_or("V", |math| math.unit)),
                );
                told.insert("math".to_owned(), Value::Object(row));
            } else {
                // The levels are of what is left of a signal that goes
                // beyond what the device captures.
                let clipped = self.trace_of(channel).is_some_and(|trace| trace.clipped);
                row.insert("clipped".to_owned(), json!(clipped));
                // Why there are no others.
                if self.trace_of(channel).is_some_and(Trace::is_band) {
                    row.insert("too_fast_for_time_base".to_owned(), json!(true));
                }
                told.insert(format!("ch{channel}"), Value::Object(row));
            }
        }
        told.insert("capture".to_owned(), json!(self.captures));
        Ok(text(&Value::Object(told)))
    }

    /// The samples of the capture shown, as the CSV file has them.
    fn remote_samples(&mut self, arguments: &Value) -> Result<Vec<Content>, String> {
        let map = object(arguments, "get_samples", &["points"])?;
        let points = match map.get("points") {
            Some(value) => number(value, "points", 2.0..=POINTS_MOST as f64)? as usize,
            None => POINTS as usize,
        };
        self.captured()?;
        let math = self.math_trace();
        let csv = export::csv(&self.traces, &self.settings, math.as_ref());
        let mut lines = csv.lines();
        let head = lines.next().unwrap_or_default();
        let rows: Vec<&str> = lines.collect();
        let picked = spread(rows.len(), points);
        let mut told = String::from(head);
        for row in &picked {
            told.push('\n');
            told += rows[*row];
        }
        Ok(vec![
            Content::Text(
                json!({
                    "capture": self.captures,
                    "rows": picked.len(),
                    "of": rows.len(),
                })
                .to_string(),
            ),
            Content::Text(told),
        ])
    }

    /// The spectrum of a trace of the capture shown, with the window that
    /// is set, and its highest peaks.
    fn remote_spectrum(&mut self, arguments: &Value) -> Result<Vec<Content>, String> {
        let map = object(arguments, "get_spectrum", &["channel", "peaks"])?;
        let count = match map.get("peaks") {
            Some(value) => number(value, "peaks", 1.0..=PEAKS_MOST as f64)? as usize,
            None => PEAKS as usize,
        };
        self.captured()?;
        let channel = match map.get("channel") {
            Some(value) => number(value, "channel", 1.0..=NUM_CHANNELS as f64)? as usize,
            None => self.traces[0].channel,
        };
        let trace = self.trace_of(channel).ok_or_else(|| {
            format!(
                "Channel {channel} is not in the capture. Enable it with `set` and capture again."
            )
        })?;
        if trace.is_band() {
            return Err(
                "The signal is too fast for this time base. Choose a faster time base.".to_owned(),
            );
        }
        let per_div = self.volts_of(channel).per_div;
        let (even, samples_per_div) = trace.even();
        let values: Vec<f32> = even.iter().map(|div| div * per_div).collect();
        let rate = samples_per_div as f64 / self.settings.time_scale.secs_per_div();
        let spectrum = analysis::spectrum(&values, rate, self.spectrum_window)
            .ok_or("The capture is too short for a spectrum.")?;
        let peaks: Vec<Value> = peaks(&spectrum, count)
            .into_iter()
            .map(|(hz, db)| json!({"frequency_hz": tidy(hz), "level_dbv": round(db as f64, 2)}))
            .collect();
        Ok(text(&json!({
            "capture": self.captures,
            "channel": channel,
            "sample_rate_hz": tidy(rate),
            "to_hz": tidy(rate / 2.0),
            "step_hz": tidy(spectrum.step),
            "window": spectrum.window.name(),
            "peaks": peaks,
        })))
    }

    /// A picture of the screen or of the window, as it is drawn next.
    fn remote_screenshot(&mut self, ctx: &egui::Context, call: Call) {
        let asked = object(&call.arguments, "screenshot", &["area"]).and_then(|map| {
            match map.get("area").and_then(Value::as_str) {
                None | Some("window") => Ok(egui::Rect::EVERYTHING),
                Some("screen") => self.screen_rect.ok_or(
                    "The scope screen is not shown in the window. Use `area` `window`.".to_owned(),
                ),
                Some(other) => Err(format!(
                    "area: `{other}` is not valid. Use `window` or `screen`."
                )),
            }
        });
        let rect = match asked {
            Ok(rect) => rect,
            Err(fault) => return call.answer(Err(fault)),
        };
        let pixels_per_point = ctx.pixels_per_point();
        ctx.request_screenshot(move |shot| {
            let rect = rect.intersect(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(shot.width() as f32, shot.height() as f32) / pixels_per_point,
            ));
            let answer =
                export::png(&shot, rect, pixels_per_point).map(|file| vec![Content::Png(file)]);
            call.answer(answer);
        });
    }
}

/// The values of a row of the measurements, by the names they are told
/// with.
const MEASURED: [(Measured, &str); 10] = [
    (Measured::Pp, "vpp"),
    (Measured::Mean, "mean"),
    (Measured::Min, "min"),
    (Measured::Max, "max"),
    (Measured::Rms, "rms"),
    (Measured::AcRms, "ac_rms"),
    (Measured::Period, "period_s"),
    (Measured::Duty, "duty"),
    (Measured::Rise, "rise_s"),
    (Measured::Fall, "fall_s"),
];

const FUNCTIONS: [(DeviceFunction, &str); 3] = [
    (DeviceFunction::Scope, "scope"),
    (DeviceFunction::DMM, "multimeter"),
    (DeviceFunction::AWG, "generator"),
];

const DMM_MODES: [(DmmMode, &str); 13] = [
    (DmmMode::AcA, "ac_a"),
    (DmmMode::DcA, "dc_a"),
    (DmmMode::AcMa, "ac_ma"),
    (DmmMode::DcMa, "dc_ma"),
    (DmmMode::DcMv, "dc_mv"),
    (DmmMode::AcMv, "ac_mv"),
    (DmmMode::DcV, "dc_v"),
    (DmmMode::AcV, "ac_v"),
    (DmmMode::Capacitance, "capacitance"),
    (DmmMode::Resistance, "resistance"),
    (DmmMode::Continuity, "continuity"),
    (DmmMode::Diode, "diode"),
    (DmmMode::Temperature, "temperature"),
];

fn name_of<T: PartialEq>(value: &T, all: &[(T, &'static str)]) -> &'static str {
    all.iter()
        .find(|(of, _)| of == value)
        .map_or("", |(_, name)| name)
}

/// The one of `all` that has the name `value` is, whatever its case.
fn choice<T: Clone>(value: &Value, what: &str, all: &[(T, &'static str)]) -> Result<T, String> {
    value
        .as_str()
        .and_then(|text| {
            all.iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(text))
                .map(|(of, _)| of.clone())
        })
        .ok_or_else(|| {
            let names: Vec<&str> = all.iter().map(|(_, name)| *name).collect();
            format!("{what} must be one of: {}.", names.join(", "))
        })
}

/// The `count` highest peaks of a spectrum, the highest first: where it is
/// higher than at both sides, with the frequency and the level set right
/// as those of a marker are.
fn peaks(spectrum: &Spectrum, count: usize) -> Vec<(f64, f32)> {
    let db = &spectrum.db;
    let mut tops: Vec<usize> = (1..db.len().saturating_sub(1))
        .filter(|&bin| db[bin] > db[bin - 1] && db[bin] >= db[bin + 1])
        .collect();
    tops.sort_by(|&a, &b| db[b].total_cmp(&db[a]));
    tops.into_iter()
        .take(count)
        .filter_map(|bin| spectrum.peak_near(bin as f64 * spectrum.step, 0))
        .collect()
}

/// A number as it is told: with the six digits it is good for, not with
/// those a float of 32 bits has as one of 64.
fn tidy(value: f64) -> f64 {
    format!("{value:.5e}").parse().unwrap_or(value)
}

fn round(value: f64, digits: i32) -> f64 {
    let by = 10f64.powi(digits);
    (value * by).round() / by
}

/// Which of `of` rows are told where `points` at most are: evenly through
/// them, the first and the last among them, so that the span of the
/// capture is that of what is told.
fn spread(of: usize, points: usize) -> Vec<usize> {
    let count = points.min(of);
    if count < 2 {
        return (0..count).collect();
    }
    (0..count).map(|idx| idx * (of - 1) / (count - 1)).collect()
}

/// The views, by the names a preset has them with.
const VIEWS: [&str; 3] = ["time", "xy", "spectrum"];

/// What a setting can be, for one that was given something else.
fn values_hint(key: &str, can: &'static Capabilities) -> String {
    fn all<T: ToString>(values: impl Iterator<Item = T>) -> String {
        let names: Vec<String> = values.map(|value| value.to_string()).collect();
        format!("Valid values: {}.", names.join(", "))
    }
    match key {
        "view" => return all(VIEWS.iter()),
        "math" => return all(MathOp::ALL.into_iter().map(MathOp::name)),
        INTERLEAVE_KEY if !can.interleave => return "This device has none.".to_owned(),
        INTERLEAVE_KEY => return "Valid values: true, false.".to_owned(),
        _ => {}
    }
    match key.split_once('_').map_or(key, |(_, rest)| rest) {
        "scale" if key.starts_with("ch") => all(Scale::offered(can)),
        "scale" => all(TimeScale::offered(can)),
        "probe" => all(Probe::offered(can)),
        "coupling" => all(Coupling::offered(can)),
        "slope" => all(TriggerSlope::offered(can)),
        "mode" => all(TriggerMode::my_iter()),
        "source" => "Valid values: 1, 2.".to_owned(),
        "bandwidth_limit" if !can.bandwidth_limit => "This device has none.".to_owned(),
        "sample_rate" if can.max_sample_rates.is_empty() => "This device has none.".to_owned(),
        "sample_rate" => all(MaxSampleRate::offered(can)),
        "enabled" | "bandwidth_limit" => "Valid values: true, false.".to_owned(),
        _ => "Use the format that `get_state` returns.".to_owned(),
    }
}

/// What `connect` is to connect to: the first oscilloscope found unless
/// it names another.
fn connect_target(map: &Map<String, Value>) -> Result<Target, String> {
    let text = |key: &str| match map.get(key) {
        None => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.trim().to_owned())),
        Some(_) => Err(format!("{key} must be a string that is not empty.")),
    };
    let (port, number, address) = (text("port")?, text("serial_number")?, text("address")?);
    match (port, number, address) {
        (None, None, None) => Ok(Target::Serial(None)),
        (Some(port), None, None) => Ok(Target::Serial(Some(port))),
        (None, Some(number), None) => Ok(Target::Device(number)),
        (None, None, Some(address)) if is_address(&address) => Ok(Target::Network(address)),
        (None, None, Some(_)) => {
            Err("address must be host:port, for example 127.0.0.1:5025.".to_owned())
        }
        _ => Err("Give at most one of `port`, `serial_number` and `address`.".to_owned()),
    }
}

/// The waveforms of the generator, by the names they are told with.
const WAVEFORMS: [(AwgType, &str); 9] = [
    (AwgType::Square, "square"),
    (AwgType::Ramp, "ramp"),
    (AwgType::Sin, "sine"),
    (AwgType::Trap, "trapezoid"),
    (AwgType::Arb, "arbitrary"),
    (AwgType::Arb1, "arb1"),
    (AwgType::Arb2, "arb2"),
    (AwgType::Arb3, "arb3"),
    (AwgType::Arb4, "arb4"),
];

/// The generator as it is set, and whether its output is on if the device
/// has told.
fn generator_json(awg: &AwgSettings, output: Option<bool>) -> Value {
    json!({
        "waveform": name_of(&awg.waveform, &WAVEFORMS),
        "frequency_hz": awg.frequency_hz,
        "amplitude_vpp": tidy(awg.amplitude_vpp as f64),
        "offset_v": tidy(awg.offset_v as f64),
        "square_high_percent": awg.duty_square,
        "ramp_rise_percent": awg.duty_ramp,
        "trapezoid_rise_percent": awg.trap_rise,
        "trapezoid_high_percent": awg.trap_high,
        "trapezoid_fall_percent": awg.trap_fall,
        "output": output,
    })
}

/// Sets what is given of the generator, within what the device lets choose
/// with its own keys, and tells whether the output is to be on or off.
fn set_generator(awg: &mut AwgSettings, value: &Value) -> Result<Option<bool>, String> {
    const KEYS: [&str; 10] = [
        "waveform",
        "frequency_hz",
        "amplitude_vpp",
        "offset_v",
        "square_high_percent",
        "ramp_rise_percent",
        "trapezoid_rise_percent",
        "trapezoid_high_percent",
        "trapezoid_fall_percent",
        "output",
    ];
    let map = object(value, "generator", &KEYS)?;
    if let Some(value) = map.get("waveform") {
        awg.waveform = choice(value, "waveform", &WAVEFORMS)?;
    }
    let most = awg.waveform.max_frequency();
    if let Some(value) = map.get("frequency_hz") {
        awg.frequency_hz = number(value, "frequency_hz", 1.0..=most as f64)?.round() as u32;
    } else if awg.frequency_hz > most {
        return Err(format!(
            "frequency_hz: this waveform goes up to {most} Hz, but the generator is set \
             to {} Hz. Give a lower frequency_hz.",
            awg.frequency_hz
        ));
    }
    let limit = AWG_MAX_LEVEL as f64;
    if let Some(value) = map.get("amplitude_vpp") {
        awg.amplitude_vpp = number(value, "amplitude_vpp", 0.0..=2.0 * limit)? as f32;
    }
    if let Some(value) = map.get("offset_v") {
        awg.offset_v = number(value, "offset_v", -limit..=limit)? as f32;
    }
    if awg.amplitude_vpp / 2.0 + awg.offset_v.abs() > AWG_MAX_LEVEL + 1e-6 {
        return Err(format!(
            "The output must stay within ±{AWG_MAX_LEVEL} V: an amplitude of {} Vpp with an \
             offset of {} V exceeds it. Reduce amplitude_vpp or offset_v.",
            awg.amplitude_vpp, awg.offset_v
        ));
    }
    let percent = |key: &str, to: &mut u8| -> Result<(), String> {
        if let Some(value) = map.get(key) {
            *to = number(value, key, 0.0..=100.0)?.round() as u8;
        }
        Ok(())
    };
    percent("square_high_percent", &mut awg.duty_square)?;
    percent("ramp_rise_percent", &mut awg.duty_ramp)?;
    percent("trapezoid_rise_percent", &mut awg.trap_rise)?;
    percent("trapezoid_high_percent", &mut awg.trap_high)?;
    percent("trapezoid_fall_percent", &mut awg.trap_fall)?;
    if awg.trap_rise as u32 + awg.trap_high as u32 + awg.trap_fall as u32 > 100 {
        return Err(
            "trapezoid_rise_percent, trapezoid_high_percent and trapezoid_fall_percent \
             together exceed 100 %."
                .to_owned(),
        );
    }
    awg.limit();
    map.get("output")
        .map(|value| boolean(value, "output"))
        .transpose()
}

/// Which table of the arbitrary waveform a reply tells the codes of.
#[derive(Clone, Copy)]
enum Codes {
    None,
    Loaded,
    /// 1 to 4.
    Slot(usize),
}

/// The points of the tables of the arbitrary waveform, and the codes of
/// one.
fn arbitrary_json(tables: &Tables, codes: Codes) -> Value {
    let slots: Vec<Option<usize>> = (1..=SLOTS).map(|slot| tables.saved(slot)).collect();
    let mut told = json!({
        "loaded_points": tables.loaded().map(<[u16]>::len),
        "slot_points": slots,
    });
    match codes {
        Codes::None => {}
        Codes::Loaded => told["codes"] = json!(tables.loaded()),
        Codes::Slot(slot) => {
            told["slot"] = json!(slot);
            told["codes"] = json!(tables.slot(slot));
        }
    }
    told
}

impl ScopeApp {
    /// The tool `arbitrary`.
    fn remote_arbitrary(&mut self, arguments: &Value) -> Result<Reply, String> {
        let map = object(
            arguments,
            "arbitrary",
            &["action", "codes", "slot", "timeout_s"],
        )?;
        if self.settings.function != DeviceFunction::AWG || !self.connected() {
            return Err(
                "The device is not in generator mode. First call `set` with only the \
                 function `generator`."
                    .to_owned(),
            );
        }
        if !self.tables.known() {
            return Err(
                "The device has not reported its arbitrary waveforms yet. Retry in a \
                 moment."
                    .to_owned(),
            );
        }
        let slot = || {
            map.get("slot")
                .and_then(Value::as_u64)
                .filter(|slot| (1..=SLOTS as u64).contains(slot))
                .map(|slot| slot as usize)
                .ok_or_else(|| format!("slot must be a whole number from 1 to {SLOTS}."))
        };
        let action: Action = match map.get("action").and_then(Value::as_str) {
            Some("read") => {
                let codes = match map.get("slot") {
                    None => Codes::Loaded,
                    Some(_) => Codes::Slot(slot()?),
                };
                return Ok(Reply::Now(text(&arbitrary_json(&self.tables, codes))));
            }
            Some("load") => {
                let codes = map
                    .get("codes")
                    .and_then(Value::as_array)
                    .and_then(|codes| {
                        codes
                            .iter()
                            .map(|code| {
                                code.as_u64()
                                    .filter(|&code| code <= u64::from(CODE_MAX))
                                    .map(|code| code as u16)
                            })
                            .collect::<Option<Vec<u16>>>()
                    })
                    .filter(|codes| arbitrary::POINTS.contains(&codes.len()))
                    .ok_or_else(|| {
                        format!(
                            "codes must be an array of {} to {} whole numbers from 0 to \
                             {CODE_MAX}.",
                            arbitrary::POINTS.start(),
                            arbitrary::POINTS.end()
                        )
                    })?;
                Box::new(move |d| d.set_arbitrary(&codes))
            }
            Some("save") => {
                let slot = slot()?;
                if !self.tables.has_loaded() {
                    return Err("No table is loaded to save. Load one first.".to_owned());
                }
                Box::new(move |d| d.save_arbitrary(slot))
            }
            Some("recall") => {
                let slot = slot()?;
                if self.tables.saved(slot) == Some(0) {
                    return Err(format!(
                        "Slot {slot} holds no saved table: it plays its built-in shape, \
                         which cannot be loaded."
                    ));
                }
                Box::new(move |d| d.load_arbitrary(slot))
            }
            Some("clear") => {
                let slot = slot()?;
                Box::new(move |d| d.clear_arbitrary(slot))
            }
            _ => {
                return Err("action must be one of: read, load, save, recall, clear.".to_owned());
            }
        };
        let codes = match map.get("action").and_then(Value::as_str) {
            Some("recall") => Codes::Loaded,
            _ => Codes::None,
        };
        self.change_tables(action);
        Ok(self.wait(Wait::Arbitrary { codes }))
    }
}

fn test_signal_json(signal: &TestSignal) -> Value {
    json!({"frequency_hz": signal.frequency_hz, "high_percent": signal.duty})
}

fn set_test_signal(signal: &mut TestSignal, value: &Value) -> Result<(), String> {
    let map = object(value, "test_signal", &["frequency_hz", "high_percent"])?;
    let most = AwgType::Square.max_frequency() as f64;
    if let Some(value) = map.get("frequency_hz") {
        signal.frequency_hz = number(value, "frequency_hz", 1.0..=most)?.round() as u32;
    }
    if let Some(value) = map.get("high_percent") {
        signal.duty = number(value, "high_percent", 0.0..=100.0)?.round() as u8;
    }
    Ok(())
}

/// The object `value` is, if it has none but `keys`.
fn object<'a>(
    value: &'a Value,
    what: &str,
    keys: &[&str],
) -> Result<&'a Map<String, Value>, String> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{what} must be an object with any of: {}.", keys.join(", ")))?;
    match map.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "{what}: unknown key `{key}`. Valid keys: {}.",
            keys.join(", ")
        )),
        None => Ok(map),
    }
}

fn boolean(value: &Value, what: &str) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("{what} must be true or false."))
}

fn number(value: &Value, what: &str, range: std::ops::RangeInclusive<f64>) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|number| range.contains(number))
        .ok_or_else(|| {
            format!(
                "{what} must be a number from {} to {}.",
                range.start(),
                range.end()
            )
        })
}

/// The tools, as `tools/list` tells them.
fn tools() -> Value {
    fn names<T: ToString>(values: impl Iterator<Item = T>) -> String {
        let names: Vec<String> = values.map(|value| value.to_string()).collect();
        names.join(", ")
    }
    let timeout = json!({
        "type": "number",
        "description": format!(
            "How long to wait, in seconds. Default {TIMEOUT_S}, maximum {TIMEOUT_MOST_S}."
        ),
    });
    let nothing = json!({"type": "object", "properties": {}, "additionalProperties": false});
    let settings = format!(
        "Scope settings by name, as `get_state` returns them under `settings`. Settings not \
         given stay unchanged. Not every device has all of the values: the error lists those \
         that the connected one has. Per channel, with the prefix `ch1_` or `ch2_`: `enabled` (true, \
         false), `scale` ({}; V/div at the scope input, without the probe factor), `position` \
         (divisions from the centre, -4 to 4), `probe` ({}), `coupling` ({}), \
         `bandwidth_limit`. Time base: `time_scale` ({}), `time_position` (position of the \
         trigger point, divisions from the centre, -6 to 6, or -5 to 5 with OpenOSC), \
         `time_roll` (true, false; roll mode, at 100 ms/div and slower, with OpenOSC at \
         200 ms/div and slower and the trigger mode Auto), `max_sample_rate` ({}; the highest \
         sample rate in MSa/s with one channel on, for the grade of the ADC: msa250 is above the \
         rated speed of every grade; the device keeps it, a preset does not), \
         `interleaved_sampling` (true, false; a channel enabled alone is sampled by both halves \
         of the ADC below 1 us/div, at twice the rate, which puts an image of the signal into \
         the spectrum at half the sample rate less its frequency; the device keeps it, a preset \
         does not). Trigger: `trigger_source` (1, 2; a channel that is on), \
         `trigger_slope` ({}), `trigger_mode` ({}), `trigger_level` (divisions from the centre \
         of the screen, not volts: -4 to 4). Display: `view` (time, xy, spectrum), `math`, \
         `smooth`, the cursors, `retain`, `measures`, the histogram and the spectrum, with the \
         names a preset uses.",
        names(Scale::my_iter()),
        names(Probe::my_iter()),
        names(Coupling::my_iter()),
        names(TimeScale::my_iter()),
        names(MaxSampleRate::my_iter()),
        names(TriggerSlope::my_iter()),
        names(TriggerMode::my_iter()),
    );
    json!([
        {
            "name": "get_state",
            "description": "Returns whether a device is connected and which one, its \
                function, whether it is capturing and the number of captures so far, all \
                scope settings by name once the device has reported them, the multimeter \
                reading, and the last error. While no device is connected, `ports` lists \
                the serial ports of the oscilloscopes found over USB, with the serial number \
                and the model where the port reports them, and `virtual_device` is the \
                address of the virtual oscilloscope if it is running on this computer.",
            "inputSchema": nothing,
        },
        {
            "name": "connect",
            "description": "Connects to the first oscilloscope found over USB. With \
                `serial_number`, connects to the oscilloscope with that serial number; with \
                `port`, to the one at that serial port; with `address`, to an oscilloscope \
                at a network address, or to the virtual oscilloscope `hantek2xx2-sim`, whose \
                input signals are set in its own window. Give at most one of the three. The \
                settings are read from the device. Returns the state once connected. \
                Capturing starts by itself if the scope is running, unless its trigger \
                mode is Single: `acquiring` tells. If the scope is stopped, \
                capturing starts when the scope is started with its Run/Stop key or with \
                `acquire`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "port": {"type": "string", "description": "A serial port from \
                        `ports` of `get_state`: `/dev/ttyACM0`, `COM3`."},
                    "serial_number": {"type": "string", "description": "A serial number \
                        from `ports` of `get_state`. It stays the same when the serial \
                        port changes."},
                    "address": {"type": "string", "description": "`host:port`, for \
                        example `127.0.0.1:5025`, where the virtual oscilloscope listens."},
                    "timeout_s": timeout,
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "disconnect",
            "description": "Releases the device and unlocks it. The scope is left running or stopped, \
                as it is.",
            "inputSchema": {
                "type": "object",
                "properties": {"timeout_s": timeout},
                "additionalProperties": false,
            },
        },
        {
            "name": "set",
            "description": "Sets the device function, scope settings, the multimeter mode, \
                the generator or the test signal, and the remote mode. Either \
                everything given is applied or, if any of it is invalid, nothing. Returns \
                the resulting state. The device may change related settings by itself; \
                `get_state` shows them a moment later.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "function": {"enum": ["scope", "multimeter", "generator"]},
                    "settings": {
                        "type": "object",
                        "description": settings,
                        "additionalProperties": {"type": ["string", "number", "boolean"]},
                    },
                    "multimeter_mode": {
                        "enum": ["ac_a", "dc_a", "ac_ma", "dc_ma", "dc_mv", "ac_mv", "dc_v",
                            "ac_v", "capacitance", "resistance", "continuity", "diode",
                            "temperature"],
                        "description": "What the multimeter measures. Needs the function \
                            `multimeter`, set before or in the same call. Connect the test \
                            leads to the sockets for that mode. With `acquire` mode `run`, \
                            `get_state` shows the reading once it is in the new mode. \
                            `ac_mv` is available with OpenOSC only. `temperature` is only \
                            reported: select it on the device, which also sets the \
                            thermocouple type.",
                    },
                    "multimeter": {
                        "type": "object",
                        "description": "Needs a reading. `hold` holds the reading. `relative` takes the present \
                            reading as the reference and shows the difference from it, and \
                            restarts the statistics. `reset_statistics` restarts the \
                            statistics that `get_state` shows: the count, minimum, maximum \
                            and mean of the readings within the range. A new mode ends \
                            `hold` and `relative`.",
                        "properties": {
                            "hold": {"type": "boolean"},
                            "relative": {"type": "boolean"},
                            "reset_statistics": {"type": "boolean"},
                        },
                        "additionalProperties": false,
                    },
                    "generator": {
                        "type": "object",
                        "description": "The AWG of a 2D42 or 2D72. Needs the function \
                            `generator`: set it first, in a separate call. Values not given \
                            stay unchanged. `amplitude_vpp` is the peak-to-peak voltage, 0 V to \
                            5 V. Half the amplitude plus the offset must stay within ±2.5 V. \
                            `output` turns the output on or off. `arbitrary` plays the \
                            loaded table, which the `arbitrary` tool loads; `arb1` to `arb4` \
                            play the table saved in their slot, or a built-in shape if the \
                            slot holds none. `get_state` tells under `arbitrary` the points \
                            of the loaded table and of each slot, 0 for the built-in shape.",
                        "properties": {
                            "waveform": {"enum": ["square", "ramp", "sine", "trapezoid",
                                "arbitrary", "arb1", "arb2", "arb3", "arb4"]},
                            "frequency_hz": {"type": "integer", "description": "From 1 Hz \
                                up to 10 MHz for square, 1 MHz for ramp, 5 MHz for \
                                trapezoid, and 25 MHz for the other waveforms."},
                            "amplitude_vpp": {"type": "number"},
                            "offset_v": {"type": "number"},
                            "square_high_percent": {"type": "integer"},
                            "ramp_rise_percent": {"type": "integer"},
                            "trapezoid_rise_percent": {"type": "integer"},
                            "trapezoid_high_percent": {"type": "integer"},
                            "trapezoid_fall_percent": {"type": "integer"},
                            "output": {"type": "boolean"},
                        },
                        "additionalProperties": false,
                    },
                    "remote_mode": {
                        "type": "boolean",
                        "description": "Whether the device is in its remote mode while \
                            capturing: its keys are locked and its screen shows no traces, \
                            and it sends up to about 60 captures per second instead of \
                            about 20. Default true. Set it to false to keep the device's \
                            keys and screen usable while capturing. Takes effect at once. \
                            The program keeps this setting: it can be set alone while no \
                            device is connected. Not available with OpenOSC.",
                    },
                    "test_signal": {
                        "type": "object",
                        "description": "The square wave that a 2C42 or 2C72 outputs, as \
                            these models have no generator. Can be set in any function.",
                        "properties": {
                            "frequency_hz": {"type": "integer",
                                "description": "1 to 10000000."},
                            "high_percent": {"type": "integer",
                                "description": "Duty cycle: the percentage of the period the \
                                signal is high."},
                        },
                        "additionalProperties": false,
                    },
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "acquire",
            "description": "`run` starts the scope and captures continuously; `stop` stops \
                the scope, as its Run/Stop key does; `single` \
                takes one capture, stops the scope and returns when the capture arrives; `auto` lets the device choose \
                settings for the signal, like its Auto key, and returns when it is done \
                (only while capturing is stopped). In the other functions `run` and `stop` \
                do what the Run/Stop key does there: with the function `multimeter`, \
                which is read all the time, `stop` holds the reading and `run` releases \
                it; with the function `generator`, `run` turns the output on and `stop` \
                turns it off. While capturing, the device's keys and screen are \
                off, unless `remote_mode` of `set` is false. While the scope is stopped, \
                they are usable: capturing starts again when the scope is started with \
                its Run/Stop key, and stops when it is stopped with it without \
                `remote_mode`. `acquiring` of `get_state` tells.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": {"enum": ["run", "stop", "single", "auto"]},
                    "timeout_s": timeout,
                },
                "required": ["mode"],
                "additionalProperties": false,
            },
        },
        {
            "name": "wait_for_capture",
            "description": "While capturing runs: returns when a capture taken with the \
                current settings arrives.",
            "inputSchema": {
                "type": "object",
                "properties": {"timeout_s": timeout},
                "additionalProperties": false,
            },
        },
        {
            "name": "get_measurements",
            "description": "Measurements of the displayed capture, for each channel: vpp, \
                mean, min, max, rms and ac_rms in volts, period_s, frequency_hz, duty (0 to \
                1), rise_s, fall_s, and whether the signal is clipped. For the math trace, \
                its levels. Values that cannot be measured are omitted: without a full \
                period on screen there is no frequency.",
            "inputSchema": nothing,
        },
        {
            "name": "get_samples",
            "description": "Samples of the displayed capture as CSV: the time in seconds \
                from the trigger, and the voltage of each channel. Of the 1200 samples per \
                screen, returns at most `points` rows, evenly spaced, including the first \
                and the last.",
            "inputSchema": {
                "type": "object",
                "properties": {"points": {
                    "type": "integer",
                    "description": format!("Default {POINTS}, maximum {POINTS_MOST}."),
                }},
                "additionalProperties": false,
            },
        },
        {
            "name": "get_spectrum",
            "description": "The highest peaks in the spectrum of one channel of the \
                displayed capture, in dBV (RMS), with the FFT window set by \
                `spectrum_window`. The device has 8 bits: anything 50 dB or more below the \
                highest peak is ADC noise. There is no anti-aliasing filter: a signal above \
                half the sample rate (Nyquist) appears at an aliased frequency.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "channel": {"type": "integer", "description": "1 or 2. Default: \
                        the first channel in the capture."},
                    "peaks": {
                        "type": "integer",
                        "description": format!("Default {PEAKS}, maximum {PEAKS_MOST}."),
                    },
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "preset",
            "description": "Presets are scope settings saved under a name: `list` them, \
                `load` one, `save` the current settings, or `delete` one.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"enum": ["list", "load", "save", "delete"]},
                    "name": {"type": "string"},
                },
                "required": ["action"],
                "additionalProperties": false,
            },
        },
        {
            "name": "arbitrary",
            "description": "The tables of the arbitrary waveform of the generator, in \
                generator mode. A table is one period of 2 to 1024 codes from 0 (the offset \
                minus half the amplitude) to 4095 (the offset plus half the amplitude); the \
                device plays 512 samples a period. `read` returns the loaded table. `load` loads \
                `codes`; the waveform `arbitrary` plays it, and it is lost when the device \
                is turned off. `save` saves the loaded table in `slot` 1 to 4, in the flash \
                of the device: `arb1` to `arb4` then play it in place of the built-in shape. \
                `recall` loads the table of a slot, in place of the loaded one, and returns \
                it. `clear` erases the table of a slot. `read` with `slot` returns the table \
                that the slot plays: the saved one, or the built-in shape as 512 codes. \
                Returns the points of the loaded \
                table and of the table saved in each slot, 0 for the built-in shape, once \
                the device has reported them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"enum": ["read", "load", "save", "recall", "clear"]},
                    "codes": {"type": "array", "items": {"type": "integer"}},
                    "slot": {"type": "integer", "description": "1 to 4."},
                    "timeout_s": timeout,
                },
                "required": ["action"],
                "additionalProperties": false,
            },
        },
        {
            "name": "screenshot",
            "description": "A PNG image of the whole window or, with `area` set to \
                `screen`, of the scope screen only.",
            "inputSchema": {
                "type": "object",
                "properties": {"area": {"enum": ["window", "screen"]}},
                "additionalProperties": false,
            },
        },
    ])
}

#[cfg(test)]
mod tests {
    use hantek2xx2_lib::instrument::Firmware;

    use super::*;

    #[test]
    fn tools_told() {
        let tools = tools();
        let tools = tools.as_array().unwrap();
        assert_eq!(tools.len(), 12);
        for tool in tools {
            assert!(tool["name"].is_string());
            assert!(
                tool["description"]
                    .as_str()
                    .is_some_and(|it| !it.is_empty())
            );
            assert_eq!(tool["inputSchema"]["type"], "object");
        }
    }

    #[test]
    fn generator_set() {
        let mut awg = AwgSettings::default();
        let output = set_generator(
            &mut awg,
            &json!({"waveform": "square", "frequency_hz": 2500, "amplitude_vpp": 1.5,
                "offset_v": -0.5, "square_high_percent": 25, "output": true}),
        )
        .unwrap();
        assert_eq!(output, Some(true));
        let told = generator_json(&awg, output);
        assert_eq!(told["waveform"], "square");
        assert_eq!(told["frequency_hz"], 2500);
        assert_eq!(told["amplitude_vpp"], 1.5);
        assert_eq!(told["offset_v"], -0.5);
        assert_eq!(told["square_high_percent"], 25);
        assert_eq!(told["output"], true);
        assert_eq!(generator_json(&awg, None)["output"], Value::Null);

        // What the device does not let choose is refused.
        let fails = |value: Value| set_generator(&mut awg.clone(), &value).is_err();
        assert!(fails(json!({"offset_v": 2.0})));
        assert!(fails(json!({"frequency_hz": 20_000_000})));
        assert!(fails(
            json!({"waveform": "ramp", "frequency_hz": 2_000_000})
        ));
        assert!(fails(json!({"waveform": "saw"})));
        assert!(fails(
            json!({"trapezoid_rise_percent": 60, "trapezoid_high_percent": 50})
        ));
        assert!(fails(json!({"duty": 10})));
        assert_eq!(set_generator(&mut awg, &json!({})), Ok(None));

        // An arbitrary waveform is told, and kept.
        set_generator(&mut awg, &json!({"waveform": "arb2"})).unwrap();
        assert_eq!(generator_json(&awg, None)["waveform"], "arb2");
        set_generator(&mut awg, &json!({"frequency_hz": 20_000_000})).unwrap();
        assert_eq!(awg.waveform, AwgType::Arb2);
    }

    #[test]
    fn test_signal_set() {
        let mut signal = TestSignal {
            frequency_hz: 1000,
            duty: 50,
        };
        set_test_signal(&mut signal, &json!({"frequency_hz": 25000})).unwrap();
        set_test_signal(&mut signal, &json!({"high_percent": 30})).unwrap();
        assert_eq!(
            test_signal_json(&signal),
            json!({"frequency_hz": 25000, "high_percent": 30})
        );
        assert!(set_test_signal(&mut signal, &json!({"frequency_hz": 0})).is_err());
        assert!(set_test_signal(&mut signal, &json!({"frequency_hz": 20_000_000})).is_err());
        assert!(set_test_signal(&mut signal, &json!({"high_percent": 101})).is_err());
        assert!(set_test_signal(&mut signal, &json!({"duty": 10})).is_err());
    }

    #[test]
    fn multimeter_modes() {
        // Each mode there is has a name, and one alone.
        for mode in DmmMode::my_iter() {
            let name = name_of(&mode, &DMM_MODES);
            assert!(!name.is_empty());
            assert_eq!(choice(&json!(name), "mode", &DMM_MODES), Ok(mode));
        }
        assert!(choice(&json!("volts"), "mode", &DMM_MODES).is_err());
    }

    #[test]
    fn what_a_setting_can_be() {
        let hantek = Capabilities::of(Firmware::Hantek2xx2);
        let openosc = Capabilities::of(Firmware::OpenOsc);
        assert!(values_hint("ch1_scale", openosc).contains("v2_5"));
        assert!(!values_hint("ch1_scale", hantek).contains("v2_5"));
        assert!(!values_hint("ch1_coupling", openosc).contains("GND"));
        assert!(values_hint("ch1_scale", hantek).contains("mv200"));
        assert!(values_hint("time_scale", hantek).contains("us100"));
        assert!(values_hint("trigger_mode", hantek).contains("Normal"));
        assert_eq!(tidy(1.0199999809265137), 1.02);
        assert_eq!(tidy(500000.00000000006), 500000.0);
        assert_eq!(tidy(7.947632670402526e-8), 7.94763e-8);
    }

    #[test]
    fn rows_told_span_the_capture() {
        let picked = spread(1200, 300);
        assert_eq!(picked.len(), 300);
        assert_eq!((picked[0], picked[299]), (0, 1199));
        assert!(picked.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(spread(5, 300), [0, 1, 2, 3, 4]);
        assert_eq!(spread(1200, 2), [0, 1199]);
        assert_eq!(spread(1, 300), [0]);
        assert!(spread(0, 300).is_empty());
    }

    #[test]
    fn highest_peaks() {
        let rate = 1e6;
        let samples: Vec<f32> = (0..1200)
            .map(|i| {
                let t = i as f64 / rate;
                ((std::f64::consts::TAU * 50e3 * t).sin()
                    + 0.1 * (std::f64::consts::TAU * 150e3 * t).sin()) as f32
            })
            .collect();
        let spectrum = analysis::spectrum(&samples, rate, analysis::Window::Hann).unwrap();
        let peaks = peaks(&spectrum, 2);
        assert!((peaks[0].0 - 50e3).abs() < 500.0, "{peaks:?}");
        assert!((peaks[1].0 - 150e3).abs() < 500.0, "{peaks:?}");
        assert!((peaks[0].1 - peaks[1].1 - 20.0).abs() < 0.5, "{peaks:?}");
    }
}
