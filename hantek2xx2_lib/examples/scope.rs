//! Asks a device what it is and how it is set, and reads captures for a
//! while.
//!
//!     cargo run -p hantek2xx2_lib --example scope
//!     cargo run -p hantek2xx2_lib --example scope -- --port /dev/ttyACM1 --remote
//!     cargo run -p hantek2xx2_lib --example scope -- --tcp 127.0.0.1:5025 --exercise
//!
//! `127.0.0.1:5025` is where the virtual device of hantek2xx2-fw listens.
//!
//! It only asks, unless told otherwise: `--remote` turns the remote mode
//! on while it reads captures, and `--exercise` changes settings of the
//! scope, reads them back and puts them back as they were.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use hantek2xx2_lib::instrument::{
    Coupling, Firmware, Instrument, InstrumentError, Mode, ScopeSettings, Slope, Sweep,
};
use hantek2xx2_lib::scpi::FrameChannel;

struct Options {
    remote: bool,
    exercise: bool,
    seconds: f64,
}

fn report<T: Read + Write>(
    scope: &mut Instrument<T>,
    options: &Options,
) -> Result<(), InstrumentError> {
    println!("{:#?}", scope.identity());
    let mode = scope.mode()?;
    println!("mode: {mode:?}, remote: {}", scope.remote()?);
    let settings = scope.scope_settings()?;
    println!("{settings:#?}");
    // The library has only the scope of OpenOSC yet.
    let hantek = scope.identity().family == Firmware::Hantek2xx2;
    if hantek {
        println!("generator present: {}", scope.generator_present()?);
        println!(
            "generator or test signal: {:#?}",
            scope.generator_settings()?
        );
    }
    if hantek && mode == Mode::Multimeter {
        println!("multimeter: {:?}", scope.dmm_function()?);
        println!("{:?}", scope.dmm_reading());
    }

    if options.remote {
        scope.set_remote(true)?;
    }
    let began = Instant::now();
    let (mut frames, mut bytes) = (0u32, 0usize);
    let mut last = None;
    while began.elapsed() < Duration::from_secs_f64(options.seconds) {
        match scope.frame() {
            // Nothing new within 0.9 s: asked again.
            Ok(None) => {}
            Ok(Some(frame)) => {
                frames += 1;
                let sent = |c: &FrameChannel| c.points.len() + c.highs.len();
                bytes += frame.channels.iter().map(sent).sum::<usize>();
                last = Some(frame);
            }
            Err(error) => {
                println!("no frame: {error}");
                break;
            }
        }
    }
    let took = began.elapsed().as_secs_f64();
    if options.remote {
        scope.set_remote(false)?;
    }
    println!(
        "{frames} frames in {took:.2} s: {:.1} a second, {:.0} bytes a second",
        f64::from(frames) / took,
        bytes as f64 / took
    );
    if let Some(frame) = last {
        for channel in &frame.channels {
            let points = channel.points.iter().chain(&channel.highs);
            let volts = points.map(|&p| channel.preamble.volts(p));
            let (low, high) = volts.fold((f64::MAX, f64::MIN), |(low, high), v| {
                (low.min(v), high.max(v))
            });
            println!(
                "frame {}: CH{}: {} points from {:.3e} s, {:.3e} s apart, {low:.3} V to {high:.3} V",
                frame.sequence,
                channel.channel,
                channel.points.len(),
                channel.preamble.x_origin,
                channel.preamble.x_increment,
            );
        }
    }
    if options.exercise && !hantek {
        println!("--exercise is for hantek2xx2-fw: tests/openosc.rs is for OpenOSC");
    } else if options.exercise {
        let result = exercise(scope, &settings);
        restore(scope, &settings)?;
        let after = scope.scope_settings()?;
        let same = after.channels == settings.channels
            && after.trigger == settings.trigger
            && after.time_scale == settings.time_scale
            && after.time_offset == settings.time_offset
            && after.time_mode == settings.time_mode;
        println!("settings put back: {}", if same { "yes" } else { "NO" });
        if !same {
            println!("{after:#?}");
        }
        result?;
    }
    println!("errors of the device: {:?}", scope.errors()?);
    Ok(())
}

/// Sets what can be set of the scope and reads it back.
fn exercise<T: Read + Write>(
    scope: &mut Instrument<T>,
    before: &ScopeSettings,
) -> Result<(), InstrumentError> {
    let mut failed = 0;
    let mut check = |what: &str, ok: bool| {
        println!("{} {what}", if ok { "ok  " } else { "FAIL" });
        failed += u32::from(!ok);
    };
    scope.set_channel_on(1, true)?;
    scope.set_channel_on(2, true)?;
    scope.set_probe(1, 1)?;
    for scale in [0.01, 0.05, 1.0, 10.0, 0.5] {
        scope.set_scale(1, scale)?;
        check(
            &format!("CH1 {scale} V/div"),
            scope.scope_settings()?.channels[0].scale == scale,
        );
    }
    scope.set_offset(1, -1.0)?;
    scope.set_probe(2, 10)?;
    scope.set_scale(2, 20.0)?;
    scope.set_offset(2, 40.0)?;
    scope.set_coupling(2, Coupling::Ac)?;
    scope.set_bandwidth_limit(2, !before.channels[1].bandwidth_limit)?;
    scope.set_trigger_source(1)?;
    scope.set_trigger_slope(Slope::Falling)?;
    scope.set_trigger_level(0.5)?;
    scope.set_sweep(Sweep::Normal)?;
    scope.set_time_scale(5e-5)?;
    scope.set_time_offset(1e-4)?;
    let set = scope.scope_settings()?;
    check("CH1 offset -1 V", set.channels[0].offset == -1.0);
    check("CH2 on", set.channels[1].on);
    check(
        "CH2 10X, 20 V/div",
        (set.channels[1].probe, set.channels[1].scale) == (10, 20.0),
    );
    check("CH2 offset 40 V", set.channels[1].offset == 40.0);
    check("CH2 AC", set.channels[1].coupling == Coupling::Ac);
    check(
        "CH2 bandwidth limit",
        set.channels[1].bandwidth_limit != before.channels[1].bandwidth_limit,
    );
    check(
        "trigger CH1, falling",
        (set.trigger.source, set.trigger.slope) == (1, Slope::Falling),
    );
    check("trigger level 0.5 V", set.trigger.level == 0.5);
    check("normal sweep", set.trigger.sweep == Sweep::Normal);
    check("50 us/div", set.time_scale == 5e-5);
    check("time offset 100 us", set.time_offset == 1e-4);
    check("2 MS/s", set.sample_rate == 2e6);

    scope.run()?;
    match scope.frame() {
        Ok(Some(_)) => {}
        Ok(None) => println!("     first frame: nothing new"),
        Err(error) => println!("     first frame: {error}"),
    }
    match scope.frame() {
        Ok(None) => println!("     no frame with the normal sweep: nothing new"),
        Ok(Some(frame)) => {
            check("a frame of both channels", frame.channels.len() == 2);
            if let Some(channel) = frame.channel(1) {
                check(
                    "its sample period is 500 ns",
                    channel.preamble.x_increment == 5e-7,
                );
            }
        }
        Err(error) => println!("     no frame with the normal sweep: {error}"),
    }
    scope.stop()?;
    let held = scope.frame()?;
    check("stopped: a frame", held.is_some());
    check("stopped: the same frame again", scope.frame()? == held);
    check(
        "stopped: forcing a trigger is refused",
        scope.force_trigger().is_err(),
    );
    scope.single()?;
    scope.force_trigger()?;
    let forced = scope.frame()?;
    check(
        "single sweep, forced: another frame",
        forced.is_some_and(|forced| held.is_none_or(|held| forced.sequence != held.sequence)),
    );
    println!("{failed} failed");
    Ok(())
}

/// Puts the scope back as it was. V/div before what is kept as a place
/// on the screen.
fn restore<T: Read + Write>(
    scope: &mut Instrument<T>,
    settings: &ScopeSettings,
) -> Result<(), InstrumentError> {
    scope.set_time_scale(settings.time_scale)?;
    scope.set_time_offset(settings.time_offset)?;
    // One channel is always on: both, until each is as it was.
    scope.set_channel_on(1, true)?;
    scope.set_channel_on(2, true)?;
    for (n, channel) in (1..).zip(&settings.channels) {
        scope.set_probe(n, channel.probe)?;
        scope.set_scale(n, channel.scale)?;
        scope.set_offset(n, channel.offset)?;
        scope.set_coupling(n, channel.coupling)?;
        scope.set_bandwidth_limit(n, channel.bandwidth_limit)?;
    }
    for (n, channel) in (1..).zip(&settings.channels) {
        if !channel.on {
            scope.set_channel_on(n, false)?;
        }
    }
    scope.set_time_mode(settings.time_mode)?;
    scope.set_trigger_source(settings.trigger.source)?;
    scope.set_trigger_slope(settings.trigger.slope)?;
    scope.set_trigger_level(settings.trigger.level)?;
    use hantek2xx2_lib::instrument::TriggerState;
    match (settings.trigger.sweep, settings.state) {
        (Sweep::Single, _) => {
            // A single sweep cannot be set without starting one.
            scope.set_sweep(Sweep::Single)?;
            scope.stop()?;
        }
        (sweep, TriggerState::Stopped) => {
            scope.set_sweep(sweep)?;
            scope.stop()?;
        }
        (sweep, _) => {
            scope.set_sweep(sweep)?;
            scope.run()?;
        }
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let mut options = Options {
        remote: false,
        exercise: false,
        seconds: 2.0,
    };
    let (mut port, mut tcp) = (None, None);
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--port" => port = arguments.next(),
            "--tcp" => tcp = arguments.next(),
            "--remote" => options.remote = true,
            "--exercise" => options.exercise = true,
            "--seconds" => {
                options.seconds = arguments.next().and_then(|s| s.parse().ok()).unwrap_or(2.0);
            }
            other => {
                eprintln!("unknown argument: {other}");
                return std::process::ExitCode::from(2);
            }
        }
    }
    let result = if let Some(address) = tcp {
        Instrument::connect(&address).and_then(|mut scope| report(&mut scope, &options))
    } else {
        Instrument::open(port.as_deref()).and_then(|mut scope| report(&mut scope, &options))
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
