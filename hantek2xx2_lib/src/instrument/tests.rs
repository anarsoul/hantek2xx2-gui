use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use super::*;

#[path = "../../tests/common/simulator.rs"]
mod simulator;

use simulator::Simulator;

/// The virtual device of hantek2xx2-fw and the connection to it.
struct Device {
    scope: Instrument<TcpPort>,
    simulator: Simulator,
}

impl Deref for Device {
    type Target = Instrument<TcpPort>;

    fn deref(&self) -> &Self::Target {
        &self.scope
    }
}

impl DerefMut for Device {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.scope
    }
}

/// A device with a square of 1 kHz from 0 V to 2 V on channel 1 and a sine
/// of 5 kHz and 1 V around 0.5 V on channel 2. None, for the test to be
/// skipped, if there is no virtual device to run: see [`Simulator`].
fn device(generator: bool) -> Option<Device> {
    let mut arguments = vec!["--ch1", "square,1000,2,1", "--ch2", "sine,5000,1,0.5"];
    if !generator {
        arguments.push("--no-generator");
    }
    let simulator = Simulator::start(&arguments)?;
    let scope = Instrument::connect(&simulator.address).unwrap();
    Some(Device { scope, simulator })
}

/// Asks until `what` is true of the answer: the firmware does some of
/// what it is told a moment later.
fn until<V: std::fmt::Debug>(mut ask: impl FnMut() -> V, what: impl Fn(&V) -> bool) -> V {
    let since = std::time::Instant::now();
    loop {
        let answer = ask();
        if what(&answer) {
            return answer;
        }
        assert!(since.elapsed() < Duration::from_secs(10), "{answer:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// [`Instrument::frame`] until the device has a frame: hantek2xx2-fw
/// answers that it has nothing new after 0.9 s.
trait NextFrame {
    fn next_frame(&mut self) -> Frame;
}

impl<T: Read + Write> NextFrame for Instrument<T> {
    fn next_frame(&mut self) -> Frame {
        let since = std::time::Instant::now();
        loop {
            if let Some(frame) = self.frame().unwrap() {
                return frame;
            }
            assert!(since.elapsed() < Duration::from_secs(10), "no frame");
        }
    }
}

fn code<V: std::fmt::Debug>(result: Result<V>) -> i32 {
    match result {
        Err(InstrumentError::Scpi(ScpiError::Device(error))) => error.code,
        other => panic!("no error of the device: {other:?}"),
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 + b.abs() * 1e-6
}

#[test]
fn tells_what_it_is() {
    let Some(with) = device(true) else {
        return;
    };
    let firmware = with.identity().firmware.clone();
    assert!(!firmware.is_empty());
    assert_eq!(
        *with.identity(),
        Identity {
            family: Firmware::Hantek2xx2,
            model: "2D72".to_string(),
            generator: true,
            bandwidth_mhz: Some(70),
            serial_number: Some("VIRTUAL0001-70".to_string()),
            firmware,
        }
    );
    let Some(without) = device(false) else {
        return;
    };
    assert_eq!(without.identity().model, "2C72");
    assert!(!without.identity().generator);
    assert!(with.identity().is_virtual() && without.identity().is_virtual());

    let unknown = Identity::parse("hantek2xx2-fw,2Cx2,0,0.2.0").unwrap();
    assert_eq!(unknown.bandwidth_mhz, None);
    assert_eq!(unknown.serial_number, None);
    assert!(!unknown.is_virtual());
    assert_eq!(Identity::parse("RIGOL TECHNOLOGIES,DS1054Z,1,2"), None);
}

#[test]
fn reads_what_it_sets() {
    let Some(mut scope) = device(true) else {
        return;
    };
    let start = scope.scope_settings().unwrap();
    assert!(start.channels[0].on && !start.channels[1].on);
    assert_eq!(start.channels[0].scale, 0.5);
    assert_eq!(start.time_scale, 1e-3);
    assert_eq!(start.sample_rate, 1e5);
    assert_eq!(start.time_mode, TimeMode::Main);
    assert_eq!(
        start.trigger,
        TriggerSettings {
            source: 1,
            slope: Slope::Rising,
            level: 1.0,
            sweep: Sweep::Auto,
        }
    );

    scope.set_channel_on(2, true).unwrap();
    scope.set_probe(2, 10).unwrap();
    scope.set_scale(2, 2.0).unwrap();
    scope.set_offset(2, -4.0).unwrap();
    scope.set_coupling(2, Coupling::Ac).unwrap();
    scope.set_bandwidth_limit(2, true).unwrap();
    scope.set_time_scale(2e-4).unwrap();
    scope.set_time_offset(4e-4).unwrap();
    scope.set_trigger_source(2).unwrap();
    scope.set_trigger_slope(Slope::Either).unwrap();
    scope.set_trigger_level(-3.2).unwrap();
    scope.set_sweep(Sweep::Normal).unwrap();
    let set = scope.scope_settings().unwrap();
    assert_eq!(
        set.channels[1],
        ChannelSettings {
            on: true,
            scale: 2.0,
            offset: -4.0,
            coupling: Coupling::Ac,
            probe: 10,
            bandwidth_limit: true,
        }
    );
    assert_eq!(set.channels[0], start.channels[0]);
    assert_eq!((set.time_scale, set.time_offset), (2e-4, 4e-4));
    assert_eq!(set.sample_rate, 5e5);
    assert_eq!(
        set.trigger,
        TriggerSettings {
            source: 2,
            slope: Slope::Either,
            level: -3.2,
            sweep: Sweep::Normal,
        }
    );

    // V/div between two steps is the nearest, and out of the range the
    // end of it; other values are refused.
    scope.set_scale(1, 0.3).unwrap();
    assert_eq!(scope.scope_settings().unwrap().channels[0].scale, 0.2);
    scope.set_scale(1, 1e3).unwrap();
    assert_eq!(scope.scope_settings().unwrap().channels[0].scale, 10.0);
    assert_eq!(code(scope.set_probe(1, 5)), -224);
    assert_eq!(code(scope.set_time_offset(1.0)), -222);
    assert!(matches!(
        scope.set_scale(3, 1.0),
        Err(InstrumentError::NoChannel(3))
    ));
    // The roll mode needs a slow time base.
    assert_eq!(code(scope.set_time_mode(TimeMode::Roll)), -221);
    scope.set_time_scale(0.2).unwrap();
    scope.set_time_mode(TimeMode::Roll).unwrap();
    let roll = scope.scope_settings().unwrap();
    assert_eq!(roll.time_mode, TimeMode::Roll);
    until(
        || scope.trigger_state().unwrap(),
        |state| *state == TriggerState::Roll,
    );
    assert!(scope.errors().unwrap().is_empty());
}

/// The spectrum of the device, which a program that was not told of it
/// is to be able to read the settings of, and to leave.
#[test]
fn spectrum_mode() {
    let Some(mut scope) = device(true) else {
        return;
    };
    scope.set_channel_on(2, true).unwrap();
    scope.set_time_mode(TimeMode::Fft).unwrap();
    let fft = scope.scope_settings().unwrap();
    assert_eq!(fft.time_mode, TimeMode::Fft);
    assert!(fft.channels[0].on && !fft.channels[1].on);
    // The captures are the samples, as in Y-T.
    until(|| scope.next_frame(), |frame| frame.channels.len() == 1);
    scope.set_time_mode(TimeMode::Main).unwrap();
    assert_eq!(scope.scope_settings().unwrap().time_mode, TimeMode::Main);
}

#[test]
fn captures() {
    let Some(mut scope) = device(true) else {
        return;
    };
    assert_eq!(scope.next_frame().channels.len(), 1);
    scope.set_channel_on(2, true).unwrap();
    // The first may be of before the setting changed.
    let first = until(|| scope.next_frame(), |frame| frame.channels.len() == 2);
    let one = first.channel(1).unwrap();
    assert_eq!(one.points.len(), DEPTH);
    let volts: Vec<f64> = one.points.iter().map(|&p| one.preamble.volts(p)).collect();
    let low = volts.iter().copied().fold(f64::MAX, f64::min);
    let high = volts.iter().copied().fold(f64::MIN, f64::max);
    assert!(
        low.abs() < 0.07 && (high - 2.0).abs() < 0.07,
        "{low} {high}"
    );
    // The trigger is at 0 s, the middle of the capture, or a sample or two
    // before that.
    let before = one.preamble.seconds(1536) / one.preamble.x_increment;
    assert!((-0.01..2.01).contains(&before), "{before}");
    let second = scope.next_frame();
    assert_ne!(second.sequence, first.sequence);
    assert_eq!(scope.trigger_state().unwrap(), TriggerState::Triggered);

    // Stopped, the capture that is held, every time.
    scope.stop().unwrap();
    assert_eq!(scope.trigger_state().unwrap(), TriggerState::Stopped);
    let held = scope.next_frame();
    assert_eq!(scope.frame().unwrap().as_ref(), Some(&held));

    // No trigger, no frame: until one is forced.
    scope.set_trigger_source(2).unwrap();
    scope.set_trigger_level(1.5).unwrap();
    scope.set_sweep(Sweep::Normal).unwrap();
    scope.run().unwrap();
    // hantek2xx2-fw tells it after 0.9 s, without an error.
    assert_eq!(scope.frame().unwrap(), None);
    scope.force_trigger().unwrap();
    assert_ne!(scope.next_frame().sequence, held.sequence);

    scope.single().unwrap();
    scope.force_trigger().unwrap();
    scope.next_frame();
    assert_eq!(scope.trigger_state().unwrap(), TriggerState::Stopped);
    assert_eq!(code(scope.force_trigger()), -221);

    scope.set_sweep(Sweep::Auto).unwrap();
    scope.set_scale(1, 5.0).unwrap();
    scope.run().unwrap();
    scope.auto_set().unwrap();
    let found = scope.scope_settings().unwrap();
    assert_eq!(found.channels[0].scale, 1.0);
    assert_eq!(found.trigger.sweep, Sweep::Auto);
}

/// No edge at the input: every capture is without a trigger, and the
/// device counts its times from the first point.
#[test]
fn captures_without_a_trigger() {
    let Some(simulator) = Simulator::start(&["--ch1", "dc,1"]) else {
        return;
    };
    let mut scope = Instrument::connect(&simulator.address).unwrap();
    until(
        || scope.trigger_state().unwrap(),
        |state| *state == TriggerState::Auto,
    );
    // As with a trigger in the middle of the capture.
    scope.next_frame();
    let frame = scope.next_frame();
    let preamble = frame.channel(1).unwrap().preamble;
    assert_eq!(preamble.points, DEPTH);
    assert!(close(preamble.x_origin, -1536.0 * preamble.x_increment));

    // A slow capture begins a little left of the screen, wherever the
    // trigger is set to be, and comes in parts.
    scope.set_time_scale(0.1).unwrap();
    scope.set_time_offset(0.2).unwrap();
    let slow = |frame: &Frame| {
        let preamble = frame.channels[0].preamble;
        close(preamble.x_increment, 1e-3) && preamble.points < DEPTH / 2
    };
    let first = until(|| scope.next_frame(), slow);
    let preamble = first.channels[0].preamble;
    assert!(close(preamble.x_origin, 0.2 - 0.632), "{preamble:?}");
    let part = scope.part(&first);
    assert_eq!(part.points, Some(preamble.points));
    let more = until(|| scope.held().unwrap(), |held| held.is_news(&part));
    assert_eq!(more.sequence, part.sequence);
    assert!(more.points > part.points);
    let next = scope.next_frame();
    assert!(scope.part(&next).points >= more.points && !scope.is_complete(&next));

    // The roll mode: the newest point is the last before 0 s.
    scope.set_time_mode(TimeMode::Roll).unwrap();
    let rolls = |frame: &Frame| {
        let preamble = frame.channels[0].preamble;
        close(preamble.x_origin, -(preamble.points as f64) * 1e-3)
    };
    let first = until(|| scope.next_frame(), rolls);
    let second = until(|| scope.next_frame(), rolls);
    assert_eq!(second.sequence, first.sequence);
    assert!(second.channels[0].points.len() > first.channels[0].points.len());
}

/// The part of a capture that a stopped scope holds is that capture
/// whatever is set after: it stays where it was placed, and it is nothing
/// new at a faster time base, where the points are not asked.
#[test]
fn held_part_after_the_settings_changed() {
    let Some(simulator) = Simulator::start(&["--ch1", "dc,1"]) else {
        return;
    };
    let mut scope = Instrument::connect(&simulator.address).unwrap();
    scope.set_time_scale(0.1).unwrap();
    scope.set_time_mode(TimeMode::Roll).unwrap();
    let rolls = |frame: &Frame| {
        let preamble = frame.channels[0].preamble;
        close(preamble.x_increment, 1e-3) && preamble.points > 0
    };
    until(|| scope.next_frame(), rolls);
    scope.stop().unwrap();
    let held = scope.next_frame();
    let (part, preamble) = (scope.part(&held), held.channels[0].preamble);
    assert!(preamble.points < DEPTH, "{preamble:?}");
    assert!(close(preamble.x_origin, -(preamble.points as f64) * 1e-3));

    scope.set_time_mode(TimeMode::Main).unwrap();
    scope.set_time_offset(0.2).unwrap();
    let again = scope.next_frame();
    assert_eq!(scope.part(&again), part);
    assert!(close(
        again.channels[0].preamble.x_origin,
        preamble.x_origin
    ));
    assert!(!scope.held().unwrap().is_news(&part));

    scope.set_time_scale(0.05).unwrap();
    assert!(!scope.held().unwrap().is_news(&part));
    assert_eq!(scope.held_pause(), Duration::ZERO);
    scope.set_time_scale(0.1).unwrap();
    assert!(!scope.held().unwrap().is_news(&part));
    assert!(scope.held_pause() > Duration::ZERO);
}

/// A connection that loses the next line with `lose` in it, as a serial
/// port may.
struct Lossy {
    port: TcpPort,
    lose: Rc<Cell<Option<&'static str>>>,
}

impl Read for Lossy {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.port.read(buffer)
    }
}

impl Write for Lossy {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let lost = |text| String::from_utf8_lossy(buffer).contains(text);
        if self.lose.get().is_some_and(lost) {
            self.lose.set(None);
            return Ok(buffer.len());
        }
        self.port.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.port.flush()
    }
}

/// A frame is not lost when the device does not tell where to place it:
/// it is placed as the one before.
#[test]
fn frame_is_kept_when_its_place_is_not_told() {
    let Some(simulator) = Simulator::start(&["--ch1", "dc,1"]) else {
        return;
    };
    let lose = Rc::new(Cell::new(None));
    let port = Lossy {
        port: TcpPort::open(&simulator.address).unwrap(),
        lose: lose.clone(),
    };
    let mut scope = Instrument::new(port).unwrap();
    scope.set_time_scale(0.1).unwrap();
    scope.set_time_mode(TimeMode::Roll).unwrap();
    // The roll with all its points is another capture each time, and is
    // asked for its place each time.
    let whole = |frame: &Frame| {
        let preamble = frame.channels[0].preamble;
        close(preamble.x_increment, 1e-3) && preamble.points == DEPTH
    };
    let placed = until(|| scope.next_frame(), whole);
    lose.set(Some("ACQ:ROLL?"));
    let next = scope.next_frame();
    assert_eq!(lose.get(), None);
    assert_ne!(next.sequence, placed.sequence);
    let origin = |frame: &Frame| frame.channels[0].preamble.x_origin;
    assert!(close(origin(&next), origin(&placed)), "{next:?}");
    // What came late is not taken for a reply.
    let after = scope.next_frame();
    assert!(close(origin(&after), origin(&placed)), "{after:?}");
    assert!(scope.errors().unwrap().is_empty());
}

#[test]
fn whole_captures_whatever_another_program_left() {
    let Some(mut device) = device(true) else {
        return;
    };
    device.command("WAV:STAR 2000;WAV:STOP 2500").unwrap();
    let Device { scope, simulator } = device;
    drop(scope);
    let mut scope = Instrument::connect(&simulator.address).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let frame = scope.next_frame();
    assert_eq!(frame.channel(1).unwrap().points.len(), DEPTH);
    assert!(scope.is_complete(&frame));
}

#[test]
fn late_reply_is_not_the_next() {
    let Some(mut scope) = device(true) else {
        return;
    };
    // The auto set takes its time: too long for this.
    let result = scope.ask(|scpi| scpi.command_within("AUT", Duration::from_millis(50)));
    assert!(matches!(
        result,
        Err(InstrumentError::Scpi(ScpiError::Timeout))
    ));
    std::thread::sleep(Duration::from_secs(5));
    // Its reply is there by now, and is not taken for the state.
    assert_eq!(scope.trigger_state().unwrap(), TriggerState::Triggered);
}

#[test]
fn modes_and_remote() {
    let Some(mut scope) = device(true) else {
        return;
    };
    assert_eq!(scope.mode().unwrap(), Mode::Scope);
    assert!(!scope.remote().unwrap());
    scope.set_remote(true).unwrap();
    assert!(scope.remote().unwrap());
    scope.set_remote(false).unwrap();
    for mode in [Mode::Generator, Mode::Multimeter, Mode::Scope] {
        scope.set_mode(mode).unwrap();
        assert_eq!(scope.mode().unwrap(), mode);
    }
}

#[test]
fn multimeter() {
    let Some(mut meter) = device(true) else {
        return;
    };
    assert_eq!(code(meter.dmm_reading()), -230);
    meter.set_mode(Mode::Multimeter).unwrap();
    for &function in meter.capabilities().dmm_functions {
        meter.set_dmm_function(function).unwrap();
        assert_eq!(meter.dmm_function().unwrap(), function);
    }
    meter.set_dmm_function(DmmFunction::DcMillivolts).unwrap();
    assert_eq!(meter.dmm_next_value().unwrap(), Some(0.1234));
    assert_eq!(meter.dmm_value().unwrap(), Some(0.1234));
    let reading = meter.dmm_reading().unwrap();
    assert_eq!(
        reading,
        DmmReading {
            digits: Some(1234),
            negative: false,
            decimals: 1,
            places: 4,
            leading_zeros: true,
            prefix: -3,
            unit: "V".to_string(),
            flags: vec!["DC".to_string(), "AUTO".to_string()],
        }
    );
    assert!(close(reading.value().unwrap(), 0.1234));
    assert!(reading.has("DC") && !reading.has("HOLD"));
    let statistics = meter.dmm_statistics().unwrap();
    assert!(statistics.count >= 1 && statistics.sequence >= statistics.count);
    assert_eq!(
        statistics.values,
        Some(DmmExtremes {
            min: 0.1234,
            max: 0.1234,
            mean: 0.1234
        })
    );
    // As the firmware may have it, and as it was before it counted.
    let parsed = DmmStatistics::parse("12,-1.2e-02,3.3e+00,1.504e+00,0,4711").unwrap();
    assert_eq!((parsed.count, parsed.sequence), (12, 4711));
    assert_eq!(parsed.values.unwrap().mean, 1.504);
    assert_eq!(DmmStatistics::parse("1.2e-02,3.3e+00"), None);
    // None is not an error. The hold keeps another from coming.
    meter.set_dmm_hold(true).unwrap();
    meter.reset_dmm_statistics().unwrap();
    let none = meter.dmm_statistics().unwrap();
    assert_eq!((none.count, none.values), (0, None));

    meter.set_dmm_hold(true).unwrap();
    assert!(meter.dmm_hold().unwrap());
    assert!(meter.dmm_reading().unwrap().has("HOLD"));
    meter.set_dmm_hold(false).unwrap();
    meter.set_dmm_relative(true).unwrap();
    assert!(meter.dmm_relative().unwrap());
    // The next reading is the first that is a difference.
    assert_eq!(meter.dmm_next_value().unwrap(), Some(0.0));
    meter.set_dmm_relative(false).unwrap();

    // Nothing between the leads.
    meter.set_dmm_function(DmmFunction::Continuity).unwrap();
    assert_eq!(meter.dmm_next_value().unwrap(), None);
    let open = meter.dmm_reading().unwrap();
    assert_eq!((open.digits, open.value()), (None, None));
    assert!(open.has("CONT"));

    // As the screen may have it.
    let negative = DmmReading::parse("-47,2,0,V,DC AUTO HOLD").unwrap();
    assert!(close(negative.value().unwrap(), -0.47));
    let megohm = DmmReading::parse("OL,1,6,Ohm,AUTO").unwrap();
    assert_eq!((megohm.digits, megohm.prefix), (None, 6));
    assert!(DmmReading::parse("1,2,3").is_none());
}

#[test]
fn generator() {
    let Some(mut generator) = device(true) else {
        return;
    };
    assert!(generator.generator_present().unwrap());
    assert_eq!(generator.signal().unwrap(), (1000.0, 50.0));
    generator.set_waveform(Waveform::Sine).unwrap();
    generator.set_frequency(25e6).unwrap();
    generator.set_amplitude(1.5).unwrap();
    generator.set_generator_offset(-0.5).unwrap();
    generator.set_duty_cycle(25.0).unwrap();
    generator.set_symmetry(80.0).unwrap();
    // From and to shapes that leave no room, either way.
    for (rise, high, fall) in [(10.0, 50.0, 30.0), (0.0, 100.0, 0.0), (60.0, 0.0, 40.0)] {
        generator.set_trapezoid(rise, high, fall).unwrap();
        let read = generator.generator_settings().unwrap();
        assert_eq!((read.rise, read.high, read.fall), (rise, high, fall));
    }
    generator.set_trapezoid(40.0, 20.0, 40.0).unwrap();
    generator.set_output(true).unwrap();
    assert_eq!(
        generator.generator_settings().unwrap(),
        GeneratorSettings {
            waveform: Waveform::Sine,
            frequency: 25e6,
            amplitude: 1.5,
            offset: -0.5,
            duty_cycle: 25.0,
            symmetry: 80.0,
            rise: 40.0,
            high: 20.0,
            fall: 40.0,
            output: true,
        }
    );
    // Half the amplitude and the offset together are 2.5 V at the most.
    assert_eq!(code(generator.set_amplitude(4.2)), -222);
    assert_eq!(code(generator.set_trapezoid(50.0, 50.0, 50.0)), -222);
    // Each part that does not fit is refused, and the errors of those
    // after the first are still in the queue.
    let left: Vec<_> = generator.errors().unwrap().iter().map(|e| e.0).collect();
    assert_eq!(left, [-222, -222]);

    // The slots play their built-in shapes while they hold no table.
    for waveform in [Waveform::Arb1, Waveform::Arb4] {
        generator.set_waveform(waveform).unwrap();
        assert_eq!(generator.generator_settings().unwrap().waveform, waveform);
    }
    assert_eq!(generator.arbitrary_slots().unwrap(), [0; 4]);
    // The loaded one: none until a table is loaded.
    assert_eq!(generator.arbitrary_points().unwrap(), 0);
    assert!(generator.arbitrary().unwrap().is_empty());
    assert_eq!(code(generator.set_waveform(Waveform::Arbitrary)), -221);
    // LF and `;` in the bytes of the block are not taken for the line's.
    let table: Vec<u16> = vec![0x0a, 0x3b, 4095, 0, 2048];
    generator.set_arbitrary(&table).unwrap();
    assert_eq!(generator.arbitrary_points().unwrap(), table.len());
    assert_eq!(generator.arbitrary().unwrap(), table);
    generator.set_waveform(Waveform::Arbitrary).unwrap();
    let read = generator.generator_settings().unwrap();
    assert_eq!((read.waveform, read.frequency), (Waveform::Arbitrary, 25e6));
    // A table that is refused leaves none.
    assert_eq!(code(generator.set_arbitrary(&[4096, 0])), -222);
    assert_eq!(code(generator.set_arbitrary(&[0])), -223);
    assert_eq!(code(generator.set_arbitrary(&[0; 1025])), -223);
    assert_eq!(generator.arbitrary_points().unwrap(), 0);
    generator.set_arbitrary(&[0; 1024]).unwrap();
    assert_eq!(generator.arbitrary_points().unwrap(), 1024);

    // The slots: saved, loaded back, and erased.
    assert_eq!(code(generator.load_arbitrary(2)), -221);
    generator.save_arbitrary(2).unwrap();
    assert_eq!(generator.arbitrary_slots().unwrap(), [0, 1024, 0, 0]);
    generator.set_arbitrary(&table).unwrap();
    generator.save_arbitrary(4).unwrap();
    assert_eq!(generator.arbitrary_slots().unwrap(), [0, 1024, 0, 5]);
    // Read without loading it.
    assert_eq!(generator.arbitrary_slot(2).unwrap(), [0; 1024]);
    assert_eq!(generator.arbitrary_slot(4).unwrap(), table);
    // A slot without a table answers its built-in shape, steps up in
    // slot 1 and down in slot 2, and is no saved table for that.
    let steps = generator.arbitrary_slot(1).unwrap();
    assert_eq!(steps.len(), arbitrary::SAMPLES);
    assert_eq!((steps[0], steps[63], steps[511]), (0, 0, 4095));
    assert!(steps.is_sorted());
    assert_eq!(generator.arbitrary_slots().unwrap(), [0, 1024, 0, 5]);
    assert_eq!(generator.arbitrary().unwrap(), table);
    assert_eq!(code(generator.arbitrary_slot(5)), -222);
    generator.load_arbitrary(2).unwrap();
    assert_eq!(generator.arbitrary().unwrap(), [0; 1024]);
    generator.load_arbitrary(4).unwrap();
    assert_eq!(generator.arbitrary().unwrap(), table);
    generator.clear_arbitrary(2).unwrap();
    assert_eq!(generator.arbitrary_slots().unwrap(), [0, 0, 0, 5]);
    assert_eq!(code(generator.load_arbitrary(2)), -221);
    // The loaded table stays.
    assert_eq!(generator.arbitrary().unwrap(), table);
    assert_eq!(code(generator.save_arbitrary(5)), -222);
    assert_eq!(code(generator.clear_arbitrary(0)), -222);

    // A model without one has the test signal only.
    let Some(mut without) = device(false) else {
        return;
    };
    assert!(!without.generator_present().unwrap());
    without.set_frequency(5000.0).unwrap();
    without.set_duty_cycle(25.0).unwrap();
    assert_eq!(without.signal().unwrap(), (5000.0, 25.0));
    assert_eq!(without.generator_settings().unwrap().frequency, 5000.0);
    assert_eq!(code(without.set_waveform(Waveform::Sine)), -241);
    assert_eq!(code(without.set_arbitrary(&[0, 4095])), -241);
    // It has no slot to play.
    assert_eq!(code(without.arbitrary_slot(1)), -241);
    assert!(without.errors().unwrap().is_empty());
}

#[test]
fn highest_sample_rate() {
    let Some(mut scope) = device(true) else {
        return;
    };
    let rates = scope.capabilities().max_sample_rates;
    scope.set_time_scale(50e-9).unwrap();
    // 200 MSa/s at first.
    assert_eq!(scope.scope_settings().unwrap().max_sample_rate, Some(200e6));
    scope.set_max_sample_rate(250e6).unwrap();
    let fast = scope.scope_settings().unwrap();
    assert_eq!(fast.max_sample_rate, Some(250e6));
    assert_eq!(fast.sample_rate, 250e6);
    // Each is set as it is told, the device's seven digits too.
    for &rate in rates {
        scope.set_max_sample_rate(rate).unwrap();
        let told = scope.scope_settings().unwrap().max_sample_rate.unwrap();
        assert!((told / rate - 1.0).abs() < 1e-6, "{told} for {rate}");
        scope.set_max_sample_rate(told).unwrap();
        let again = scope.scope_settings().unwrap().max_sample_rate.unwrap();
        assert_eq!(again, told);
    }
    scope.set_max_sample_rate(200e6).unwrap();
    let limited = scope.scope_settings().unwrap();
    assert_eq!(limited.sample_rate, 200e6);
    // The points of a frame are as far apart.
    until(
        || scope.next_frame(),
        |frame| frame.channels[0].preamble.x_increment == 5e-9,
    );
    // Two channels share the ADC.
    scope.set_channel_on(2, true).unwrap();
    assert_eq!(scope.scope_settings().unwrap().sample_rate, 100e6);
    scope.set_max_sample_rate(250e6).unwrap();
    assert_eq!(scope.scope_settings().unwrap().sample_rate, 125e6);
    // A time base that is not as fast is as it was.
    scope.set_max_sample_rate(200e6).unwrap();
    scope.set_time_scale(1e-6).unwrap();
    assert_eq!(scope.scope_settings().unwrap().sample_rate, 100e6);
    // But not with a slower limit.
    scope.set_max_sample_rate(rates[3]).unwrap();
    let rate = scope.scope_settings().unwrap().sample_rate;
    assert!((rate / (5e8 / 13.0) - 1.0).abs() < 1e-6, "{rate}");
}

#[test]
fn interleaved_sampling() {
    let Some(mut scope) = device(true) else {
        return;
    };
    assert!(scope.capabilities().interleave);
    scope.set_time_scale(50e-9).unwrap();
    let on = scope.scope_settings().unwrap();
    assert_eq!((on.interleave, on.sample_rate), (Some(true), 200e6));
    scope.set_interleave(false).unwrap();
    let off = scope.scope_settings().unwrap();
    assert_eq!((off.interleave, off.sample_rate), (Some(false), 100e6));
}

/// The record is that of the power-on: every read answers the same.
#[test]
fn calibration_record_read() {
    let Some(mut scope) = device(true) else {
        return;
    };
    assert!(scope.capabilities().calibration_record);
    let record = scope.calibration_record().unwrap();
    assert_eq!(record.len(), CALIBRATION_RECORD_LEN);
    assert_eq!(scope.calibration_record().unwrap(), record);
    assert!(scope.errors().unwrap().is_empty());
}

#[test]
fn connects_as_any_port() {
    let Some(simulator) = Simulator::start(&[]) else {
        return;
    };
    let mut scope = Instrument::connect_any(&simulator.address).unwrap();
    assert_eq!(scope.identity().model, "2D72");
    scope.set_time_scale(2e-3).unwrap();
    assert_eq!(scope.scope_settings().unwrap().time_scale, 2e-3);
    // The program of the device ends.
    assert!(!scope.is_closed());
    drop(simulator);
    std::thread::sleep(Duration::from_millis(100));
    assert!(scope.is_closed());
    assert!(matches!(
        scope.mode(),
        Err(InstrumentError::Scpi(ScpiError::Io(_)))
    ));
}

#[test]
fn no_connection_is_told_with_the_address() {
    // Nothing listens at this port, which is reserved. One that was free a
    // moment ago may be in use still by a process that another test starts.
    let address = "127.0.0.1:1";
    let Err(error) = Instrument::connect_any(address) else {
        panic!("connected to nothing");
    };
    assert!(error.to_string().contains(address));
}

/// On the way from one trapezoid to another the parts are never more than
/// a period together, and none is outside of what it was and what it is
/// to be.
#[test]
fn trapezoid_parts_in_order() {
    let steps = [0.0, 25.0, 50.0, 75.0, 100.0];
    let mut shapes = Vec::new();
    for rise in steps {
        for high in steps {
            for fall in steps {
                if rise + high + fall <= 100.0 {
                    shapes.push([rise, high, fall]);
                }
            }
        }
    }
    for &now in &shapes {
        for &new in &shapes {
            let mut parts = now;
            for part in super::trapezoid_order(now, new) {
                parts[part] = new[part];
                assert!(
                    parts.iter().sum::<f64>() <= 100.0,
                    "{now:?} to {new:?}: {parts:?}"
                );
            }
            assert_eq!(parts, new);
        }
    }
}
