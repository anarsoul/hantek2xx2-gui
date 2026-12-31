//! Worker thread owning the device, so that the UI never blocks on it.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use hantek2xx2_lib::instrument::arbitrary::SLOTS;
use hantek2xx2_lib::instrument::{
    Capabilities, DmmStatistics, Firmware, GeneratorSettings, Instrument, InstrumentError, Mode,
    Part, Port, ScopeSettings, TimeMode, TriggerState,
};
use hantek2xx2_lib::scpi::{Frame, ScpiError};
use hantek2xx2_lib::serial::{self, PortInfo, SerialError};
use hantek2xx2_lib::tcp;
use log::{debug, warn};

use crate::cfg::{DeviceFunction, DmmMode};
use crate::reading::DmmReading;
use crate::settings::Action;

/// The device, of whatever kind it is.
pub type Device = Instrument<Port>;

/// The errors of the device that are no failures here.
const NO_DATA: i32 = -230;
const HARDWARE_MISSING: i32 = -241;
/// What the auto set leaves in the queue when it found no signal.
const NO_SIGNAL: i32 = 100;

/// Whether the program has this function for a device.
pub fn has_function(can: &Capabilities, function: &DeviceFunction) -> bool {
    match function {
        DeviceFunction::Scope => true,
        DeviceFunction::DMM => can.multimeter,
        DeviceFunction::AWG => can.generator,
    }
}

/// The tables of the arbitrary waveforms.
fn read_arbitrary(device: &mut Device) -> Result<Arbitrary, InstrumentError> {
    let loaded = device.arbitrary()?;
    // A slot without a saved table answers its built-in shape as a
    // table: only the catalog tells the two apart.
    let saved = device.arbitrary_slots()?;
    let mut slots: [Vec<u16>; SLOTS] = Default::default();
    for (slot, table) in (1..).zip(&mut slots) {
        *table = device.arbitrary_slot(slot)?;
    }
    Ok(Arbitrary {
        loaded,
        slots,
        saved,
    })
}

/// Whether the device seems to be gone, unplugged: the port failed.
fn is_gone(error: &InstrumentError) -> bool {
    matches!(
        error,
        InstrumentError::Scpi(ScpiError::Io(_)) | InstrumentError::Serial(_)
    )
}

/// The remote mode of the firmware, which is of the scope: no traces on
/// the screen of the device, its keys locked, and more captures a second.
/// In another function it is left off: its message would be over the
/// multimeter and the generator.
fn set_remote(device: &mut Device, on: bool) -> Result<(), InstrumentError> {
    if on && device.mode()? != Mode::Scope {
        return Ok(());
    }
    device.set_remote(on)
}

/// Leaves the spectrum of the device for Y-T, if it shows it: the program
/// makes its own spectrum of the samples, and the device's takes time of
/// its processor, which then sends fewer captures. The device keeps the
/// mode when it is turned off. Whether it was left.
fn leave_spectrum(device: &mut Device, settings: &ScopeSettings) -> Result<bool, InstrumentError> {
    if settings.time_mode != TimeMode::Fft {
        return Ok(false);
    }
    device.set_time_mode(TimeMode::Main)?;
    Ok(true)
}

/// Pause between attempts while the device has nothing captured. Short:
/// asking whether it has is one short line and its reply.
const WAIT_DELAY: Duration = Duration::from_millis(4);
/// How long the device may have no capture before the window is told that
/// it waits. More than the quarter of a second between the parts of a slow
/// capture.
const WAITING_AFTER: Duration = Duration::from_millis(600);
/// Captures that follow each other within this time are asked for without
/// asking first whether there is one: see [`Worker::flowing`]. Those of a
/// rare trigger are not, for the device answers nothing else while it
/// waits for one.
const FLOWING_WITHIN: Duration = Duration::from_millis(250);
/// How often to look for what there is to connect to while no device is
/// connected.
const LOOK_POLL: Duration = Duration::from_secs(1);
/// Pause between multimeter readings; the meter itself updates a few times
/// per second.
const DMM_POLL: Duration = Duration::from_millis(200);
/// How often to ask the device what was changed on it while its
/// multimeter is read: its keys work then, and it has no way to tell by
/// itself.
const IDLE_POLL: Duration = Duration::from_millis(1000);

/// How often to see whether the connection to a device that is not asked
/// anything was closed.
const CLOSED_POLL: Duration = Duration::from_millis(500);

/// How many events may wait for the window before those that are only good
/// while they are new are not sent any more: captures, readings of the
/// multimeter, that the device is waiting.
///
/// The window takes the events when it is drawn, and a window that is not
/// seen is not drawn: minimised, on another desktop or behind others it
/// took none, dozens of captures a second built up, and it stood still
/// working through them all when it was turned to again.
const EVENTS_WAITING_MOST: usize = 4;
/// How soon the window is drawn after an event is sent to it. Not at once:
/// egui draws twice for each request to draw at once, the second time for
/// widgets that settle a frame late, and once for one that is to come
/// later. The second time had the window drawn for every capture twice,
/// and an event changes nothing that has to settle: what it shows is drawn
/// once, and what then needs another frame asks for it itself.
const REPAINT_DELAY: Duration = Duration::from_millis(1);
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AcquireMode {
    Stop,
    Run,
    Single,
}

/// The square that a device without a generator puts out instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TestSignal {
    pub frequency_hz: u32,
    /// The part of the period it is high, in percent.
    pub duty: u8,
}

/// What to connect to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The device at the serial port of this path, or without one the
    /// first that is found.
    Serial(Option<String>),
    /// The device of this serial number, at whichever serial port it is.
    Device(String),
    /// What answers SCPI at this address, `host:port`: the virtual device
    /// of hantek2xx2-fw, or a serial port that another computer has put on the network.
    Network(String),
}

impl Target {
    /// The target as it is written, in the command line and in what is
    /// remembered: `host:port`, `serial:` and a serial number, or else the path of a serial port.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            None
        } else if let Some(number) = text.strip_prefix(SERIAL_NUMBER) {
            let number = number.trim();
            (!number.is_empty()).then(|| Self::Device(number.to_owned()))
        } else if is_address(text) {
            Some(Self::Network(text.to_owned()))
        } else {
            Some(Self::Serial(Some(text.to_owned())))
        }
    }

    /// What [`Target::parse`] reads; nothing for the first device found.
    pub fn text(&self) -> String {
        match self {
            Self::Serial(None) => String::new(),
            Self::Serial(Some(path)) => path.clone(),
            Self::Device(number) => format!("{SERIAL_NUMBER}{number}"),
            Self::Network(address) => address.clone(),
        }
    }

    /// The target that a port is chosen by: its serial number, which
    /// stays when the port is another, or its path if it tells none.
    pub fn of_port(port: &PortInfo) -> Self {
        match &port.serial_number {
            Some(number) => Self::Device(number.clone()),
            None => Self::Serial(Some(port.path.clone())),
        }
    }

    /// The port among `ports` that this target is, if it is one of them.
    pub fn port<'a>(&self, ports: &'a [PortInfo]) -> Option<&'a PortInfo> {
        match self {
            Self::Serial(None) => ports.first(),
            Self::Serial(Some(path)) => ports.iter().find(|port| &port.path == path),
            Self::Device(number) => ports
                .iter()
                .find(|port| port.serial_number.as_ref() == Some(number)),
            Self::Network(_) => None,
        }
    }
}

/// What a serial number is written after, where a target is text.
const SERIAL_NUMBER: &str = "serial:";

/// Whether `text` is `host:port`, and no path of a serial port: those
/// have no colon before a number, `/dev/ttyACM0` and `COM3`.
pub fn is_address(text: &str) -> bool {
    text.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty() && !host.contains(['/', '\\']) && port.parse::<u16>().is_ok()
    })
}

pub enum Command {
    /// Leave the device in order and end.
    Quit,
    Connect(Target),
    Disconnect,
    Apply(Vec<Action>),
    /// As [`Command::Apply`], with what changes the tables of the
    /// arbitrary waveform: they are read again after it. Only these can
    /// change them, the keys of the device cannot, and they are up to
    /// 10 KB.
    ApplyTables(Vec<Action>),
    Acquire(AcquireMode),
    /// Keep reading the multimeter, or stop that. The device keeps its
    /// keys and its screen: the remote mode is of the scope.
    Dmm(bool),
    /// Read the function and the settings back from the device.
    Sync,
    /// Whether the device is put into its remote mode while it captures:
    /// see [`set_remote`]. Without, its keys and its screen work, and it
    /// sends about a third of the captures. Takes effect at once.
    RemoteMode(bool),
    /// Capture as [`Command::Acquire`] with [`AcquireMode::Run`] does,
    /// but leave a scope that is stopped as it is: [`Event::Halted`]
    /// tells, and it keeps its keys until they start it. After
    /// connecting.
    Follow,
    /// Stop the scope, as its `Run/Stop` key does, while it captures for
    /// the program: [`Event::Halted`] tells, and the device has its keys
    /// again, which start it as `Command::Acquire` does.
    Halt,
    /// Have the device find its settings by itself, as its Auto key does.
    AutoSet,
    /// Read the calibration record of the FPGA, for a file of it.
    ReadCalibrationRecord,
}

pub struct Capture {
    /// The channels that were on, each with its points and what turns
    /// them into volts and seconds. At 100 ms/div and slower, and in the
    /// roll mode, it is what there is of the capture so far.
    pub frame: Frame,
    /// Whether it is all of a capture and not a part of one that is still
    /// taken.
    pub complete: bool,
    /// The changes carried out before it was asked for.
    pub applied: Applied,
}

/// How many [`Command::Apply`] the worker had carried out when it read
/// something back: what was read is older than a change sent after those.
pub type Applied = u64;

pub enum Event {
    /// Device name, its current scope settings if they could be read (if
    /// not, they are read again, and [`Event::Settings`] brings them),
    /// whether it has a generator if it tells, and what it is connected
    /// through: the serial port or the address. Last what the device has
    /// to set.
    Connected(
        String,
        Option<ScopeSettings>,
        Option<bool>,
        String,
        &'static Capabilities,
    ),
    /// What there is to connect to, told while no device is connected,
    /// when it is something else than before.
    Found(Found),
    Disconnected,
    /// The version of the firmware of the device, sent after `Connected`.
    Firmware(String),
    /// Settings read back after changing some: the device adjusts related
    /// ones on its own.
    Settings(ScopeSettings, Applied),
    /// The function the device is in, read along with the settings.
    Function(DeviceFunction, Applied),
    /// The generator settings, read while the device is switched to the
    /// generator. Not sent while they cannot be read.
    Awg(GeneratorSettings, Applied),
    /// The tables of the arbitrary waveforms, read with the generator
    /// settings the first time and after [`Command::ApplyTables`].
    Arbitrary(Arbitrary, Applied),
    /// The square that a device without a generator puts out instead.
    /// Not sent while it cannot be read.
    TestSignal(TestSignal, Applied),
    /// The device refused to switch to this function: it does not have it.
    FunctionUnavailable(DeviceFunction),
    Capture(Capture),
    /// The reading of the multimeter, and the statistics the device keeps
    /// of its readings, if it tells them.
    Dmm(DmmReading, Option<DmmStatistics>, Applied),
    /// Acquisition is running but the device did not deliver data in time,
    /// e.g. it is waiting for a trigger.
    Waiting,
    /// Acquisition has ended, because of an error.
    AcquireStopped,
    /// The single capture that was asked for is here, and the scope is
    /// stopped, as after `Command::Halt`.
    SingleTaken,
    /// Whether the scope is stopped while it is to capture for the
    /// program: with its `Run/Stop` key, which works without the remote
    /// mode. Told every time the settings are read meanwhile.
    Halted(bool),
    /// The device is done finding its settings, or has failed to.
    AutoSetDone,
    /// The calibration record of the FPGA, asked for with
    /// [`Command::ReadCalibrationRecord`]. [`Event::Error`] comes in its
    /// place if the device has none.
    CalibrationRecord(Vec<u8>),
    Error(String),
}

/// The tables of the arbitrary waveforms of the generator.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Arbitrary {
    /// The loaded table, empty if there is none.
    pub loaded: Vec<u16>,
    /// The table that each slot plays: the one saved in it, or its
    /// built-in shape as the device tells it, 512 codes.
    pub slots: [Vec<u16>; SLOTS],
    /// How many codes the table saved in each slot has, 0 where it plays
    /// its built-in shape.
    pub saved: [usize; SLOTS],
}

/// What there is to connect to.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Found {
    /// The serial ports that are devices.
    pub ports: Vec<PortInfo>,
    /// Whether a program listens where the virtual device does,
    /// [`tcp::VIRTUAL_DEVICE`]. Which it is, is known once it is
    /// connected.
    pub virtual_device: bool,
}

pub struct DeviceHandle {
    tx: Sender<Command>,
    rx: Receiver<Event>,
    thread: Option<thread::JoinHandle<()>>,
    /// The thread has left the device in order and ended.
    done: Arc<AtomicBool>,
    /// Events sent and not taken yet: see [`EVENTS_WAITING_MOST`].
    waiting: Arc<AtomicUsize>,
    /// [`Command::Apply`] sent so far.
    applies: Cell<Applied>,
}

impl Drop for DeviceHandle {
    /// Waits until the device is left in order: out of remote control.
    ///
    /// Not for longer than [`QUIT_TIMEOUT`]: the device does not answer
    /// while it finds its settings, for up to half a minute, and the window
    /// is closed meanwhile. It is not locked then.
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            if wait_done(&self.done) {
                let _ = thread.join();
            } else {
                warn!("the device thread does not end, leaving it");
            }
        }
    }
}

/// How long [`DeviceHandle::quitter`] waits for the device to be left in
/// order. Longer than anything but the device finding its settings.
const QUIT_TIMEOUT: Duration = Duration::from_secs(3);

/// Waits for the worker to have left the device in order, for no longer than
/// [`QUIT_TIMEOUT`]. Returns whether it has.
fn wait_done(done: &AtomicBool) -> bool {
    let since = Instant::now();
    while !done.load(Ordering::Relaxed) {
        if since.elapsed() >= QUIT_TIMEOUT {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

impl DeviceHandle {
    pub fn spawn(ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let ended = done.clone();
        let waiting = Arc::new(AtomicUsize::new(0));
        let sent = waiting.clone();
        let thread = thread::Builder::new()
            .name(THREAD.to_string())
            .spawn(move || Worker::new(cmd_rx, event_tx, sent, ended, ctx).run())
            .expect("failed to spawn the device thread");
        Self {
            tx: cmd_tx,
            rx: event_rx,
            thread: Some(thread),
            done,
            waiting,
            applies: Cell::new(0),
        }
    }

    pub fn send(&self, command: Command) {
        if matches!(command, Command::Apply(_) | Command::ApplyTables(_)) {
            self.applies.set(self.applies.get() + 1);
        }
        if self.tx.send(command).is_err() {
            warn!("device thread is gone");
        }
    }

    /// Something to call from any thread when the program is to end and
    /// nothing else may get to it, as on a signal: it has the device left
    /// in order, and returns once that is done or has taken too long.
    pub fn quitter(&self) -> impl Fn() + Send + 'static + use<> {
        let tx = self.tx.clone();
        let done = self.done.clone();
        move || {
            let _ = tx.send(Command::Quit);
            wait_done(&done);
        }
    }

    /// Whether the worker has ended, as after a panic: nothing takes what
    /// is sent then.
    pub fn gone(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    /// How many [`Command::Apply`] were sent so far.
    pub fn applies(&self) -> Applied {
        self.applies.get()
    }

    /// Whether what was read back after `applied` changes is as new as what
    /// was sent: older is not to be shown, a change sent since would be
    /// undone on the screen until it is read back too.
    pub fn is_current(&self, applied: Applied) -> bool {
        applied == self.applies.get()
    }

    pub fn poll(&self) -> impl Iterator<Item = Event> + '_ {
        self.rx.try_iter().inspect(|_| {
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        })
    }
}

/// Settings that could not be read. The window does not know them then,
/// and sends nothing of them until they are read: a read that failed,
/// as one that timed out, is no reason to change what the device is set
/// to.
#[derive(Default)]
struct Unread {
    scope: bool,
    generator: bool,
    test_signal: bool,
}

impl Unread {
    fn any(&self) -> bool {
        self.scope || self.generator || self.test_signal
    }
}

struct Worker {
    rx: Receiver<Command>,
    tx: Sender<Event>,
    /// Events sent and not taken yet: see [`EVENTS_WAITING_MOST`].
    waiting: Arc<AtomicUsize>,
    /// Set once the device is left in order and the worker is gone.
    done: Arc<AtomicBool>,
    ctx: egui::Context,
    device: Option<Device>,
    /// The capture that was read last, as far as it was taken then: the
    /// device gives the one it holds again while it has no more.
    part: Option<Part>,
    /// The number of the capture that the device held when a single
    /// capture was asked for: it began before, and is not the one.
    skip: Option<u32>,
    /// The last two captures came one soon after the other, and nothing
    /// was asked of the worker since: the next is asked for at once.
    /// Asking first whether there is one takes a line and its reply more
    /// for each capture, which over WiFi is a good part of its time.
    flowing: bool,
    /// When the device was asked last what it holds.
    asked_at: Instant,
    acquire: AcquireMode,
    /// Settings were changed and not read back yet.
    readback_pending: bool,
    /// What could not be read and is to be read again.
    unread: Unread,
    /// [`Event::Waiting`] was sent, and no capture since.
    told_waiting: bool,
    /// When the last capture came, or when it was begun to wait for one.
    capture_at: Instant,
    /// [`Command::Apply`] carried out so far, one for each sent.
    applied: Applied,
    /// The tables of the arbitrary waveform are to be read: they were
    /// not yet, or what was applied may have changed them.
    table_stale: bool,
    /// When to read the function and the settings back if nothing else does.
    next_poll: Instant,
    /// The device is in its remote mode: it locks its keys and draws no
    /// traces then, and sends two to three times as many captures. While
    /// acquiring, if `remote_mode` says so.
    locked: bool,
    /// Whether it is to be locked then: see [`Command::RemoteMode`].
    remote_mode: bool,
    /// The scope was stopped at the device while acquiring: see
    /// [`Event::Halted`].
    halted: bool,
    /// The settings were read before their time since it was, because
    /// captures came again: once, should a device send them while it
    /// says that it is stopped.
    halt_checked: bool,
    /// The captures that came since it was.
    halted_captures: u32,
    /// Whether the device has a generator, if it tells.
    has_generator: Option<bool>,
    /// The version of the firmware of the device.
    firmware: String,
    /// Keep reading the multimeter.
    dmm: bool,
    /// The last multimeter read failed: say so once, not five times a second.
    dmm_failing: bool,
    /// What the window was told that there is to connect to, and when to
    /// look again.
    found: Option<Found>,
    next_look: Instant,
}

impl Drop for Worker {
    /// Leaves the device in order when the worker ends, also when it ends
    /// with a panic: the device stays locked until it is told otherwise.
    fn drop(&mut self) {
        self.disconnect();
        self.done.store(true, Ordering::Relaxed);
        // Without, the window went on saying it is connected and running,
        // with nothing to take what it sends.
        if thread::panicking() {
            self.emit(Event::Disconnected);
            self.emit(Event::Error(failed()));
        }
    }
}

/// What is told of a thread that ended with a panic. The panic itself is
/// in the log: see [`crate::report`].
pub fn failed() -> String {
    let log = match crate::report::log_path() {
        Some(path) => format!(" Details are in {}.", path.display()),
        None => String::new(),
    };
    format!(
        "The device thread of the program crashed. Restart the program to use the device \
         again.{log}"
    )
}

/// The name of the worker's thread: [`crate::report`] knows its panics by
/// it.
pub const THREAD: &str = "hantek-device";

impl Worker {
    fn new(
        rx: Receiver<Command>,
        tx: Sender<Event>,
        waiting: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
        ctx: egui::Context,
    ) -> Self {
        Self {
            rx,
            tx,
            waiting,
            done,
            ctx,
            device: None,
            part: None,
            skip: None,
            flowing: false,
            asked_at: Instant::now(),
            acquire: AcquireMode::Stop,
            readback_pending: false,
            unread: Unread::default(),
            told_waiting: false,
            capture_at: Instant::now(),
            applied: 0,
            table_stale: true,
            next_poll: Instant::now(),
            locked: false,
            remote_mode: true,
            halted: false,
            halt_checked: false,
            halted_captures: 0,
            has_generator: None,
            firmware: String::new(),
            dmm: false,
            dmm_failing: false,
            found: None,
            next_look: Instant::now(),
        }
    }

    fn emit(&self, event: Event) {
        self.waiting.fetch_add(1, Ordering::Relaxed);
        // If the UI is gone the next recv() ends the thread.
        let _ = self.tx.send(event);
        self.ctx.request_repaint_after(REPAINT_DELAY);
    }

    /// Sends an event that is only good while it is new, unless the window
    /// has not taken the ones before: see [`EVENTS_WAITING_MOST`].
    /// Returns whether it was sent.
    fn emit_news(&self, event: Event) -> bool {
        let send = self.waiting.load(Ordering::Relaxed) < EVENTS_WAITING_MOST;
        if send {
            self.emit(event);
        }
        send
    }

    /// Tells the window that the device has no capture for it yet: once,
    /// not every time it is asked, for each event has the window drawn anew.
    fn tell_waiting(&mut self) {
        if !self.told_waiting
            && self.capture_at.elapsed() >= WAITING_AFTER
            && self.emit_news(Event::Waiting)
        {
            self.told_waiting = true;
        }
    }

    /// What the device has to set.
    fn can(&self) -> &'static Capabilities {
        match &self.device {
            Some(device) => device.capabilities(),
            None => Capabilities::of(Firmware::Hantek2xx2),
        }
    }

    fn acquiring(&self) -> bool {
        self.device.is_some() && self.acquire != AcquireMode::Stop
    }

    /// Whether the keys of the device work while it captures for the
    /// program: its settings may change without a word then.
    fn keys_while_capturing(&self) -> bool {
        self.can().keys_while_capturing || !self.locked
    }

    /// Puts the device into its remote mode, if it is to be in it, while
    /// it captures and the scope runs. A scope that is stopped keeps its
    /// keys: `Run/Stop` starts it.
    fn lock(&mut self) -> Result<(), InstrumentError> {
        let lock = self.remote_mode && self.acquiring() && !self.halted;
        if lock != self.locked
            && let Some(device) = self.device.as_mut()
        {
            set_remote(device, lock)?;
            self.locked = lock;
        }
        Ok(())
    }

    fn run(mut self) {
        loop {
            // Idle: block until told what to do. Otherwise go on with the
            // work as soon as nothing is queued, or when its time has come.
            let command = if self.readback_pending || self.acquiring() {
                match self.rx.try_recv() {
                    Ok(command) => Some(command),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break,
                }
            } else if self.dmm && self.device.is_some() {
                match self.rx.recv_timeout(DMM_POLL) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else if self.device.is_none() {
                // No device: see which there are to connect to.
                let wait = self.next_look.saturating_duration_since(Instant::now());
                match self.rx.recv_timeout(wait) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => {
                        self.look();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else if self.unread.any() {
                // Until then the window shows nothing to change: that is
                // need enough for the key the device throws away.
                let wait = self.next_poll.saturating_duration_since(Instant::now());
                match self.rx.recv_timeout(wait) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => {
                        self.readback_pending = true;
                        None
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                // Not a word to the device without need: it throws away the
                // first key pressed on it after every command. That its
                // connection was closed is seen without one.
                match self.rx.recv_timeout(CLOSED_POLL) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => {
                        if self.device.as_ref().is_some_and(Device::is_closed) {
                            self.fail(ScpiError::Io(tcp::closed()).into());
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            };

            match command {
                Some(Command::Quit) => break,
                Some(command) => {
                    self.take_coming();
                    self.handle(command);
                }
                // Once per burst of changes, not once per change.
                None if self.readback_pending => self.readback(),
                // The keys of this one work while it captures; of another
                // only what could not be read is to be read.
                None if self.acquiring()
                    && (self.keys_while_capturing() || self.unread.any())
                    && Instant::now() >= self.next_poll =>
                {
                    self.readback()
                }
                // Nothing is read back meanwhile from one whose keys are
                // locked while it captures for a program: nothing changes
                // on it that was not changed from here.
                None if self.acquiring() => self.capture(),
                None => {
                    self.read_dmm();
                    if Instant::now() >= self.next_poll {
                        self.readback_pending = self.device.is_some();
                    }
                }
            }
        }
        // Dropping the worker leaves the device in order.
    }

    /// Tells the window what there is to connect to, if it is something
    /// else than it knows: each event has the window drawn anew.
    fn look(&mut self) {
        self.next_look = Instant::now() + LOOK_POLL;
        let ports = serial::ports().unwrap_or_else(|error| {
            debug!("can not list the serial ports: {}", error);
            Vec::new()
        });
        let found = Found {
            ports,
            virtual_device: tcp::is_listening(tcp::VIRTUAL_DEVICE),
        };
        if self.found.as_ref() != Some(&found) {
            self.found = Some(found.clone());
            self.emit(Event::Found(found));
        }
    }

    fn handle(&mut self, command: Command) {
        self.flowing = false;
        match command {
            // Ends the thread before it gets here.
            Command::Quit => {}
            Command::Connect(target) => {
                self.disconnect();
                match self.connect(target) {
                    Ok((info, settings, through)) => {
                        self.emit(Event::Connected(
                            info,
                            settings,
                            self.has_generator,
                            through,
                            self.can(),
                        ));
                        self.emit(Event::Firmware(self.firmware.clone()));
                        self.read_test_signal();
                    }
                    Err(error) => self.emit(Event::Error(error.to_string())),
                }
            }
            Command::Disconnect => {
                self.disconnect();
                self.emit(Event::Disconnected);
            }
            Command::Apply(actions) => {
                self.applied += 1;
                self.apply(actions);
                self.readback_pending = self.device.is_some();
            }
            Command::ApplyTables(actions) => {
                self.table_stale = true;
                self.handle(Command::Apply(actions));
            }
            Command::Dmm(read) => {
                self.dmm_failing = false;
                let Some(device) = self.device.as_mut() else {
                    self.dmm = false;
                    return;
                };
                if read != self.dmm {
                    self.dmm = read;
                    match set_remote(device, read) {
                        Ok(()) => self.locked = read,
                        Err(error) => self.fail(error),
                    }
                }
            }
            Command::Sync => self.readback_pending = self.device.is_some(),
            Command::RemoteMode(on) => {
                self.remote_mode = on;
                if !self.acquiring() {
                    return;
                }
                match self.lock() {
                    // What the keys changed since is not known here.
                    Ok(()) => self.readback_pending = true,
                    Err(error) => self.fail(error),
                }
            }
            Command::Follow => {
                if self.device.is_none() || self.acquire != AcquireMode::Stop {
                    return;
                }
                self.told_waiting = false;
                self.capture_at = Instant::now();
                self.acquire = AcquireMode::Run;
                if let Err(error) = self.begin_acquiring(false) {
                    self.fail(error);
                }
            }
            Command::Halt => {
                if !self.acquiring() {
                    return;
                }
                match self.halt() {
                    Ok(()) => self.emit(Event::Halted(true)),
                    Err(error) => self.fail(error),
                }
            }
            Command::AutoSet => {
                // The device does not answer for some seconds. With no
                // signal it changes nothing, and that is no failure.
                let found = match self.device.as_mut() {
                    Some(device) => match device.auto_set() {
                        Err(error) if error.code() == Some(NO_SIGNAL) => Ok(()),
                        other => other,
                    },
                    None => Ok(()),
                };
                match found {
                    // What it found first: who waits for the end is to
                    // have it.
                    Ok(()) => self.readback(),
                    // Not read then: that would fail as well, after as
                    // long again, and its error would be told instead.
                    Err(error) => self.fail(error),
                }
                self.emit(Event::AutoSetDone);
            }
            Command::ReadCalibrationRecord => {
                let Some(device) = self.device.as_mut() else {
                    return;
                };
                match device.calibration_record() {
                    Ok(record) => self.emit(Event::CalibrationRecord(record)),
                    Err(error) if is_gone(&error) => self.fail(error),
                    // A device that could not read its record goes on as
                    // before: the capture is not to stop for it.
                    Err(error) => self.emit(Event::Error(error.to_string())),
                }
            }
            Command::Acquire(acquire) => {
                debug!("acquire: {:?}", acquire);
                self.told_waiting = false;
                self.capture_at = Instant::now();
                let was = self.acquire;
                self.acquire = acquire;
                self.skip = None;
                let result = match (was, self.acquire) {
                    (AcquireMode::Stop, AcquireMode::Run | AcquireMode::Single) => {
                        self.begin_acquiring(true)
                    }
                    // Asked for again after the scope was stopped at the
                    // device: it is to be started.
                    (_, AcquireMode::Run | AcquireMode::Single) if self.halted => {
                        self.begin_acquiring(true)
                    }
                    (AcquireMode::Run | AcquireMode::Single, AcquireMode::Stop) => {
                        self.end_acquiring()
                    }
                    _ => Ok(()),
                };
                if let Err(error) = result {
                    self.fail(error);
                }
            }
        }
    }

    /// Starts the scope if it is stopped, for it has no captures to send
    /// else, and locks the device, unless it is to stay as it is. Without
    /// `start` a stopped scope is left so, for its keys to start.
    fn begin_acquiring(&mut self, start: bool) -> Result<(), InstrumentError> {
        let Some(device) = self.device.as_mut() else {
            return Ok(());
        };
        // If the device does not say, take it to be running.
        let settings = device.scope_settings().ok();
        let stopped = settings
            .as_ref()
            .is_some_and(|settings| settings.state == TriggerState::Stopped);
        if stopped && start {
            device.run()?;
        }
        // Its keys may have chosen it since it was connected.
        if let Some(settings) = &settings
            && leave_spectrum(device, settings)?
        {
            self.readback_pending = true;
        }
        self.set_halted(stopped && !start);
        self.lock()?;
        // What is shown is to be newer than the request for it: not what
        // the device holds now. Of a slow capture that it is taking, the
        // parts that come from here on are shown, as on its screen.
        if let Some(device) = self.device.as_mut() {
            let held = device.held()?;
            self.part = Some(held);
            // The one capture is to have begun after it was asked for.
            if self.acquire == AcquireMode::Single {
                self.skip = Some(held.sequence);
            }
        }
        // The last word on it, whatever was told before: locked, the
        // device is not asked again.
        self.emit(Event::Halted(self.halted));
        Ok(())
    }

    /// Unlocks the device. The scope goes on running: it is not stopped
    /// from here, after a single capture neither.
    fn end_acquiring(&mut self) -> Result<(), InstrumentError> {
        self.set_halted(false);
        let Some(device) = self.device.as_mut() else {
            return Ok(());
        };
        self.locked = false;
        device.set_remote(false)
    }

    /// Stops the scope, as its `Run/Stop` key does, and gives the device
    /// its keys back. It is followed from here on: a single capture that
    /// was waited for is not any more.
    fn halt(&mut self) -> Result<(), InstrumentError> {
        let Some(device) = self.device.as_mut() else {
            return Ok(());
        };
        // Stopped first: the device draws the capture that it holds when
        // it leaves the remote mode.
        device.stop()?;
        self.acquire = AcquireMode::Run;
        self.set_halted(true);
        self.readback_pending = true;
        self.lock()
    }

    fn set_halted(&mut self, halted: bool) {
        if halted != self.halted {
            self.halted = halted;
            self.halt_checked = false;
            self.halted_captures = 0;
        }
    }

    fn connect(
        &mut self,
        target: Target,
    ) -> Result<(String, Option<ScopeSettings>, String), InstrumentError> {
        let (maker, through, mut device) = match target {
            Target::Serial(Some(path)) => {
                let device = Device::open_any(Some(&path))?;
                ("Hantek", path, device)
            }
            // The first that is found, or the one of a serial number: by
            // the path it has now, which the window tells.
            Target::Serial(None) | Target::Device(_) => {
                let ports = serial::ports()?;
                let Some(port) = target.port(&ports) else {
                    return Err(match target {
                        Target::Device(serial_number) => SerialError::NoDevice { serial_number },
                        _ => SerialError::NotFound,
                    }
                    .into());
                };
                let device = Device::open_any(Some(&port.path))?;
                ("Hantek", port.path.clone(), device)
            }
            Target::Network(address) => {
                let device = Device::connect_any(&address)?;
                ("Network", address, device)
            }
        };

        // A program that was killed while it captured has left the device
        // in the remote mode, if the port was not closed since.
        device.set_remote(false)?;
        // The scope stands still in the other functions.
        device.set_mode(Mode::Scope)?;
        let mut read = device.scope_settings();
        if let Ok(settings) = &read
            && leave_spectrum(&mut device, settings)?
        {
            read = device.scope_settings();
        }
        let settings = match read {
            Ok(settings) => Some(settings),
            Err(error) => {
                warn!("can not read the device settings: {}", error);
                None
            }
        };
        self.unread = Unread {
            scope: settings.is_none(),
            ..Unread::default()
        };
        self.table_stale = true;
        let identity = device.identity();
        // Not told of one that the generator is not supported of: it is not
        // without one, and has no test signal in place of it.
        self.has_generator = device
            .capabilities()
            .generator
            .then_some(identity.generator);
        let maker = match identity.family {
            Firmware::OpenOsc if maker == "Hantek" => "ZOYI",
            _ if identity.is_virtual() => "Virtual",
            _ => maker,
        };
        self.firmware = identity.firmware.clone();
        let name = format!("{maker} {}", identity.model);
        self.part = None;
        self.skip = None;
        self.device = Some(device);
        Ok((name, settings, through))
    }

    fn readback(&mut self) {
        self.take_coming();
        self.readback_pending = false;
        self.next_poll = Instant::now() + IDLE_POLL;
        let Some(device) = self.device.as_mut() else {
            return;
        };
        let can = device.capabilities();
        let function = device.mode().map(DeviceFunction::of);
        let stale = self.table_stale;
        let awg = match function {
            Ok(DeviceFunction::AWG) if can.generator => {
                Some(device.generator_settings().and_then(|awg| {
                    let tables = stale.then(|| read_arbitrary(device)).transpose()?;
                    Ok((awg, tables))
                }))
            }
            _ => None,
        };
        match device.scope_settings() {
            Ok(settings) => {
                self.unread.scope = false;
                if let Ok(function) = function
                    && has_function(can, &function)
                {
                    self.emit(Event::Function(function, self.applied));
                }
                // The device does not tell when its `Run/Stop` key was
                // pressed: this is where it is seen.
                let halted = settings.state == TriggerState::Stopped;
                self.emit(Event::Settings(settings, self.applied));
                if self.acquiring() {
                    self.set_halted(halted);
                    self.emit(Event::Halted(halted));
                    if let Err(error) = self.lock() {
                        return self.fail(error);
                    }
                }
            }
            // Told once: it is tried again.
            Err(error) if self.unread.scope && !is_gone(&error) => {
                debug!("can not read the device settings: {}", error);
            }
            Err(error) => return self.fail(error),
        }
        // Not to be read in another function.
        self.unread.generator = false;
        match awg {
            // The tables first: who waits for the settings has them then.
            Some(Ok((awg, tables))) => {
                if let Some(tables) = tables {
                    self.table_stale = false;
                    self.emit(Event::Arbitrary(tables, self.applied));
                }
                self.emit(Event::Awg(awg, self.applied));
            }
            Some(Err(error)) if is_gone(&error) => return self.fail(error),
            Some(Err(error)) => {
                debug!("can not read the generator: {}", error);
                self.unread.generator = true;
            }
            None => {}
        }
        self.read_test_signal();
    }

    /// Reads what a device without a generator puts out instead.
    fn read_test_signal(&mut self) {
        if self.has_generator != Some(false) {
            return;
        }
        let Some(device) = self.device.as_mut() else {
            return;
        };
        let read = device.signal().map(|(frequency, duty)| TestSignal {
            frequency_hz: frequency.round() as u32,
            duty: duty.round() as u8,
        });
        self.unread.test_signal = read.is_err();
        match read {
            Ok(read) => self.emit(Event::TestSignal(read, self.applied)),
            Err(error) if is_gone(&error) => self.fail(error),
            Err(error) => debug!("can not read the test signal: {}", error),
        }
    }

    fn read_dmm(&mut self) {
        let Some(device) = self.device.as_mut() else {
            return;
        };
        let read = device.dmm_function().and_then(|function| {
            let reading = device.dmm_reading()?;
            // The device counts each reading once, which is not to be had
            // by asking from time to time. A firmware that does not tell
            // is no reason to show no reading.
            let statistics = match device.dmm_statistics() {
                Ok(statistics) => Some(statistics),
                Err(error) if is_gone(&error) => return Err(error),
                Err(error) => {
                    debug!("can not read the multimeter's statistics: {}", error);
                    None
                }
            };
            Ok((DmmReading::of(DmmMode::of(function), &reading), statistics))
        });
        match read {
            Ok((reading, statistics)) => {
                self.dmm_failing = false;
                self.emit_news(Event::Dmm(reading, statistics, self.applied));
            }
            // Nothing yet, just after the function changed.
            Err(error) if error.code() == Some(NO_DATA) => self.dmm_failing = false,
            Err(error) if is_gone(&error) => self.fail(error),
            Err(error) => {
                debug!("multimeter read failed: {}", error);
                if !self.dmm_failing {
                    self.dmm_failing = true;
                    self.emit(Event::Error(error.to_string()));
                }
            }
        }
    }

    fn disconnect(&mut self) {
        // The device that was connected is among the ports again.
        self.next_look = Instant::now();
        self.dmm = false;
        self.has_generator = None;
        self.readback_pending = false;
        self.unread = Unread::default();
        if self.acquire != AcquireMode::Stop
            && let Err(error) = self.end_acquiring()
        {
            debug!("can not unlock the device: {}", error);
        }
        self.acquire = AcquireMode::Stop;
        self.set_halted(false);
        self.firmware.clear();
        if let Some(mut device) = self.device.take() {
            // Give the device its keys and its screen back. Even if it was
            // not locked from here: an earlier program may have left it so.
            if let Err(error) = device.set_remote(false) {
                debug!("can not unlock the device: {}", error);
            }
            self.locked = false;
        }
    }

    fn apply(&mut self, actions: Vec<Action>) {
        for action in actions {
            let Some(device) = self.device.as_mut() else {
                return;
            };
            match action(device) {
                Ok(()) => {}
                // Not a failure of the device, and it goes on as before:
                // only the generator is something that a device has not.
                Err(error) if error.code() == Some(HARDWARE_MISSING) => {
                    self.emit(Event::FunctionUnavailable(DeviceFunction::AWG));
                }
                Err(error) => {
                    self.fail(error);
                    return;
                }
            }
        }
    }

    /// Reports an error and stops acquiring, leaving the device as `Stop`
    /// does; drops the device if it has gone away.
    fn fail(&mut self, error: InstrumentError) {
        let was_acquiring = self.acquiring();
        let gone = is_gone(&error);
        self.acquire = AcquireMode::Stop;
        self.emit(Event::Error(error.to_string()));
        // The device stays locked until it is told otherwise. An I/O error is taken for an unplugged
        // device, but it may still be there: if it is gone, this fails at
        // once.
        if was_acquiring && let Err(error) = self.end_acquiring() {
            debug!("can not unlock the device: {}", error);
        }
        if gone {
            if let Some(mut device) = self.device.take()
                && self.locked
                && let Err(error) = device.set_remote(false)
            {
                debug!("can not unlock the device: {}", error);
            }
            self.locked = false;
            self.emit(Event::Disconnected);
        } else if was_acquiring {
            self.emit(Event::AcquireStopped);
        }
    }

    /// Shows the capture that the device was asked for ahead, before it is
    /// asked for something else: it would be lost, and the device does not
    /// send it again.
    fn take_coming(&mut self) {
        self.flowing = false;
        if self.device.as_ref().is_some_and(Device::frame_is_coming) {
            self.capture();
        }
    }

    fn capture(&mut self) {
        let Some(device) = self.device.as_mut() else {
            return;
        };

        // The device is left the time it needs between two questions.
        let pause = device.held_pause();
        if let Some(wait) = pause.checked_sub(self.asked_at.elapsed()) {
            thread::sleep(wait);
        }
        let started = Instant::now();
        self.asked_at = started;
        // Asked first, not waited for with the frame, unless one comes
        // after the other: that takes as long as a capture does, half a
        // minute at 1 s/div, and 0.9 s when no trigger comes.
        let (read, skip) = (self.part, self.skip);
        let old = |part: Part| {
            read.is_some_and(|read| !part.is_news(&read)) || skip == Some(part.sequence)
        };
        // The next one is asked for while this one comes then.
        let ahead = self.flowing
            && self.acquire == AcquireMode::Run
            && !self.halted
            && device.captures_quickly();
        let at_once = ahead || device.frame_is_coming();
        let news = if at_once {
            Ok(true)
        } else {
            device.held().map(|held| !old(held))
        };
        let result = news.and_then(|news| {
            if !news {
                return Ok(None);
            }
            // Nothing new: hantek2xx2-fw says so with no error, its
            // earlier versions and OpenOSC with -230. A scope that was
            // stopped at the device gives the capture it holds again.
            let frame = match ahead {
                true => device.frame_and_next(),
                false => device.frame(),
            };
            match frame {
                Ok(frame) => Ok(frame.filter(|frame| !at_once || !old(device.part(frame)))),
                Err(error) if error.code() == Some(NO_DATA) => Ok(None),
                Err(error) => Err(error),
            }
        });
        debug!("reading a frame took {:?}", started.elapsed());
        self.flowing = matches!(result, Ok(Some(_))) && self.capture_at.elapsed() < FLOWING_WITHIN;
        match result {
            Ok(None) => {
                self.tell_waiting();
                thread::sleep(WAIT_DELAY);
            }
            // Nothing of it yet.
            Ok(Some(frame)) if frame.channels.iter().all(|it| it.points.is_empty()) => {
                self.part = Some(device.part(&frame));
                self.tell_waiting();
                thread::sleep(WAIT_DELAY);
            }
            Ok(Some(frame)) => {
                self.part = Some(device.part(&frame));
                let complete = device.is_complete(&frame);
                // Captures come again: it was started at the device. Not
                // after the first, which is the one it was stopped with.
                if self.halted && !self.halt_checked {
                    self.halted_captures += 1;
                    if self.halted_captures > 1 {
                        self.halt_checked = true;
                        self.readback_pending = true;
                    }
                }
                // A single capture is over when it is complete: until then
                // its parts are shown as they come.
                let last = self.acquire == AcquireMode::Single && complete;
                let capture = Event::Capture(Capture {
                    frame,
                    complete,
                    applied: self.applied,
                });
                // The one capture that was asked for is not to be lost.
                if last {
                    self.emit(capture);
                } else {
                    self.emit_news(capture);
                }
                self.told_waiting = false;
                self.capture_at = Instant::now();
                if last {
                    match self.halt() {
                        Ok(()) => self.emit(Event::SingleTaken),
                        Err(error) => self.fail(error),
                    }
                }
            }
            Err(InstrumentError::Scpi(ScpiError::Timeout)) => self.tell_waiting(),
            Err(error) => self.fail(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::ops::Deref;
    use std::sync::Mutex;

    use super::*;
    use crate::simulator::Simulator;
    use hantek2xx2_lib::instrument::Sweep;
    use hantek2xx2_lib::instrument::arbitrary::SAMPLES;

    /// A worker connected to the virtual device of hantek2xx2-fw. The
    /// worker goes first: it leaves the device in order.
    struct Scope {
        handle: DeviceHandle,
        simulator: Simulator,
    }

    impl Deref for Scope {
        type Target = DeviceHandle;

        fn deref(&self) -> &DeviceHandle {
            &self.handle
        }
    }

    /// A worker connected to the virtual device, which has `ch1` at its
    /// channel 1, and what it sent of that. None, for the test to be
    /// skipped, if there is no virtual device to run: see [`Simulator`].
    fn virtual_scope(ch1: &str) -> Option<(Scope, Vec<Event>)> {
        let simulator = Simulator::start(&["--ch1", ch1])?;
        let handle = DeviceHandle::spawn(egui::Context::default());
        let mut events = connect(&handle, &simulator.address);
        // What there is to connect to is told first, and is not of this.
        events.retain(|event| !matches!(event, Event::Found(_)));
        Some((Scope { handle, simulator }, events))
    }

    /// The sine that the channel has where a test does not care.
    const SINE: &str = "sine,1000,2";

    fn connect(handle: &DeviceHandle, address: &str) -> Vec<Event> {
        handle.send(Command::Connect(Target::Network(address.to_owned())));
        events_until(handle, |event| matches!(event, Event::Firmware(_)))
    }

    /// Between a program and the virtual device: what loses a line, as a
    /// serial port may.
    struct Lossy {
        address: String,
        /// The next line with this in it does not get to the device.
        lose: Arc<Mutex<Option<&'static str>>>,
        /// The lines that the program sent.
        sent: Arc<Mutex<Vec<String>>>,
        /// The replies stand still while this is locked.
        replies: Arc<Mutex<()>>,
    }

    impl Lossy {
        /// For one connection to the device at `device`.
        fn to(device: &str) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let lose = Arc::new(Mutex::new(None));
            let sent = Arc::new(Mutex::new(Vec::new()));
            let (device, losing, lines) = (device.to_owned(), lose.clone(), sent.clone());
            let replies = Arc::new(Mutex::new(()));
            let stalled = replies.clone();
            thread::spawn(move || -> io::Result<()> {
                let (program, _) = listener.accept()?;
                let mut to_device = TcpStream::connect(device)?;
                let (mut from_device, mut to_program) =
                    (to_device.try_clone()?, program.try_clone()?);
                thread::spawn(move || -> io::Result<()> {
                    let mut bytes = [0; 512];
                    loop {
                        let n = from_device.read(&mut bytes)?;
                        drop(stalled.lock());
                        if n == 0 {
                            return to_program.shutdown(std::net::Shutdown::Write);
                        }
                        to_program.write_all(&bytes[..n])?;
                    }
                });
                for line in BufReader::new(program).split(b'\n') {
                    let mut line = line?;
                    let text = String::from_utf8_lossy(&line).into_owned();
                    lines.lock().unwrap().push(text);
                    let mut lose = losing.lock().unwrap();
                    if lose.is_some_and(|text| String::from_utf8_lossy(&line).contains(text)) {
                        *lose = None;
                        continue;
                    }
                    line.push(b'\n');
                    to_device.write_all(&line)?;
                }
                to_device.shutdown(std::net::Shutdown::Both)
            });
            Self {
                address,
                lose,
                sent,
                replies,
            }
        }

        /// How many of the lines that the program sent have `text` in
        /// them.
        fn sent(&self, text: &str) -> usize {
            let sent = self.sent.lock().unwrap();
            sent.iter().filter(|line| line.contains(text)).count()
        }

        fn lose(&self, text: &'static str) {
            *self.lose.lock().unwrap() = Some(text);
        }
    }

    /// The events of the worker up to the first that is `last`.
    fn events_until(handle: &DeviceHandle, last: impl Fn(&Event) -> bool) -> Vec<Event> {
        events_within(handle, 5, last)
    }

    fn events_within(
        handle: &DeviceHandle,
        secs: u64,
        last: impl Fn(&Event) -> bool,
    ) -> Vec<Event> {
        let since = Instant::now();
        let mut events = Vec::new();
        while since.elapsed() < Duration::from_secs(secs) {
            for event in handle.poll() {
                let done = last(&event);
                events.push(event);
                if done {
                    return events;
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        let captures = events
            .iter()
            .filter(|event| matches!(event, Event::Capture(_)))
            .count();
        let errors: Vec<&String> = events
            .iter()
            .filter_map(|event| match event {
                Event::Error(message) => Some(message),
                _ => None,
            })
            .collect();
        panic!(
            "the worker did not send what was waited for, but {} events, {captures} captures, \
             errors {errors:?}",
            events.len()
        );
    }

    /// A read that fails on connecting leaves the settings unknown, and
    /// they are read again without being asked for.
    #[test]
    fn settings_read_again() {
        let Some(simulator) = Simulator::start(&[]) else {
            return;
        };
        let lossy = Lossy::to(&simulator.address);
        let handle = DeviceHandle::spawn(egui::Context::default());
        lossy.lose("CHAN1:DISP?");
        handle.send(Command::Connect(Target::Network(lossy.address.clone())));
        let events = events_until(&handle, |event| matches!(event, Event::Connected(..)));
        assert!(matches!(events.last(), Some(Event::Connected(_, None, ..))));
        let events = events_until(&handle, |event| matches!(event, Event::Settings(..)));
        assert!(!events.iter().any(|event| matches!(event, Event::Error(_))));
    }

    /// The same of the generator: nothing comes of it until it is read.
    #[test]
    fn generator_read_again() {
        let Some(simulator) = Simulator::start(&[]) else {
            return;
        };
        let lossy = Lossy::to(&simulator.address);
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &lossy.address);
        lossy.lose("SOUR:FUNC?");
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_mode(Mode::Generator)
        })]));
        let events = events_until(&handle, |event| matches!(event, Event::Awg(..)));
        // The first readback lost it, so a second is needed.
        let readbacks = events
            .iter()
            .filter(|event| matches!(event, Event::Settings(..)))
            .count();
        assert_eq!(readbacks, 2);
    }

    /// A batch of which one fails: the rest is not sent, and what the
    /// device has then is read back, for the window to follow.
    #[test]
    fn settings_read_after_a_failure() {
        let Some(simulator) = Simulator::start(&[]) else {
            return;
        };
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &simulator.address);
        handle.send(Command::Apply(vec![
            Box::new(|device| device.set_time_scale(1e-3)),
            // The slot is empty.
            Box::new(|device| device.load_arbitrary(1)),
            Box::new(|device| device.set_time_scale(2e-3)),
        ]));
        let applied = handle.applies.get();
        let events = events_until(
            &handle,
            |event| matches!(event, Event::Settings(_, at) if *at == applied),
        );
        assert!(events.iter().any(|event| matches!(event, Event::Error(_))));
        let Some(Event::Settings(settings, _)) = events.last() else {
            unreachable!();
        };
        assert!((settings.time_scale - 1e-3).abs() < 1e-9);
    }

    /// What fails is told before the end of what was asked for: who waits
    /// for the end has the error by then.
    #[test]
    fn errors_before_the_end() {
        let Some(simulator) = Simulator::start(&[]) else {
            return;
        };
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &simulator.address);
        // The scope does neither while it is the multimeter.
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_mode(Mode::Multimeter)
        })]));
        handle.send(Command::AutoSet);
        let events = events_until(&handle, |event| matches!(event, Event::AutoSetDone));
        assert!(events.iter().any(|event| matches!(event, Event::Error(_))));
        handle.send(Command::Acquire(AcquireMode::Single));
        let events = events_until(&handle, |event| matches!(event, Event::AcquireStopped));
        assert!(events.iter().any(|event| matches!(event, Event::Error(_))));
    }

    /// The calibration record is read when it is asked for.
    #[test]
    fn calibration_record_read() {
        let Some(simulator) = Simulator::start(&[]) else {
            return;
        };
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &simulator.address);
        handle.send(Command::ReadCalibrationRecord);
        let events = events_until(&handle, |event| {
            matches!(event, Event::CalibrationRecord(_))
        });
        let Some(Event::CalibrationRecord(record)) = events.last() else {
            panic!("no calibration record");
        };
        assert_eq!(
            record.len(),
            hantek2xx2_lib::instrument::CALIBRATION_RECORD_LEN
        );
        assert!(!events.iter().any(|event| matches!(event, Event::Error(_))));
    }

    /// The tables of the arbitrary waveform come with the generator the
    /// first time, and after a change of them only.
    #[test]
    fn arbitrary_read() {
        let Some(simulator) = Simulator::start(&[]) else {
            return;
        };
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &simulator.address);
        let tables = |event: &Event| match event {
            Event::Arbitrary(read, _) => Some(read.clone()),
            _ => None,
        };
        let read_with = |command: Command| {
            handle.send(command);
            let events = events_until(&handle, |event| matches!(event, Event::Awg(..)));
            events.iter().find_map(tables)
        };
        let read = read_with(Command::Apply(vec![Box::new(|device| {
            device.set_mode(Mode::Generator)
        })]))
        .unwrap();
        assert!(read.loaded.is_empty());
        // The slots tell their built-in shapes, and that none is saved.
        assert!(read.slots.iter().all(|table| table.len() == SAMPLES));
        assert_eq!(read.saved, [0; SLOTS]);
        let read = read_with(Command::ApplyTables(vec![Box::new(|device| {
            device.set_arbitrary(&[1, 2, 3])?;
            device.save_arbitrary(3)
        })]))
        .unwrap();
        assert_eq!(read.loaded, [1, 2, 3]);
        assert_eq!(read.slots[2], [1, 2, 3]);
        assert_eq!(read.saved, [0, 0, 3, 0]);
        let other = read_with(Command::Apply(vec![Box::new(|device| {
            device.set_frequency(2000.0)
        })]));
        assert_eq!(other, None);
    }

    #[test]
    fn targets_as_text() {
        let serial = |path: &str| Some(Target::Serial(Some(path.to_owned())));
        let network = |address: &str| Some(Target::Network(address.to_owned()));
        assert_eq!(Target::parse("127.0.0.1:5025"), network("127.0.0.1:5025"));
        assert_eq!(
            Target::parse("scope.local:5025"),
            network("scope.local:5025")
        );
        assert_eq!(Target::parse("[::1]:5025"), network("[::1]:5025"));
        assert_eq!(Target::parse("/dev/ttyACM0"), serial("/dev/ttyACM0"));
        assert_eq!(Target::parse("COM3"), serial("COM3"));
        assert_eq!(
            Target::parse("/dev/serial/by-id/usb:1"),
            serial("/dev/serial/by-id/usb:1")
        );
        assert_eq!(Target::parse("host:port"), serial("host:port"));
        assert_eq!(Target::parse(" "), None);
        assert_eq!(
            Target::parse("serial:CN22040082065948-70"),
            Some(Target::Device("CN22040082065948-70".to_owned()))
        );
        // No address, though a number follows the colon.
        assert_eq!(
            Target::parse("serial:70"),
            Some(Target::Device("70".to_owned()))
        );
        assert_eq!(Target::parse("serial:"), None);
        for text in ["127.0.0.1:5025", "/dev/ttyACM0", "serial:CN1-40"] {
            assert_eq!(Target::parse(text).unwrap().text(), text);
        }
    }

    /// Nothing answers: the window is told, and there is no device.
    #[test]
    fn no_connection_is_an_error() {
        // Nothing listens at this port, which is reserved.
        let address = "127.0.0.1:1";
        let handle = DeviceHandle::spawn(egui::Context::default());
        handle.send(Command::Connect(Target::Network(address.to_owned())));
        let events = events_until(&handle, |event| matches!(event, Event::Error(_)));
        let Some(Event::Error(message)) = events.last() else {
            panic!("no error");
        };
        assert!(message.contains(address));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Connected(..)))
        );
    }

    #[test]
    fn ports_of_targets() {
        let port = |path: &str, number: Option<&str>| PortInfo {
            path: path.to_owned(),
            serial_number: number.map(str::to_owned),
            model: None,
        };
        let ports = [
            port("/dev/ttyACM0", None),
            port("/dev/ttyACM1", Some("CN1-70")),
        ];
        let path = |target: Target| target.port(&ports).map(|port| port.path.as_str());
        assert_eq!(path(Target::Serial(None)), Some("/dev/ttyACM0"));
        assert_eq!(
            path(Target::Device("CN1-70".to_owned())),
            Some("/dev/ttyACM1")
        );
        assert_eq!(path(Target::Device("CN2-70".to_owned())), None);
        assert_eq!(path(Target::Serial(Some("/dev/ttyACM2".to_owned()))), None);
        assert_eq!(path(Target::Network("127.0.0.1:5025".to_owned())), None);
        assert_eq!(
            Target::of_port(&ports[1]),
            Target::Device("CN1-70".to_owned())
        );
        assert_eq!(
            Target::of_port(&ports[0]),
            Target::Serial(Some("/dev/ttyACM0".to_owned()))
        );
    }

    fn acquire(mode: AcquireMode) -> Command {
        Command::Acquire(mode)
    }

    #[test]
    fn connects_to_the_virtual_device() {
        let Some((scope, events)) = virtual_scope(SINE) else {
            return;
        };
        let Event::Connected(name, Some(settings), Some(true), through, _) = &events[0] else {
            panic!("not connected");
        };
        assert_eq!(through, &scope.simulator.address);
        assert_eq!(name, "Virtual 2D72");
        assert!(settings.state != TriggerState::Stopped && settings.channels[0].on);
        assert!(matches!(&events[1], Event::Firmware(version) if !version.is_empty()));
    }

    /// The program of the virtual device ends: that is told at once, while
    /// the device is asked nothing and while it captures.
    #[test]
    fn device_that_ends_is_gone() {
        for mode in [AcquireMode::Stop, AcquireMode::Run] {
            let Some((scope, _)) = virtual_scope(SINE) else {
                return;
            };
            let Scope { handle, simulator } = scope;
            handle.send(acquire(mode));
            if mode == AcquireMode::Run {
                events_until(&handle, |event| matches!(event, Event::Capture(_)));
            }
            drop(simulator);
            let events = events_within(&handle, 2, |event| matches!(event, Event::Disconnected));
            assert!(events.iter().any(|event| matches!(event, Event::Error(_))));
        }
    }

    /// The spectrum of the device, chosen with its keys, is left: the
    /// program makes its own.
    #[test]
    fn leaves_the_spectrum_of_the_device() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        let is = |mode: TimeMode| move |event: &Event| matches!(event, Event::Settings(read, _) if read.time_mode == mode);
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_time_mode(TimeMode::Fft)
        })]));
        events_until(&handle, is(TimeMode::Fft));
        handle.send(acquire(AcquireMode::Run));
        let events = events_until(&handle, is(TimeMode::Main));
        assert!(is(TimeMode::Main)(events.last().unwrap()));
    }

    #[test]
    fn captures_while_it_runs() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        handle.send(acquire(AcquireMode::Run));
        for _ in 0..3 {
            let events = events_until(&handle, |event| matches!(event, Event::Capture(_)));
            let Some(Event::Capture(capture)) = events.last() else {
                unreachable!();
            };
            let [channel] = capture.frame.channels.as_slice() else {
                panic!("not one channel");
            };
            assert_eq!((channel.channel, channel.points.len()), (1, 3072));
            // The sine of channel 1, 1 V at 500 mV/div: two divisions.
            let highest = channel.points.iter().max().unwrap();
            assert!(highest.abs_diff(178) <= 3, "{highest}");
        }
        handle.send(acquire(AcquireMode::Stop));
        // What is changed is read back, and takes effect on the captures.
        let applied = handle.applies() + 1;
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_scale(1, 2.0)
        })]));
        let events = events_until(
            &handle,
            |event| matches!(event, Event::Settings(_, at) if *at == applied),
        );
        let Some(Event::Settings(settings, _)) = events.last() else {
            unreachable!();
        };
        assert_eq!(settings.channels[0].scale, 2.0);
        assert!(settings.state != TriggerState::Stopped);
    }

    /// While captures come quickly each is asked for at once, and none
    /// comes twice, neither when the scope is stopped at the device.
    #[test]
    fn quick_captures_are_asked_for_at_once() {
        let Some(simulator) = Simulator::start(&["--ch1", SINE]) else {
            return;
        };
        let between = Lossy::to(&simulator.address);
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &between.address);
        handle.send(Command::RemoteMode(false));
        handle.send(acquire(AcquireMode::Run));
        let mut sequences = Vec::new();
        let mut take = |captures: usize| {
            for _ in 0..captures {
                let events = events_until(&handle, |event| matches!(event, Event::Capture(_)));
                let Some(Event::Capture(capture)) = events.last() else {
                    unreachable!();
                };
                sequences.push(capture.frame.sequence);
            }
        };
        take(3);
        let (held, frames) = (between.sent("WAV:SEQ?"), between.sent("FRAMe?"));
        take(20);
        let held = between.sent("WAV:SEQ?") - held;
        let frames = between.sent("FRAMe?") - frames;
        // The settings are read once a second, and it begins anew then
        // at the most.
        assert!(frames >= 19 && held < frames / 2, "{held} for {frames}");

        handle.send(Command::Apply(vec![Box::new(|device| device.stop())]));
        let events = events_until(&handle, |event| matches!(event, Event::Halted(true)));
        sequences.extend(events.iter().filter_map(|event| match event {
            Event::Capture(capture) => Some(capture.frame.sequence),
            _ => None,
        }));
        assert!(
            sequences.windows(2).all(|pair| pair[0] < pair[1]),
            "{sequences:?}"
        );
    }

    /// The capture that was asked for ahead is shown before a command is
    /// done, and what the command reads is its own reply.
    #[test]
    fn commands_lose_no_captures() {
        let Some(simulator) = Simulator::start(&["--ch1", SINE, "--ch2", "dc,1"]) else {
            return;
        };
        let between = Lossy::to(&simulator.address);
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &between.address);
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_channel_on(2, true)
        })]));
        handle.send(acquire(AcquireMode::Run));
        let mut captures = Vec::new();
        for round in 0..8 {
            let scale = if round % 2 == 0 { 1.0 } else { 2.0 };
            let mut more = 0;
            while more < 4 {
                let events = events_until(&handle, |event| matches!(event, Event::Capture(_)));
                captures.extend(events);
                more += 1;
            }
            let applied = handle.applies() + 1;
            handle.send(Command::Apply(vec![Box::new(move |device| {
                device.set_scale(1, scale)
            })]));
            let events = events_until(
                &handle,
                |event| matches!(event, Event::Settings(_, at) if *at == applied),
            );
            let Some(Event::Settings(settings, _)) = events.last() else {
                unreachable!();
            };
            assert_eq!(settings.channels[0].scale, scale);
            captures.extend(events);
        }
        handle.send(acquire(AcquireMode::Stop));
        handle.send(Command::Sync);
        captures.extend(events_until(&handle, |event| {
            matches!(event, Event::Settings(..))
        }));
        assert!(!captures.iter().any(|it| matches!(it, Event::Error(_))));
        let sequences: Vec<u32> = captures
            .iter()
            .filter_map(|event| match event {
                Event::Capture(capture) => {
                    let channels = &capture.frame.channels;
                    assert!(channels.iter().all(|it| it.points.len() == 3072));
                    Some(capture.frame.sequence)
                }
                _ => None,
            })
            .collect();
        assert!(sequences.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(sequences.len(), between.sent("FRAMe?"));
    }

    /// The network stands still, for less and for longer than a capture is
    /// waited for: captures go on after. What comes late, of the capture
    /// that was asked for ahead too, is no reply to what is asked then.
    #[test]
    fn captures_go_on_after_the_network_stood_still() {
        let Some(simulator) = Simulator::start(&["--ch1", SINE]) else {
            return;
        };
        let between = Lossy::to(&simulator.address);
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &between.address);
        handle.send(acquire(AcquireMode::Run));
        let mut last = 0;
        for stall in [1, 4] {
            for _ in 0..10 {
                let events = events_within(&handle, 8, |it| matches!(it, Event::Capture(_)));
                assert!(!events.iter().any(|it| matches!(it, Event::Error(_))));
                let Some(Event::Capture(capture)) = events.last() else {
                    unreachable!();
                };
                assert!(capture.frame.sequence > last);
                last = capture.frame.sequence;
            }
            let still = between.replies.lock().unwrap();
            thread::sleep(Duration::from_secs(stall));
            drop(still);
        }
        for _ in 0..10 {
            let events = events_within(&handle, 8, |it| matches!(it, Event::Capture(_)));
            assert!(!events.iter().any(|it| matches!(it, Event::Error(_))));
        }
    }

    /// When the trigger goes away the device is asked first again: it
    /// would not take a change of a setting for 0.9 s each time.
    #[test]
    fn lost_trigger_does_not_hold_up_the_settings() {
        let Some(simulator) = Simulator::start(&["--ch1", SINE]) else {
            return;
        };
        let between = Lossy::to(&simulator.address);
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &between.address);
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_sweep(Sweep::Normal)
        })]));
        handle.send(acquire(AcquireMode::Run));
        for _ in 0..5 {
            events_until(&handle, |event| matches!(event, Event::Capture(_)));
        }
        // Above the sine, 1 V high.
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_trigger_level(1.8)
        })]));
        events_until(&handle, |event| matches!(event, Event::Waiting));
        let frames = between.sent("FRAMe?");
        for _ in 0..5 {
            let applied = handle.applies() + 1;
            let since = Instant::now();
            handle.send(Command::Apply(vec![Box::new(|device| {
                device.set_scale(1, 0.5)
            })]));
            events_until(
                &handle,
                |event| matches!(event, Event::Settings(_, at) if *at == applied),
            );
            assert!(since.elapsed() < Duration::from_millis(500));
        }
        assert!(between.sent("FRAMe?") - frames <= 1);
        // And captures come again with it.
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_trigger_level(0.0)
        })]));
        for _ in 0..5 {
            events_until(&handle, |event| matches!(event, Event::Capture(_)));
        }
    }

    /// While it captures the device is asked for its settings only when
    /// they were changed from here: its keys are locked.
    #[test]
    fn settings_are_not_asked_for_while_it_runs() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        handle.send(acquire(AcquireMode::Run));
        let since = Instant::now();
        let (mut captures, mut settings) = (0, 0);
        // Longer than the settings were asked for apart.
        while since.elapsed() < IDLE_POLL * 3 / 2 {
            for event in handle.poll() {
                match event {
                    Event::Capture(_) => captures += 1,
                    Event::Settings(..) => settings += 1,
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert!(captures > 0);
        assert_eq!(settings, 0);

        let applied = handle.applies() + 1;
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_scale(1, 2.0)
        })]));
        let events = events_until(
            &handle,
            |event| matches!(event, Event::Settings(_, at) if *at == applied),
        );
        let Some(Event::Settings(settings, _)) = events.last() else {
            unreachable!();
        };
        assert_eq!(settings.channels[0].scale, 2.0);
    }

    /// Whether the device is in its remote mode, asked through the worker:
    /// the device serves one connection.
    fn in_remote_mode(handle: &DeviceHandle) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        handle.send(Command::Apply(vec![Box::new(move |device| {
            let _ = tx.send(device.remote()?);
            Ok(())
        })]));
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    /// Without the remote mode the device is left as it is while it
    /// captures, and is asked for what its keys may have changed.
    #[test]
    fn captures_without_the_remote_mode() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        handle.send(Command::RemoteMode(false));
        handle.send(acquire(AcquireMode::Run));
        let since = Instant::now();
        let (mut captures, mut settings) = (0, 0);
        while since.elapsed() < IDLE_POLL * 5 / 2 {
            for event in handle.poll() {
                match event {
                    Event::Capture(_) => captures += 1,
                    Event::Settings(..) => settings += 1,
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert!(captures > 0);
        assert!(settings > 0);
        assert!(!in_remote_mode(&handle));

        // It takes effect while it captures, either way.
        handle.send(Command::RemoteMode(true));
        assert!(in_remote_mode(&handle));
        handle.send(Command::RemoteMode(false));
        assert!(!in_remote_mode(&handle));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));

        // And is kept for the next time.
        handle.send(acquire(AcquireMode::Stop));
        handle.send(acquire(AcquireMode::Run));
        assert!(!in_remote_mode(&handle));
        handle.send(acquire(AcquireMode::Stop));
        handle.send(Command::RemoteMode(true));
        assert!(!in_remote_mode(&handle));
        handle.send(acquire(AcquireMode::Run));
        assert!(in_remote_mode(&handle));
    }

    /// Without the remote mode the `Run/Stop` key of the device works
    /// while it captures: the window is told that the scope was stopped,
    /// and that it runs again, started there or from here.
    #[test]
    fn tells_that_the_scope_was_stopped_at_the_device() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        let halted = |handle: &DeviceHandle, halted: bool| {
            events_until(
                handle,
                |event| matches!(event, Event::Halted(it) if *it == halted),
            );
        };
        handle.send(Command::RemoteMode(false));
        handle.send(acquire(AcquireMode::Run));
        halted(&handle, false);

        // As the key does it.
        handle.send(Command::Apply(vec![Box::new(|device| device.stop())]));
        halted(&handle, true);
        handle.send(Command::Apply(vec![Box::new(|device| device.run())]));
        halted(&handle, false);
        events_until(&handle, |event| matches!(event, Event::Capture(_)));

        // Run asked for again starts it.
        handle.send(Command::Apply(vec![Box::new(|device| device.stop())]));
        halted(&handle, true);
        handle.send(acquire(AcquireMode::Run));
        halted(&handle, false);
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
    }

    /// Following a device leaves a stopped scope stopped and with its
    /// keys, and captures once it is started there, locked then.
    #[test]
    fn follows_a_stopped_scope() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        handle.send(Command::Apply(vec![Box::new(|device| device.stop())]));
        handle.send(Command::Follow);
        events_until(&handle, |event| matches!(event, Event::Halted(true)));
        assert!(!in_remote_mode(&handle));
        let (tx, rx) = std::sync::mpsc::channel();
        handle.send(Command::Apply(vec![Box::new(move |device| {
            let _ = tx.send(device.scope_settings()?.state);
            Ok(())
        })]));
        let state = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(state, TriggerState::Stopped);

        handle.send(Command::Apply(vec![Box::new(|device| device.run())]));
        events_until(&handle, |event| matches!(event, Event::Halted(false)));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
        assert!(in_remote_mode(&handle));
    }

    /// And captures at once from one that runs.
    #[test]
    fn follows_a_running_scope() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        handle.send(Command::Follow);
        let events = events_until(&handle, |event| matches!(event, Event::Capture(_)));
        let told = |event: &Event| matches!(event, Event::Halted(false));
        assert!(events.iter().any(told));
        assert!(in_remote_mode(&handle));
    }

    /// `Stop` of the window stops the scope and gives the device its keys
    /// back; `Run` starts it, and so does the device.
    #[test]
    fn stops_the_scope() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        let state = |handle: &DeviceHandle| {
            let (tx, rx) = std::sync::mpsc::channel();
            handle.send(Command::Apply(vec![Box::new(move |device| {
                let _ = tx.send(device.scope_settings()?.state);
                Ok(())
            })]));
            rx.recv_timeout(Duration::from_secs(5)).unwrap()
        };
        handle.send(acquire(AcquireMode::Run));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
        assert!(in_remote_mode(&handle));

        handle.send(Command::Halt);
        events_until(&handle, |event| matches!(event, Event::Halted(true)));
        assert_eq!(state(&handle), TriggerState::Stopped);
        assert!(!in_remote_mode(&handle));

        handle.send(acquire(AcquireMode::Run));
        events_until(&handle, |event| matches!(event, Event::Halted(false)));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
        assert!(state(&handle) != TriggerState::Stopped);
        assert!(in_remote_mode(&handle));

        handle.send(Command::Halt);
        events_until(&handle, |event| matches!(event, Event::Halted(true)));
        handle.send(Command::Apply(vec![Box::new(|device| device.run())]));
        events_until(&handle, |event| matches!(event, Event::Halted(false)));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
        assert!(in_remote_mode(&handle));
    }

    /// The remote mode turned on while the scope is stopped at the device
    /// leaves it its keys.
    #[test]
    fn does_not_lock_a_stopped_scope() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        handle.send(Command::RemoteMode(false));
        handle.send(acquire(AcquireMode::Run));
        handle.send(Command::Apply(vec![Box::new(|device| device.stop())]));
        events_until(&handle, |event| matches!(event, Event::Halted(true)));
        handle.send(Command::RemoteMode(true));
        assert!(!in_remote_mode(&handle));
        // `Run` asked for again starts and locks it.
        handle.send(acquire(AcquireMode::Run));
        events_until(&handle, |event| matches!(event, Event::Halted(false)));
        assert!(in_remote_mode(&handle));
    }

    #[test]
    fn slow_capture_comes_in_parts() {
        let Some((handle, _)) = virtual_scope("sine,2,2") else {
            return;
        };
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_time_scale(0.1)
        })]));
        handle.send(acquire(AcquireMode::Single));
        let events = events_within(&handle, 15, |event| matches!(event, Event::SingleTaken));
        let points: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Capture(capture) => Some(capture.frame.channels[0].points.len()),
                _ => None,
            })
            .collect();
        // Parts of it, each longer than the one before, then all of it.
        assert!(points.len() > 2, "{points:?}");
        assert!(
            points.windows(2).all(|pair| pair[0] <= pair[1]),
            "{points:?}"
        );
        assert!(points[0] < 3072 && points.ends_with(&[3072]), "{points:?}");
    }

    /// The device copies a channel to tell how much of a slow capture
    /// there is: it is asked a few times for each part, not without a
    /// pause.
    #[test]
    fn slow_capture_is_asked_for_with_pauses() {
        let Some(simulator) = Simulator::start(&["--ch1", "dc,1"]) else {
            return;
        };
        let between = Lossy::to(&simulator.address);
        let handle = DeviceHandle::spawn(egui::Context::default());
        connect(&handle, &between.address);
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_time_scale(0.1)?;
            device.set_time_mode(TimeMode::Roll)
        })]));
        handle.send(acquire(AcquireMode::Run));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
        let (since, asked) = (Instant::now(), between.sent("WAV:PRE?"));
        let mut parts = 0;
        while since.elapsed() < Duration::from_secs(2) {
            let captures = handle
                .poll()
                .filter(|event| matches!(event, Event::Capture(_)));
            parts += captures.count();
            thread::sleep(Duration::from_millis(2));
        }
        let asked = between.sent("WAV:PRE?") - asked;
        // Four parts a second, and no more than 20 questions.
        assert!(parts >= 4, "{parts} parts");
        assert!(asked <= 45, "asked {asked} times for {parts} parts");
    }

    /// A slow capture that the scope was taking when a single one was
    /// asked for is not it: the one that begins after is.
    #[test]
    fn single_capture_begins_after_it_was_asked_for() {
        let Some((handle, _)) = virtual_scope("dc,1") else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        handle.send(Command::Apply(vec![Box::new(move |device| {
            device.set_time_scale(0.1)?;
            // Until it takes one at this time base, and has some of it.
            loop {
                let held = device.held()?;
                if held
                    .points
                    .is_some_and(|points| (500..2000).contains(&points))
                {
                    let _ = tx.send(held.sequence);
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(50));
            }
        })]));
        let before = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        handle.send(acquire(AcquireMode::Single));
        let events = events_within(&handle, 15, |event| matches!(event, Event::SingleTaken));
        let captures: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Capture(capture) => Some(capture.frame.sequence),
                _ => None,
            })
            .collect();
        assert!(!captures.is_empty());
        assert!(captures.iter().all(|&it| it != before), "{captures:?}");
    }

    #[test]
    fn single_capture_ends() {
        let Some((handle, _)) = virtual_scope("off") else {
            return;
        };
        handle.send(acquire(AcquireMode::Single));
        let events = events_until(&handle, |event| matches!(event, Event::SingleTaken));
        let captures: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Capture(capture) => Some(capture),
                _ => None,
            })
            .collect();
        assert_eq!(captures.len(), 1);
        // Nothing on the channel but noise.
        assert!(
            captures[0].frame.channels[0]
                .points
                .iter()
                .all(|it| it.abs_diff(128) <= 3)
        );
        // The scope is stopped after the one capture, with its keys.
        handle.send(Command::Sync);
        let events = events_until(&handle, |event| matches!(event, Event::Settings(..)));
        let Some(Event::Settings(settings, _)) = events.last() else {
            unreachable!();
        };
        assert_eq!(settings.state, TriggerState::Stopped);
        assert!(!in_remote_mode(&handle));
        // It is followed: started, it is captured from.
        handle.send(Command::Apply(vec![Box::new(|device| device.run())]));
        events_until(&handle, |event| matches!(event, Event::Halted(false)));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
    }

    #[test]
    fn starts_a_stopped_scope() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        let applied = handle.applies() + 1;
        handle.send(Command::Apply(vec![Box::new(|device| device.stop())]));
        let events = events_until(
            &handle,
            |event| matches!(event, Event::Settings(_, at) if *at == applied),
        );
        let Some(Event::Settings(settings, _)) = events.last() else {
            unreachable!();
        };
        assert_eq!(settings.state, TriggerState::Stopped);
        // It has no captures to send unless it is started.
        handle.send(acquire(AcquireMode::Run));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
        // And it is left running when the captures end.
        handle.send(acquire(AcquireMode::Stop));
        handle.send(Command::Sync);
        let events = events_until(&handle, |event| matches!(event, Event::Settings(..)));
        let Some(Event::Settings(settings, _)) = events.last() else {
            unreachable!();
        };
        assert!(settings.state != TriggerState::Stopped);
    }

    #[test]
    fn reads_the_multimeter() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        // From a scope that runs, as the window does it: the function
        // first, then the end of the captures.
        handle.send(acquire(AcquireMode::Run));
        events_until(&handle, |event| matches!(event, Event::Capture(_)));
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_mode(Mode::Multimeter)
        })]));
        handle.send(acquire(AcquireMode::Stop));
        handle.send(Command::Dmm(true));
        let events = events_until(&handle, |event| matches!(event, Event::Dmm(..)));
        assert!(!events.iter().any(|event| matches!(event, Event::Error(_))));
        let Some(Event::Dmm(reading, _, _)) = events.last() else {
            unreachable!();
        };
        assert_eq!(reading.to_string(), "1.500 V DC");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, Event::Function(DeviceFunction::DMM, _)))
        );
    }

    /// The statistics are those of the device: a reading that was read
    /// more than once counts once, and one that is held not at all.
    #[test]
    fn statistics_of_the_multimeter() {
        let Some((handle, _)) = virtual_scope(SINE) else {
            return;
        };
        handle.send(Command::Apply(vec![Box::new(|device| {
            device.set_mode(Mode::Multimeter)
        })]));
        handle.send(Command::Dmm(true));
        // The next reading after all that was sent.
        let next = || {
            let events = events_until(
                &handle,
                |event| matches!(event, Event::Dmm(_, _, applied) if handle.is_current(*applied)),
            );
            let Some(Event::Dmm(reading, Some(statistics), _)) = events.into_iter().last() else {
                panic!("no statistics");
            };
            (reading, statistics)
        };
        let (_, first) = next();
        let (_, mut last) = next();
        for _ in 0..8 {
            last = next().1;
        }
        // Nine polls, at five a second, of three readings a second.
        let came = last.sequence.wrapping_sub(first.sequence);
        assert!((1..9).contains(&came), "{came}");
        assert_eq!(last.count - first.count, came);

        handle.send(Command::Apply(vec![Box::new(|d| d.set_dmm_hold(true))]));
        let (reading, held) = next();
        assert!(reading.hold);
        for _ in 0..3 {
            assert_eq!(next().1, held);
        }
        handle.send(Command::Apply(vec![
            Box::new(|d| d.set_dmm_hold(false)),
            Box::new(|d| d.set_dmm_relative(true)),
        ]));
        let (reading, anew) = next();
        assert!(reading.relative && !reading.hold);
        assert!(anew.count < held.count);
    }
}
