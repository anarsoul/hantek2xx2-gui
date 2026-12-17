use super::*;
use crate::models::{VirtualSignal, VirtualWaveform};

/// A device that answers at once, with a square of 1 kHz from 0 V to 2 V
/// on channel 1 and a sine of 5 kHz and 1 V around 0.5 V on channel 2.
fn device(generator: bool) -> Instrument<VirtualScpi> {
    let mut device = if generator {
        VirtualScpi::new()
    } else {
        VirtualScpi::without_generator()
    };
    device.set_quick(true);
    let signal = |waveform, frequency, amplitude, offset| VirtualSignal {
        waveform,
        frequency,
        amplitude,
        offset,
        noise: 0.0,
    };
    device.set_signal(1, signal(VirtualWaveform::Square, 1000.0, 2.0, 1.0));
    device.set_signal(2, signal(VirtualWaveform::Sine, 5000.0, 1.0, 0.5));
    Instrument::new(device).unwrap()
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
    let with = device(true);
    assert_eq!(
        *with.identity(),
        Identity {
            family: Firmware::Hantek2xx2,
            model: "2D72".to_string(),
            generator: true,
            bandwidth_mhz: Some(70),
            serial_number: Some("VIRTUAL000000000-70".to_string()),
            firmware: "0.1.0".to_string(),
        }
    );
    let without = device(false);
    assert_eq!(without.identity().model, "2C72");
    assert!(!without.identity().generator);

    let unknown = Identity::parse("hantek2xx2-fw,2Cx2,0,0.2.0").unwrap();
    assert_eq!(unknown.bandwidth_mhz, None);
    assert_eq!(unknown.serial_number, None);
    assert_eq!(Identity::parse("RIGOL TECHNOLOGIES,DS1054Z,1,2"), None);
}

#[test]
fn reads_what_it_sets() {
    let mut scope = device(true);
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
    assert_eq!(roll.state, TriggerState::Roll);
    assert!(scope.errors().unwrap().is_empty());
}

/// The spectrum of the device, which a program that was not told of it
/// is to be able to read the settings of, and to leave.
#[test]
fn spectrum_mode() {
    let mut scope = device(true);
    scope.set_channel_on(2, true).unwrap();
    scope.set_time_mode(TimeMode::Fft).unwrap();
    let fft = scope.scope_settings().unwrap();
    assert_eq!(fft.time_mode, TimeMode::Fft);
    assert!(fft.channels[0].on && !fft.channels[1].on);
    // The captures are the samples, as in Y-T.
    assert_eq!(scope.frame().unwrap().channels.len(), 1);
    scope.set_time_mode(TimeMode::Main).unwrap();
    assert_eq!(scope.scope_settings().unwrap().time_mode, TimeMode::Main);
}

#[test]
fn captures() {
    let mut scope = device(true);
    // The capture that is held is of before the setting changed.
    std::thread::sleep(Duration::from_millis(100));
    scope.set_channel_on(2, true).unwrap();
    assert_eq!(scope.frame().unwrap().channels.len(), 1);
    let first = scope.frame().unwrap();
    assert_eq!(first.channels.len(), 2);
    let one = first.channel(1).unwrap();
    assert_eq!(one.points.len(), DEPTH);
    let volts: Vec<f64> = one.points.iter().map(|&p| one.preamble.volts(p)).collect();
    let low = volts.iter().copied().fold(f64::MAX, f64::min);
    let high = volts.iter().copied().fold(f64::MIN, f64::max);
    assert!(close(low, 0.0) && close(high, 2.0), "{low} {high}");
    // The trigger is at 0 s, the middle of the capture, or a sample or two
    // before that.
    let before = one.preamble.seconds(1536) / one.preamble.x_increment;
    assert!((-0.01..2.01).contains(&before), "{before}");
    let second = scope.frame().unwrap();
    assert_ne!(second.sequence, first.sequence);
    assert_eq!(scope.trigger_state().unwrap(), TriggerState::Triggered);

    // Stopped, the capture that is held, every time.
    scope.stop().unwrap();
    assert_eq!(scope.trigger_state().unwrap(), TriggerState::Stopped);
    let held = scope.frame().unwrap();
    assert_eq!(scope.frame().unwrap(), held);

    // No trigger, no frame: until one is forced.
    scope.set_trigger_source(2).unwrap();
    scope.set_trigger_level(1.5).unwrap();
    scope.set_sweep(Sweep::Normal).unwrap();
    scope.run().unwrap();
    assert_eq!(code(scope.frame()), -230);
    scope.force_trigger().unwrap();
    assert_ne!(scope.frame().unwrap().sequence, held.sequence);

    scope.single().unwrap();
    scope.force_trigger().unwrap();
    scope.frame().unwrap();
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

#[test]
fn whole_captures_whatever_another_program_left() {
    let mut device = VirtualScpi::new();
    device.set_quick(true);
    device.write_all(b"WAV:STAR 2000;WAV:STOP 2500\n").unwrap();
    let mut scope = Instrument::new(device).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let frame = scope.frame().unwrap();
    assert_eq!(frame.channel(1).unwrap().points.len(), DEPTH);
    assert!(scope.is_complete(&frame));
}

#[test]
fn late_reply_is_not_the_next() {
    let mut scope = device(true);
    scope.scpi().port_mut().set_quick(false);
    // The auto set takes its time: too long for this.
    let result = scope.ask(|scpi| scpi.command_within("AUT", Duration::from_millis(50)));
    assert!(matches!(
        result,
        Err(InstrumentError::Scpi(ScpiError::Timeout))
    ));
    std::thread::sleep(Duration::from_millis(1700));
    // Its reply is there by now, and is not taken for the state.
    assert_eq!(scope.trigger_state().unwrap(), TriggerState::Triggered);
}

#[test]
fn modes_and_remote() {
    let mut scope = device(true);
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
    let mut meter = device(true);
    assert_eq!(code(meter.dmm_reading()), -230);
    meter.set_mode(Mode::Multimeter).unwrap();
    for &function in meter.capabilities().dmm_functions {
        meter.set_dmm_function(function).unwrap();
        assert_eq!(meter.dmm_function().unwrap(), function);
    }
    meter.set_dmm_function(DmmFunction::DcMillivolts).unwrap();
    assert_eq!(meter.dmm_next_value().unwrap(), Some(0.125));
    assert_eq!(meter.dmm_value().unwrap(), Some(0.125));
    let reading = meter.dmm_reading().unwrap();
    assert_eq!(
        reading,
        DmmReading {
            digits: Some(1250),
            negative: false,
            decimals: 1,
            places: 4,
            leading_zeros: true,
            prefix: -3,
            unit: "V".to_string(),
            flags: vec!["DC".to_string(), "AUTO".to_string()],
        }
    );
    assert!(close(reading.value().unwrap(), 0.125));
    assert!(reading.has("DC") && !reading.has("HOLD"));
    let statistics = meter.dmm_statistics().unwrap();
    assert!(statistics.count >= 1 && statistics.sequence >= statistics.count);
    assert_eq!(
        statistics.values,
        Some(DmmExtremes {
            min: 0.125,
            max: 0.125,
            mean: 0.125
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
    let mut generator = device(true);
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
    // Amplitude and offset together are 2.5 V at the most.
    assert_eq!(code(generator.set_amplitude(2.5)), -222);
    assert_eq!(code(generator.set_trapezoid(50.0, 50.0, 50.0)), -222);

    // A model without one has the test signal only.
    let mut without = device(false);
    assert!(!without.generator_present().unwrap());
    without.set_frequency(5000.0).unwrap();
    without.set_duty_cycle(25.0).unwrap();
    assert_eq!(without.signal().unwrap(), (5000.0, 25.0));
    assert_eq!(without.generator_settings().unwrap().frequency, 5000.0);
    assert_eq!(code(without.set_waveform(Waveform::Sine)), -241);
    assert!(without.errors().unwrap().is_empty());
}

#[test]
fn highest_sample_rate() {
    let mut scope = device(true);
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
    let frame = scope.frame().unwrap();
    assert_eq!(frame.channels[0].preamble.x_increment, 5e-9);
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
    let mut scope = device(true);
    assert!(scope.capabilities().interleave);
    scope.set_time_scale(50e-9).unwrap();
    let on = scope.scope_settings().unwrap();
    assert_eq!((on.interleave, on.sample_rate), (Some(true), 200e6));
    scope.set_interleave(false).unwrap();
    let off = scope.scope_settings().unwrap();
    assert_eq!((off.interleave, off.sample_rate), (Some(false), 100e6));
}

/// The virtual device on a TCP port of this computer, for one connection:
/// what `hantek2xx2_sim` is. Returns its address.
fn virtual_on_tcp() -> String {
    use std::io::ErrorKind;
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(1)))
            .unwrap();
        let mut device = VirtualScpi::new();
        device.set_quick(true);
        let mut buffer = [0; 4096];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => return,
                Ok(count) => device.write_all(&buffer[..count]).unwrap(),
                Err(error)
                    if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {}
                Err(_) => return,
            }
            while let Ok(count) = device.read(&mut buffer) {
                if count == 0 || stream.write_all(&buffer[..count]).is_err() {
                    break;
                }
            }
        }
    });
    address
}

#[test]
fn connects_over_tcp_as_any_port() {
    let mut scope = Instrument::connect_any(&virtual_on_tcp()).unwrap();
    assert_eq!(scope.identity().model, "2D72");
    assert!(scope.virtual_device().is_none());
    scope.set_time_scale(2e-3).unwrap();
    assert_eq!(scope.scope_settings().unwrap().time_scale, 2e-3);
}

#[test]
fn no_connection_is_told_with_the_address() {
    // A port that nothing listens at: it was free a moment ago.
    let address = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().to_string()
    };
    let Err(error) = Instrument::connect_any(&address) else {
        panic!("connected to nothing");
    };
    assert!(error.to_string().contains(&address));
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
