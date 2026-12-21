//! `Instrument` against OpenOSC: its firmware, run on a PC by
//! `tools/firmware-emulator` of <https://github.com/smokkelaar/OpenOSC-Android>.
//!
//! Skipped unless `OPENOSC_EMULATOR` names the program that its `build.sh`
//! makes, with its whole path:
//!
//!     OPENOSC_EMULATOR=/path/to/openosc-emulator cargo test -p hantek2xx2_lib --test openosc

use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use hantek2xx2_lib::instrument::{
    Coupling, DmmFunction, DmmReading, Firmware, Instrument, InstrumentError, Mode, Slope, Sweep,
    TimeMode, TriggerState,
};
use hantek2xx2_lib::scpi::{Frame, ScpiError};
use hantek2xx2_lib::tcp::TcpPort;

/// The emulator, until it is dropped.
struct Emulator {
    child: Child,
    address: String,
}

impl Emulator {
    /// With a sine of 1 kHz and 1 V amplitude on channel 1 and a square of
    /// 1 kHz on channel 2. None if there is no emulator to run.
    fn start() -> Option<Self> {
        let Some(program) = std::env::var_os("OPENOSC_EMULATOR") else {
            eprintln!("skipped: OPENOSC_EMULATOR is not set");
            return None;
        };
        // Each test has an emulator of its own, at a port of its own: two
        // that ask the system for a free one can be given the same. Below
        // those that the system gives to connections.
        static NEXT: AtomicU16 = AtomicU16::new(0);
        let base = 20_000 + (std::process::id() % 600) as u16 * 20;
        let port = loop {
            let port = base + NEXT.fetch_add(1, Ordering::Relaxed);
            if TcpListener::bind(("127.0.0.1", port)).is_ok() {
                break port;
            }
        };
        let child = Command::new(program)
            .args(["--bind", "127.0.0.1", "--control-port", "0"])
            .args(["--storage", "none", "--port", &port.to_string()])
            .args(["--ch1", "SINE 1000 1 0", "--ch2", "SQUARE 1000 1 0"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("OPENOSC_EMULATOR is to be the emulator");
        Some(Self {
            child,
            address: format!("127.0.0.1:{port}"),
        })
    }

    fn connect(&self) -> Instrument<TcpPort> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match Instrument::connect(&self.address) {
                Ok(scope) => return scope,
                Err(error) if Instant::now() > deadline => panic!("{error}"),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

impl Drop for Emulator {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 + b.abs() * 1e-3
}

/// The first frame of which `what` is true: the one after a setting
/// changed may be of before.
fn frame_of(scope: &mut Instrument<TcpPort>, what: impl Fn(&Frame) -> bool) -> Frame {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let frame = scope.frame().unwrap().unwrap();
        if what(&frame) {
            return frame;
        }
        assert!(Instant::now() < deadline, "no such frame");
    }
}

/// The time that a frame covers, from its first point to its end.
fn span(frame: &Frame) -> (f64, f64) {
    let preamble = &frame.channels[0].preamble;
    let begins = preamble.x_origin;
    (
        begins,
        begins + preamble.points as f64 * preamble.x_increment,
    )
}

#[test]
fn tells_what_it_is() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    let identity = scope.identity().clone();
    assert_eq!(identity.family, Firmware::OpenOsc);
    assert!(identity.model.starts_with("ZT70"), "{identity:?}");
    assert!(identity.generator && identity.serial_number.is_some());
    assert_eq!(scope.capabilities().time_divisions, 10.0);
    assert!(scope.errors().unwrap().is_empty());
}

#[test]
fn takes_all_that_the_capabilities_name() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    let can = scope.capabilities();
    for &probe in can.probes {
        scope.set_probe(1, probe).unwrap();
        assert_eq!(scope.scope_settings().unwrap().channels[0].probe, probe);
    }
    scope.set_probe(1, 1).unwrap();
    for &scale in can.scales {
        scope.set_scale(1, scale).unwrap();
        let set = scope.scope_settings().unwrap().channels[0].scale;
        assert!(close(set, scale), "{scale} V/div: {set}");
        for divisions in [-4.0, 4.0, 0.0] {
            scope.set_offset(1, divisions * scale).unwrap();
            let set = scope.scope_settings().unwrap().channels[0].offset;
            assert!((set / scale - divisions).abs() < 1e-3, "{set} V");
            scope
                .set_trigger_level((-divisions - divisions) * scale)
                .unwrap();
            scope.set_trigger_level(-divisions * scale).unwrap();
        }
    }
    for &seconds in can.time_scales {
        scope.set_time_scale(seconds).unwrap();
        let set = scope.scope_settings().unwrap().time_scale;
        assert!(close(set, seconds), "{seconds} s/div: {set}");
        // Up to both ends, as a program works them out.
        for divisions in [-can.time_offset_divisions, can.time_offset_divisions, 0.0] {
            let nanoseconds = (seconds * 1e9).round();
            scope
                .set_time_offset(divisions * (nanoseconds * 1e-9))
                .unwrap();
            let set = scope.scope_settings().unwrap().time_offset;
            assert!((set / seconds - divisions).abs() < 1e-3, "{set} s");
        }
    }
    for &coupling in can.couplings {
        scope.set_coupling(1, coupling).unwrap();
        let set = scope.scope_settings().unwrap().channels[0].coupling;
        assert_eq!(set, coupling);
    }
    for &slope in can.slopes {
        scope.set_trigger_slope(slope).unwrap();
        assert_eq!(scope.scope_settings().unwrap().trigger.slope, slope);
    }
    // What it has not it refuses, and the connection goes on.
    for refused in [
        scope.set_coupling(1, Coupling::Ground),
        scope.set_trigger_slope(Slope::Either),
        scope.set_bandwidth_limit(1, true),
        scope.set_time_mode(TimeMode::Xy),
        scope.set_scale(1, 0.01),
    ] {
        assert!(
            matches!(refused, Err(InstrumentError::Scpi(ScpiError::Device(_)))),
            "{refused:?}"
        );
    }
    assert!(scope.errors().unwrap().is_empty());
}

#[test]
fn reads_what_it_sets() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    scope.set_channel_on(2, true).unwrap();
    scope.set_probe(2, 10).unwrap();
    scope.set_scale(2, 5.0).unwrap();
    scope.set_offset(2, -10.0).unwrap();
    scope.set_time_scale(2e-4).unwrap();
    scope.set_time_offset(4e-4).unwrap();
    scope.set_trigger_source(2).unwrap();
    scope.set_trigger_level(2.5).unwrap();
    scope.set_sweep(Sweep::Normal).unwrap();
    let set = scope.scope_settings().unwrap();
    let second = set.channels[1];
    assert!(second.on && second.probe == 10);
    assert!(close(second.scale, 5.0) && close(second.offset, -10.0));
    assert!(close(set.time_scale, 2e-4) && close(set.time_offset, 4e-4));
    assert_eq!((set.trigger.source, set.trigger.sweep), (2, Sweep::Normal));
    assert!((set.trigger.level - 2.5).abs() < 0.2, "{set:?}");
}

#[test]
fn frames_of_the_screen() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    scope.set_channel_on(2, true).unwrap();
    scope.set_scale(1, 0.5).unwrap();
    scope.set_trigger_source(1).unwrap();
    scope.set_trigger_level(0.0).unwrap();
    for (seconds, offset) in [
        (1e-3, 0.0),
        (1e-3, 2e-3),
        (1e-4, -3e-4),
        (1e-5, 0.0),
        (1e-6, 4e-6),
    ] {
        scope.set_time_scale(seconds).unwrap();
        scope.set_time_offset(offset).unwrap();
        let (left, right) = (offset - 5.0 * seconds, offset + 5.0 * seconds);
        let frame = frame_of(&mut scope, |frame| {
            let (begins, ends) = span(frame);
            let near = 0.05 * seconds;
            begins <= left + near && ends >= right - near && ends - begins < 25.0 * seconds
        });
        assert_eq!(frame.channels.len(), 2);
        for channel in &frame.channels {
            let sent = channel.points.len() + channel.highs.len();
            assert!((100..=4096).contains(&sent), "{sent} at {seconds} s/div");
            assert!(channel.highs.is_empty() || channel.highs.len() == channel.points.len());
            assert!(
                channel
                    .points
                    .iter()
                    .zip(&channel.highs)
                    .all(|(l, h)| l <= h)
            );
        }
    }
}

#[test]
fn volts_and_trigger_of_a_frame() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    scope.set_scale(1, 0.5).unwrap();
    scope.set_trigger_source(1).unwrap();
    scope.set_trigger_slope(Slope::Rising).unwrap();
    scope.set_trigger_level(0.0).unwrap();
    scope.set_time_scale(1e-3).unwrap();
    scope.set_time_offset(0.0).unwrap();
    let frame = frame_of(&mut scope, |frame| !frame.channels[0].highs.is_empty());
    let channel = &frame.channels[0];
    let volts =
        |points: &[u8]| -> Vec<f64> { points.iter().map(|&p| channel.preamble.volts(p)).collect() };
    let (lows, highs) = (volts(&channel.points), volts(&channel.highs));
    let low = lows.iter().copied().fold(f64::MAX, f64::min);
    let high = highs.iter().copied().fold(f64::MIN, f64::max);
    assert!((low + 1.0).abs() < 0.1, "{low} V");
    assert!((high - 1.0).abs() < 0.1, "{high} V");
    // The sine rises through 0 V at the trigger: a quarter of a period
    // after it is the top.
    let at = |seconds: f64| {
        let index = (seconds - channel.preamble.x_origin) / channel.preamble.x_increment;
        highs[index.round() as usize]
    };
    assert!(at(2.5e-4) > 0.9, "{} V", at(2.5e-4));
    assert!(at(-2.5e-4) < -0.8, "{} V", at(-2.5e-4));
}

#[test]
fn each_frame_is_another_capture() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    scope.run().unwrap();
    let mut last = scope.frame().unwrap().unwrap().sequence;
    for _ in 0..5 {
        let next = scope.frame().unwrap().unwrap().sequence;
        assert_ne!(next, last);
        last = next;
    }
    // The number goes on without a frame being read.
    let first = scope.held().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_ne!(scope.held().unwrap(), first);
    // Stopped, the capture is held.
    scope.stop().unwrap();
    let held = scope.frame().unwrap().unwrap();
    assert_eq!(scope.frame().unwrap().unwrap(), held);
    assert_eq!(scope.trigger_state().unwrap(), TriggerState::Stopped);
    scope.run().unwrap();
    frame_of(&mut scope, |frame| frame.sequence != held.sequence);
}

#[test]
fn no_trigger_is_no_frame() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    scope.set_scale(1, 1.0).unwrap();
    scope.set_trigger_source(1).unwrap();
    scope.set_trigger_level(3.0).unwrap();
    scope.set_sweep(Sweep::Normal).unwrap();
    let refused = (0..3).find_map(|_| scope.frame().err());
    assert_eq!(refused.and_then(|error| error.code()), Some(-230));
    scope.set_trigger_level(0.0).unwrap();
    scope.frame().unwrap().unwrap();
}

#[test]
fn rolls() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    scope.set_time_mode(TimeMode::Roll).unwrap();
    assert_eq!(scope.scope_settings().unwrap().time_mode, TimeMode::Main);
    scope.set_time_scale(0.2).unwrap();
    assert_eq!(scope.scope_settings().unwrap().time_mode, TimeMode::Roll);
    std::thread::sleep(Duration::from_secs(1));
    let frame = scope.frame().unwrap().unwrap();
    let (begins, ends) = span(&frame);
    assert!(ends.abs() < 1e-9 && begins < -0.3, "{begins} to {ends}");
    // Two seconds are the screen.
    assert!(!scope.is_complete(&frame));
    std::thread::sleep(Duration::from_secs(1));
    assert!(span(&scope.frame().unwrap().unwrap()).0 < begins);
    std::thread::sleep(Duration::from_millis(500));
    let frame = scope.frame().unwrap().unwrap();
    assert!(scope.is_complete(&frame));
    scope.set_time_mode(TimeMode::Main).unwrap();
    assert_eq!(scope.scope_settings().unwrap().time_mode, TimeMode::Main);
}

#[test]
fn another_mode_keeps_the_connection() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut scope = emulator.connect();
    assert!(!scope.parallel().unwrap());
    scope.set_mode(Mode::Multimeter).unwrap();
    assert_eq!(scope.mode().unwrap(), Mode::Multimeter);
    scope.set_mode(Mode::Scope).unwrap();
    assert_eq!(scope.mode().unwrap(), Mode::Scope);
    scope.frame().unwrap().unwrap();
    // The remote mode is not for a program to change there.
    scope.set_remote(true).unwrap();
    assert!(!scope.remote().unwrap());
}

/// The reading of the multimeter, once there is one of `function`: there
/// is none before the meter has sent its first.
fn reading_of(meter: &mut Instrument<TcpPort>, function: DmmFunction) -> DmmReading {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match meter.dmm_function() {
            Ok(now) if now == function => return meter.dmm_reading().unwrap(),
            Ok(_) => {}
            Err(error) if error.code() == Some(-230) => {}
            Err(error) => panic!("{error}"),
        }
        assert!(Instant::now() < deadline, "no reading of {function:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Waits up to 5 s for `what` to be true.
fn eventually(meter: &mut Instrument<TcpPort>, what: impl Fn(&mut Instrument<TcpPort>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !what(meter) {
        assert!(Instant::now() < deadline, "not in time");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The emulator measures 5.0123 V DC, 4712 ohm and 1 uF, with a noise of
/// 2e-4 of the value.
#[test]
fn multimeter() {
    let Some(emulator) = Emulator::start() else {
        return;
    };
    let mut meter = emulator.connect();
    assert!(meter.capabilities().multimeter);
    meter.set_mode(Mode::Multimeter).unwrap();

    let volts = reading_of(&mut meter, DmmFunction::DcVolts);
    assert!((volts.value().unwrap() - 5.0123).abs() < 3e-3, "{volts:?}");
    // The ZT703S counts to 25000, the ZT706S to 66000.
    let decimals = if meter.identity().model == "ZT706S" {
        4
    } else {
        3
    };
    assert_eq!(
        (volts.decimals, volts.places, volts.unit.as_str()),
        (decimals, 5, "V")
    );
    assert!(volts.has("DC") && volts.has("AUTO"));
    assert!((meter.dmm_value().unwrap().unwrap() - 5.0123).abs() < 3e-3);

    // A function is set when the meter shows it.
    meter.set_dmm_function(DmmFunction::Resistance).unwrap();
    assert_eq!(meter.dmm_function().unwrap(), DmmFunction::Resistance);
    let ohms = reading_of(&mut meter, DmmFunction::Resistance);
    assert!((ohms.value().unwrap() - 4712.0).abs() < 3.0, "{ohms:?}");
    assert_eq!((ohms.prefix, ohms.unit.as_str()), (3, "Ohm"));
    meter.set_dmm_function(DmmFunction::Capacitance).unwrap();
    let farads = reading_of(&mut meter, DmmFunction::Capacitance);
    // In the range of nF or of uF: the meter finds its range.
    assert!((farads.value().unwrap() - 1e-6).abs() < 1e-8, "{farads:?}");
    assert_eq!(farads.unit, "F");
    // `FUNC?` tells mV AC as V AC: the function is not asked so.
    meter.set_dmm_function(DmmFunction::AcMillivolts).unwrap();
    assert_eq!(meter.dmm_function().unwrap(), DmmFunction::AcMillivolts);
    // The temperature is chosen at the device.
    assert_eq!(
        meter
            .set_dmm_function(DmmFunction::Temperature)
            .unwrap_err()
            .code(),
        Some(-221)
    );

    meter.set_dmm_function(DmmFunction::DcVolts).unwrap();
    reading_of(&mut meter, DmmFunction::DcVolts);
    // The meter tells hold and relative with its next reading.
    meter.set_dmm_hold(true).unwrap();
    eventually(&mut meter, |meter| meter.dmm_hold().unwrap());
    assert!(meter.dmm_reading().unwrap().has("HOLD"));
    // The readings go on, and are not counted.
    let held = meter.dmm_statistics().unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let later = meter.dmm_statistics().unwrap();
    assert!(later.sequence > held.sequence);
    assert_eq!(later.count, held.count);
    meter.set_dmm_hold(false).unwrap();
    eventually(&mut meter, |meter| !meter.dmm_hold().unwrap());

    meter.set_dmm_relative(true).unwrap();
    eventually(&mut meter, |meter| meter.dmm_relative().unwrap());
    eventually(&mut meter, |meter| meter.dmm_reading().unwrap().has("REL"));
    let relative = meter.dmm_reading().unwrap();
    assert!(relative.value().unwrap().abs() < 3e-3, "{relative:?}");
    meter.set_dmm_relative(false).unwrap();
    eventually(&mut meter, |meter| !meter.dmm_relative().unwrap());

    meter.reset_dmm_statistics().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let statistics = loop {
        let statistics = meter.dmm_statistics().unwrap();
        if statistics.count >= 2 {
            break statistics;
        }
        assert!(Instant::now() < deadline, "no statistics");
        std::thread::sleep(Duration::from_millis(100));
    };
    let values = statistics.values.unwrap();
    assert!(values.min <= values.mean && values.mean <= values.max);
    assert!((values.mean - 5.0123).abs() < 3e-3, "{statistics:?}");

    meter.set_mode(Mode::Scope).unwrap();
    meter.frame().unwrap().unwrap();
    assert!(meter.errors().unwrap().is_empty());
}
