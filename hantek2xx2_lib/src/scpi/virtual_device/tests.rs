use super::*;
use crate::models::VirtualWaveform;
use crate::scpi::{DeviceError, Scpi, ScpiError};

const TIMEOUT: Duration = Duration::from_secs(3);

/// A signal without noise.
fn quiet(waveform: VirtualWaveform, frequency: f64, amplitude: f64, offset: f64) -> VirtualSignal {
    VirtualSignal {
        waveform,
        frequency,
        amplitude,
        offset,
        noise: 0.0,
    }
}

/// A virtual device that takes no time for what it need not, with a
/// square wave of 1 kHz from 0 V to 2 V on channel 1, as the test signal
/// is, and a sine of 5 kHz and 1 V around 0.5 V on channel 2.
fn connect(device: VirtualScpi) -> Scpi<VirtualScpi> {
    let mut device = device;
    device.set_quick(true);
    device.set_signal(1, quiet(VirtualWaveform::Square, 1000.0, 2.0, 1.0));
    device.set_signal(2, quiet(VirtualWaveform::Sine, 5000.0, 1.0, 0.5));
    Scpi::new(device, TIMEOUT)
}

fn scope() -> Scpi<VirtualScpi> {
    connect(VirtualScpi::new())
}

/// The code of the error a command or a query failed with.
fn code<V: std::fmt::Debug>(result: Result<V, ScpiError>) -> i32 {
    match result {
        Err(ScpiError::Device(DeviceError { code, .. })) => code,
        other => panic!("no error of the device: {other:?}"),
    }
}

/// What `WAV:PRE?` answers.
#[derive(Debug)]
struct Preamble {
    points: usize,
    x_increment: f64,
    x_origin: f64,
    y_increment: f64,
    y_origin: f64,
    y_reference: f64,
}

fn preamble(scpi: &mut Scpi<VirtualScpi>) -> Preamble {
    let reply = scpi.query_text("WAV:PRE?").unwrap();
    let fields: Vec<f64> = reply.split(',').map(|f| f.parse().unwrap()).collect();
    assert_eq!(fields.len(), 10, "{reply}");
    // A byte a point, raw, one capture, no reference of the time.
    assert_eq!(
        (fields[0], fields[1], fields[3], fields[6]),
        (0.0, 0.0, 1.0, 0.0)
    );
    Preamble {
        points: fields[2] as usize,
        x_increment: fields[4],
        x_origin: fields[5],
        y_increment: fields[7],
        y_origin: fields[8],
        y_reference: fields[9],
    }
}

/// The capture of a channel, in volts.
fn volts(scpi: &mut Scpi<VirtualScpi>, channel: usize) -> (Preamble, Vec<f64>) {
    scpi.command(&format!("WAV:SOUR CHAN{channel}")).unwrap();
    let preamble = preamble(scpi);
    let data = scpi.query_block("WAV:DATA?").unwrap();
    assert_eq!(data.len(), preamble.points);
    let volts = data
        .iter()
        .map(|&b| (f64::from(b) - preamble.y_origin - preamble.y_reference) * preamble.y_increment)
        .collect();
    (preamble, volts)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1e-12)
}

#[test]
fn tells_what_it_is() {
    let mut scpi = scope();
    assert_eq!(
        scpi.query("*IDN?").unwrap(),
        "hantek2xx2-fw,2D72,VIRTUAL000000000-70,0.1.0"
    );
    assert!(scpi.query_bool("SYST:AWG:PRES?").unwrap());
    assert_eq!(scpi.query("SYST:MODE?").unwrap(), "SCOP");
    assert_eq!(scpi.query_i64("ACQ:MDEP?").unwrap(), 3072);
    let mut scpi = connect(VirtualScpi::without_generator());
    assert!(!scpi.query_bool("SYST:AWG:PRES?").unwrap());
}

/// The example of `docs/scpi.md`.
#[test]
fn captures_the_test_signal() {
    let mut scpi = scope();
    scpi.command("*RST").unwrap();
    scpi.command("CHAN1:SCAL 0.5;TIM:SCAL 1e-3").unwrap();
    scpi.command("TRIG:EDGE:SOUR CHAN1;TRIG:EDGE:LEV 1")
        .unwrap();
    scpi.command("SING").unwrap();
    assert_eq!(scpi.query("*OPC?").unwrap(), "1");
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "STOP");
    let (preamble, volts) = volts(&mut scpi, 1);
    assert!(scpi.errors().unwrap().is_empty());

    // 100 samples to a division, the trigger in the middle, at 0 s.
    assert_eq!(preamble.points, 3072);
    assert!(close(preamble.x_increment, 1e-5), "{preamble:?}");
    // The edge is at sample 1536 or the one before, as it came against
    // the clock of the samples.
    let edge = (-preamble.x_origin / preamble.x_increment).round() as usize;
    assert!((1535..=1536).contains(&edge), "{preamble:?}");
    assert!(close(preamble.y_increment, 0.02), "{preamble:?}");
    assert_eq!((preamble.y_origin, preamble.y_reference), (0.0, 128.0));
    // From 0 V to 2 V, rising through 1 V at the trigger.
    assert!(volts.iter().all(|&v| close(v, 0.0) || close(v, 2.0)));
    assert!(close(volts[edge - 1], 0.0) && close(volts[edge], 2.0));
    // 1 kHz is 100 samples: an edge every 50.
    let edges = volts.windows(2).filter(|w| w[0] != w[1]).count();
    assert!((60..=62).contains(&edges), "{edges}");

    // Read again, it is the same capture.
    let (_, again) = self::volts(&mut scpi, 1);
    assert_eq!(volts, again);
    // After `SING` the sweep stays single: `RUN` takes one more.
    assert_eq!(scpi.query("TRIG:SWE?").unwrap(), "SING");
    scpi.command("RUN").unwrap();
    assert_eq!(scpi.query("*OPC?").unwrap(), "1");
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "STOP");
}

#[test]
fn keeps_what_it_is_set_to() {
    let mut scpi = scope();
    // The settings of power-on.
    assert_eq!(
        scpi.query("CHAN1:DISP?;CHAN2:DISP?;CHAN1:COUP?;CHAN1:SCAL?;TIM:SCAL?")
            .unwrap(),
        "1;0;DC;5.0e-01;1.0e-03"
    );
    assert_eq!(
        scpi.query("TRIG:SWE?;TRIG:EDGE:SOUR?;TRIG:EDGE:SLOP?;TRIG:EDGE:LEV?")
            .unwrap(),
        "AUTO;CHAN1;POS;1.0e+00"
    );
    assert_eq!(scpi.query("ACQ:SRAT?").unwrap(), "1.0e+05");

    // Values between two steps go to the nearest, as a ratio.
    scpi.command("CHAN1:SCAL 0.3").unwrap();
    assert_eq!(scpi.query_f64("CHAN1:SCAL?").unwrap(), 0.2);
    scpi.command("chan1:scale 400mV").unwrap();
    assert_eq!(scpi.query_f64("CHAN1:SCAL?").unwrap(), 0.5);
    scpi.command("TIM:SCAL 3 us").unwrap();
    assert_eq!(scpi.query("TIM:SCAL?").unwrap(), "2.0e-06");
    scpi.command("TIM:SCAL 1000").unwrap();
    assert_eq!(scpi.query_f64("TIM:SCAL?").unwrap(), 500.0);
    // Below 1 us/div one channel alone is sampled twice as fast.
    scpi.command("TIM:SCAL 500 ns").unwrap();
    assert_eq!(scpi.query_f64("ACQ:SRAT?").unwrap(), 200e6);
    scpi.command("TIM:SCAL 200 ns").unwrap();
    // The limit is on at first.
    assert_eq!(scpi.query("ACQ:SRAT?;ACQ:SRAT:LIM?").unwrap(), "2.0e+08;1");
    scpi.command("ACQ:SRAT:LIM OFF").unwrap();
    assert_eq!(scpi.query_f64("ACQ:SRAT?").unwrap(), 250e6);
    scpi.command("CHAN2:DISP ON").unwrap();
    assert_eq!(scpi.query_f64("ACQ:SRAT?").unwrap(), 125e6);
    scpi.command("TIM:SCAL 1 ms").unwrap();

    // The position is kept in divisions. The trigger level keeps its
    // voltage when its channel is moved or gets another V/div, up to four
    // divisions from the middle: the 1 V of before stopped at 0.8 V at
    // 200 mV/div.
    scpi.command("CHAN1:OFFS 1").unwrap();
    assert_eq!(scpi.query_f64("CHAN1:OFFS?").unwrap(), 1.0);
    assert_eq!(scpi.query_f64("TRIG:EDGE:LEV?").unwrap(), 0.8);
    scpi.command("CHAN1:PROB 10").unwrap();
    assert_eq!(
        scpi.query("CHAN1:PROB?;CHAN1:SCAL?;CHAN1:OFFS?").unwrap(),
        "10;5.0e+00;1.0e+01"
    );
    scpi.command("TRIG:EDGE:LEV -10").unwrap();
    assert_eq!(scpi.query_f64("TRIG:EDGE:LEV?").unwrap(), -10.0);
    scpi.command("CHAN1:OFFS 0").unwrap();
    assert_eq!(scpi.query_f64("TRIG:EDGE:LEV?").unwrap(), -10.0);
    scpi.command("CHAN1:SCAL 10").unwrap();
    assert_eq!(scpi.query_f64("TRIG:EDGE:LEV?").unwrap(), -10.0);
    scpi.command("CHAN1:SCAL 5").unwrap();
    assert_eq!(scpi.query_f64("TRIG:EDGE:LEV?").unwrap(), -10.0);

    scpi.command("TIM:OFFS 2ms").unwrap();
    assert_eq!(scpi.query_f64("TIM:OFFS?").unwrap(), 2e-3);
    scpi.command("CHAN2:COUP AC;TRIG:EDGE:SOUR CHAN2;TRIG:EDGE:SLOP RFAL;TRIG:SWE NORM")
        .unwrap();
    assert_eq!(
        scpi.query("CHAN2:COUP?;TRIG:EDGE:SOUR?;TRIG:EDGE:SLOP?;TRIG:SWE?")
            .unwrap(),
        "AC;CHAN2;RFAL;NORM"
    );
    // The trigger goes to the other channel when its own is turned off.
    scpi.command("CHAN2:DISP OFF").unwrap();
    assert_eq!(scpi.query("TRIG:EDGE:SOUR?").unwrap(), "CHAN1");

    scpi.command("*RST").unwrap();
    assert_eq!(
        scpi.query("CHAN1:SCAL?;CHAN1:PROB?;TIM:SCAL?;TIM:OFFS?;TRIG:SWE?")
            .unwrap(),
        "5.0e-01;1;1.0e-03;0.0e+00;AUTO"
    );
}

#[test]
fn refuses_what_the_firmware_refuses() {
    let mut scpi = scope();
    assert_eq!(code(scpi.command("NONSENSE 1")), -113);
    assert_eq!(code(scpi.command("*IDN")), -113);
    assert_eq!(code(scpi.query_text("RUN?")), -113);
    assert_eq!(code(scpi.command("CHAN3:DISP ON")), -114);
    assert_eq!(code(scpi.command("TIM:SCAL")), -109);
    assert_eq!(code(scpi.command("TIM:SCAL fast")), -104);
    assert_eq!(code(scpi.command("TIM:SCAL 1 parsec")), -131);
    assert_eq!(code(scpi.command("TIM:SCAL 0")), -222);
    assert_eq!(code(scpi.command("CHAN1:DISP OFF")), -221);
    assert_eq!(code(scpi.command("CHAN1:PROB 3")), -224);
    assert_eq!(code(scpi.command("CHAN1:COUP HF")), -224);
    assert_eq!(code(scpi.command("CHAN1:OFFS 100")), -222);
    assert_eq!(code(scpi.command("TRIG:EDGE:LEV 2.5")), -222);
    assert_eq!(code(scpi.command("TRIG:EDGE:SOUR CHAN2")), -221);
    assert_eq!(code(scpi.command("TIM:OFFS 1")), -222);
    assert_eq!(code(scpi.command("ACQ:ROLL ON")), -221);
    assert_eq!(code(scpi.command("WAV:STAR 0")), -222);
    assert_eq!(code(scpi.command("WAV:FORM WORD")), -224);
    // Nothing was changed by any of them.
    assert_eq!(
        scpi.query("CHAN1:DISP?;CHAN1:PROB?;TIM:SCAL?").unwrap(),
        "1;1;1.0e-03"
    );

    // A query that fails answers `NAN`, in its place of the line.
    assert_eq!(
        scpi.query("CHAN1:DISP?;CHAN3:DISP?;CHAN2:DISP?").unwrap(),
        "1;NAN;0"
    );
    assert_eq!(
        scpi.query("SYST:ERR?").unwrap(),
        "-114,\"Header suffix out of range\""
    );
    assert_eq!(scpi.query("SYST:ERR?").unwrap(), "0,\"No error\"");

    // A line of more than 128 characters is not executed.
    let long = format!("CHAN1:SCAL 1{}\n", " ".repeat(LINE));
    scpi.port_mut().write_all(long.as_bytes()).unwrap();
    assert_eq!(scpi.next_error().unwrap().unwrap().code, -223);
    assert_eq!(scpi.query_f64("CHAN1:SCAL?").unwrap(), 0.5);
}

#[test]
fn error_queue_and_status() {
    let mut scpi = scope();
    assert_eq!(scpi.query("*STB?;*ESR?").unwrap(), "0;0");
    scpi.send("NONSENSE").unwrap();
    scpi.send("CHAN1:DISP OFF").unwrap();
    // The queue is not empty, and there are events.
    assert_eq!(scpi.query_i64("*STB?").unwrap(), 4 | 32);
    // A command error and an execution error; reading clears them.
    assert_eq!(scpi.query_i64("*ESR?").unwrap(), 32 | 16);
    assert_eq!(scpi.query_i64("*ESR?").unwrap(), 0);
    let codes: Vec<i32> = scpi.errors().unwrap().iter().map(|e| e.code).collect();
    assert_eq!(codes, [-113, -221]);

    // The queue holds 8; the last says that more were lost.
    for _ in 0..10 {
        scpi.send("NONSENSE").unwrap();
    }
    let codes: Vec<i32> = scpi.errors().unwrap().iter().map(|e| e.code).collect();
    assert_eq!(codes, [-113, -113, -113, -113, -113, -113, -113, -350]);

    scpi.send("NONSENSE").unwrap();
    scpi.send("*CLS").unwrap();
    assert_eq!(
        scpi.query("*STB?;*ESR?;SYST:ERR?").unwrap(),
        "0;0;0,\"No error\""
    );

    // `*OPC` sets its bit once no single sweep runs.
    scpi.send("*OPC").unwrap();
    assert_eq!(scpi.query_i64("*ESR?").unwrap(), 1);
}

#[test]
fn both_channels_of_one_capture() {
    let mut scpi = scope();
    scpi.command("CHAN2:DISP ON;CHAN2:SCAL 0.2;CHAN2:OFFS -0.4")
        .unwrap();
    scpi.command("TRIG:EDGE:SOUR CHAN2;TRIG:EDGE:LEV 0.5;TRIG:EDGE:SLOP NEG")
        .unwrap();
    scpi.command("TIM:SCAL 100us;SING").unwrap();
    assert_eq!(scpi.query("*OPC?").unwrap(), "1");
    let (first, square) = volts(&mut scpi, 1);
    let (second, sine) = volts(&mut scpi, 2);
    assert_eq!(first.x_origin, second.x_origin);
    assert_eq!(first.x_increment, 1e-6);
    // At its two levels, but for a sample that an edge has not ended at:
    // the input takes some 14 ns for an edge, and the samples, 1 us
    // apart, begin whenever the clock has it. One of an edge at the most,
    // and the edges are 500 samples apart.
    let on_edges: Vec<usize> = (0..square.len())
        .filter(|&at| !close(square[at], 0.0) && !close(square[at], 2.0))
        .collect();
    assert!(
        on_edges
            .iter()
            .all(|&at| square[at] > 0.0 && square[at] < 2.0),
        "{on_edges:?}"
    );
    assert!(
        on_edges.windows(2).all(|pair| pair[1] - pair[0] >= 499),
        "{on_edges:?}"
    );
    // A sine of 1 V around 0.5 V, falling through 0.5 V at the trigger.
    assert_eq!((second.y_increment, second.y_origin), (0.008, -50.0));
    let (low, high) = sine.iter().fold((f64::MAX, f64::MIN), |(low, high), &v| {
        (low.min(v), high.max(v))
    });
    assert!(
        (low - 0.0).abs() < 0.01 && (high - 1.0).abs() < 0.01,
        "{low} {high}"
    );
    let edge = (-second.x_origin / second.x_increment).round() as usize;
    assert!((1534..=1536).contains(&edge), "{second:?}");
    assert!(sine[edge - 1] > 0.5 && sine[edge + 1] < 0.5);

    // A part of it.
    scpi.command("WAV:STAR 101;WAV:STOP 200").unwrap();
    let part = scpi.query_frame_within(TIMEOUT).unwrap();
    let part = part.channel(2).unwrap();
    assert_eq!(part.preamble.points, 100);
    assert!(close(part.preamble.x_origin, second.x_origin + 100e-6));
    let few: Vec<f64> = part
        .points
        .iter()
        .map(|&p| part.preamble.volts(p))
        .collect();
    assert_eq!(few[..], sine[100..200]);
    assert_eq!(scpi.query_block("WAV:DATA?").unwrap(), part.points);
    // The preamble of `WAV:PRE?` is still that of the whole.
    assert_eq!(preamble(&mut scpi).points, 3072);
    assert_eq!(
        scpi.query("WAV:STAR?;WAV:STOP?;WAV:SOUR?").unwrap(),
        "101;200;CHAN2"
    );
    scpi.command("WAV:STAR 1;WAV:STOP 3072").unwrap();

    // A channel that was off when the capture was taken has none.
    scpi.command("CHAN1:DISP OFF;SING").unwrap();
    scpi.query("*OPC?").unwrap();
    scpi.command("WAV:SOUR CHAN1").unwrap();
    assert_eq!(code(scpi.query_text("WAV:PRE?")), -230);
    assert_eq!(code(scpi.query_block("WAV:DATA?")), -230);
    // The capture that is held is of the settings it was taken with.
    scpi.command("CHAN1:DISP ON;CHAN2:SCAL 1").unwrap();
    assert_eq!(code(scpi.query_block("WAV:DATA?")), -230);
    let (held, _) = volts(&mut scpi, 2);
    assert_eq!(held.y_increment, 0.008);
}

#[test]
fn coupling_and_probe() {
    let mut scpi = scope();
    // What an auto sweep has of the signal after a while.
    let capture_after = |scpi: &mut Scpi<VirtualScpi>, set: &str, millis: u64| {
        scpi.command(set).unwrap();
        scpi.command("TRIG:SWE AUTO;RUN").unwrap();
        std::thread::sleep(Duration::from_millis(millis));
        scpi.command("STOP").unwrap();
        let (_, volts) = volts(scpi, 1);
        volts.iter().fold((f64::MAX, f64::MIN), |(low, high), &v| {
            (low.min(v), high.max(v))
        })
    };
    let capture = |scpi: &mut Scpi<VirtualScpi>, set: &str| capture_after(scpi, set, 150);
    assert_eq!(capture(&mut scpi, "CHAN1:COUP DC"), (0.0, 2.0));
    // AC coupling takes the mean away, and GND the signal: without a
    // trigger the auto sweep captures all the same, after a while.
    assert_eq!(capture(&mut scpi, "CHAN1:COUP AC"), (-1.0, 1.0));
    assert_eq!(capture_after(&mut scpi, "CHAN1:COUP GND", 900), (0.0, 0.0));
    // The signals are volts at the tip of the probe.
    scpi.command("CHAN1:COUP DC;CHAN1:PROB 10").unwrap();
    assert_eq!(scpi.query_f64("CHAN1:SCAL?").unwrap(), 5.0);
    // The level kept its voltage of 10 V up to the edge of the screen,
    // 4 V, above the signal.
    let (low, high) = capture(&mut scpi, "CHAN1:SCAL 1;TRIG:EDGE:LEV 1");
    assert!(close(low, 0.0) && close(high, 2.0), "{low} {high}");
}

#[test]
fn waits_for_a_trigger() {
    let mut scpi = scope();
    let nothing = quiet(VirtualWaveform::Off, 0.0, 0.0, 0.0);
    let square = scpi.port_mut().signal(1).unwrap();
    scpi.port_mut().set_signal(1, nothing);
    scpi.command("TRIG:SWE NORM").unwrap();
    // No capture yet.
    assert_eq!(code(scpi.query_block("WAV:DATA?")), -230);
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "WAIT");
    assert_eq!(code(scpi.query_block("WAV:DATA?")), -230);

    // `*OPC?` does not time out by itself. A line that is sent meanwhile
    // ends it, and is executed then.
    scpi.command("SING").unwrap();
    scpi.set_timeout(Duration::from_millis(100));
    assert!(matches!(scpi.query("*OPC?"), Err(ScpiError::Timeout)));
    scpi.set_timeout(TIMEOUT);
    assert_eq!(scpi.query("STOP;TRIG:STAT?").unwrap(), "0");
    assert_eq!(scpi.query("").unwrap(), "STOP");
    // `*WAI` holds back what follows: the port is opened anew.
    scpi.command("SING").unwrap();
    scpi.send("*WAI").unwrap();
    scpi.set_timeout(Duration::from_millis(100));
    assert!(matches!(scpi.query("TRIG:STAT?"), Err(ScpiError::Timeout)));
    scpi.port_mut().reopen();
    scpi.discard_input(Duration::from_millis(10)).unwrap();
    scpi.set_timeout(TIMEOUT);
    scpi.command("STOP").unwrap();
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "STOP");

    // A capture without a trigger, when asked for: not while stopped.
    assert_eq!(code(scpi.command("TFOR")), -221);
    scpi.command("TRIG:SWE NORM;RUN").unwrap();
    scpi.command("TFOR").unwrap();
    assert_eq!(scpi.query_frame_within(TIMEOUT).unwrap().channels.len(), 1);
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "AUTO");
    scpi.command("SING;TRIG:FORC").unwrap();
    assert_eq!(scpi.query("*OPC?").unwrap(), "1");

    // An auto sweep captures without a trigger, and says so: not at
    // once, on a device `WAIT` was seen after 0.5 s and `AUTO` after 1 s.
    scpi.command("TRIG:SWE AUTO;RUN").unwrap();
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "WAIT");
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "AUTO");
    scpi.port_mut().set_signal(1, square);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "TD");
    assert_eq!(scpi.query_block("WAV:DATA?").unwrap().len(), 3072);
}

#[test]
fn scan_and_roll() {
    let mut scpi = scope();
    // A capture of the test signal first.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "TD");
    // Slow enough for 1000 samples a second.
    scpi.port_mut()
        .set_signal(1, quiet(VirtualWaveform::Square, 5.0, 2.0, 1.0));
    // From 100 ms/div on a capture is given while it is taken, once the
    // trigger came: what is left of the trigger and a point every 1 ms,
    // read four times a second. Until then there is the capture before.
    scpi.command("TIM:SCAL 0.1;TRIG:SWE NORM").unwrap();
    assert_eq!(scpi.query_f64("ACQ:SRAT?").unwrap(), 1000.0);
    std::thread::sleep(Duration::from_millis(300));
    let before = preamble(&mut scpi);
    assert_eq!(before.points, 3072);
    assert!(close(before.x_increment, 1e-5), "{before:?}");
    let sequence = scpi.query_i64("WAV:SEQ?").unwrap();
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "TD");
    let first = preamble(&mut scpi);
    assert!((632..1300).contains(&first.points), "{first:?}");
    // The edge is at sample 632 or the one before.
    assert!((-0.6325..-0.6305).contains(&first.x_origin), "{first:?}");
    assert_ne!(scpi.query_i64("WAV:SEQ?").unwrap(), sequence);
    std::thread::sleep(Duration::from_millis(300));
    let later = preamble(&mut scpi);
    assert!(later.points >= first.points + 250, "{later:?}");
    // Stopped, it stays as it is.
    scpi.command("STOP").unwrap();
    let stopped = preamble(&mut scpi);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(preamble(&mut scpi).points, stopped.points);
    assert_eq!(scpi.query_block("WAV:DATA?").unwrap().len(), stopped.points);

    // The roll has no trigger: the newest point is one before 0 s.
    scpi.command("ACQ:ROLL ON;RUN").unwrap();
    assert_eq!(scpi.query("ACQ:ROLL?;TIM:MODE?").unwrap(), "1;ROLL");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "RUN");
    let roll = preamble(&mut scpi);
    assert!((250..=500).contains(&roll.points), "{roll:?}");
    assert!(
        close(roll.x_origin, -(roll.points as f64) * 1e-3),
        "{roll:?}"
    );
    // A faster time base turns it off.
    scpi.command("TIM:SCAL 1ms").unwrap();
    assert_eq!(scpi.query("ACQ:ROLL?;TIM:MODE?").unwrap(), "0;MAIN");

    // X-Y turns both channels on, and turning one off ends it.
    scpi.command("TIM:MODE XY").unwrap();
    assert_eq!(scpi.query("TIM:MODE?;CHAN2:DISP?").unwrap(), "XY;1");
    scpi.command("CHAN2:DISP OFF").unwrap();
    assert_eq!(scpi.query("TIM:MODE?").unwrap(), "MAIN");
}

/// The trigger is not at the same sample in every capture: a program that
/// takes it to be is wrong with a device.
#[test]
fn the_trigger_moves() {
    for (set, samples) in [
        // 100 kS/s, 20 MS/s, 100 MS/s and 200 MS/s.
        ("TIM:SCAL 1e-3", 1534..=1536),
        ("TIM:SCAL 5e-6", 1533..=1536),
        ("CHAN2:DISP ON;TIM:SCAL 5e-7", 1534..=1535),
        ("TIM:SCAL 5e-7", 1533..=1535),
    ] {
        let mut scpi = scope();
        scpi.port_mut()
            .set_signal(1, quiet(VirtualWaveform::Square, 1003.0, 2.0, 1.0));
        scpi.command(set).unwrap();
        scpi.command("SYST:REM ON").unwrap();
        scpi.query_frame_within(TIMEOUT).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..25 {
            let frame = scpi.query_frame_within(TIMEOUT).unwrap();
            let one = &frame.channels[0];
            let edge = (-one.preamble.x_origin / one.preamble.x_increment).round() as usize;
            // Wherever it is, the preamble tells where the edge is.
            let volts = |at: usize| one.preamble.volts(one.points[at]);
            assert!(volts(edge - 2) < 1.0 && volts(edge + 2) > 1.0, "{set}");
            seen.insert(edge);
        }
        assert!(seen.len() >= 2, "{set}: {seen:?}");
        assert!(
            seen.iter().all(|at| samples.contains(at)),
            "{set}: {seen:?}"
        );
    }
}

/// The hysteresis is kept from one look at the device to the next: a slow
/// signal takes longer through it than a program takes to ask again.
#[test]
fn a_slow_signal_triggers_while_it_is_asked_often() {
    let mut scpi = scope();
    scpi.port_mut()
        .set_signal(1, quiet(VirtualWaveform::Sine, 2.0, 2.0, 1.0));
    scpi.command("TRIG:SWE NORM;TIM:SCAL 1e-3").unwrap();
    let sequence = scpi.query_i64("WAV:SEQ?").unwrap();
    let began = Instant::now();
    while scpi.query_i64("WAV:SEQ?").unwrap() == sequence {
        assert!(began.elapsed() < TIMEOUT, "no trigger");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// An auto sweep waits half a second at the slow time bases, not the time
/// of a capture, and sees a signal that is much faster than the samples.
#[test]
fn auto_sweep_at_a_slow_time_base() {
    // 100 ms/div with the trigger at the left edge: 32 samples and 32 ms
    // before it. 1 kHz is the same at each of the 1000 samples a second.
    for (waveform, state) in [
        (VirtualWaveform::Off, "AUTO"),
        (VirtualWaveform::Square, "TD"),
    ] {
        let mut scpi = scope();
        scpi.port_mut()
            .set_signal(1, quiet(waveform, 1000.0, 2.0, 1.0));
        scpi.command("TIM:SCAL 0.1;TIM:OFFS 0.6").unwrap();
        let sequence = scpi.query_i64("WAV:SEQ?").unwrap();
        let began = Instant::now();
        while scpi.query_i64("WAV:SEQ?").unwrap() == sequence {
            assert!(began.elapsed() < Duration::from_millis(1500), "{state}");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(scpi.query("TRIG:STAT?").unwrap(), state);
        if state == "AUTO" {
            assert!(began.elapsed() > Duration::from_millis(500));
        }
    }
}

#[test]
fn auto_set_finds_the_signal() {
    let mut scpi = scope();
    scpi.port_mut()
        .set_signal(1, quiet(VirtualWaveform::Sine, 5000.0, 0.2, 0.0));
    scpi.command("TRIG:SWE NORM;AUT").unwrap();
    // 0.2 V on six divisions at the most, three periods of 200 us on
    // twelve, the trigger half way up.
    assert_eq!(
        scpi.query("CHAN1:SCAL?;CHAN1:OFFS?;TIM:SCAL?;TRIG:EDGE:LEV?;TRIG:SWE?")
            .unwrap(),
        "5.0e-02;0.0e+00;5.0e-05;0.0e+00;AUTO"
    );
    // Both channels: three divisions each, channel 1 above channel 2.
    scpi.command("CHAN2:DISP ON;AUT").unwrap();
    assert_eq!(
        scpi.query("CHAN1:SCAL?;CHAN2:SCAL?").unwrap(),
        "1.0e-01;5.0e-01"
    );
    assert_eq!(scpi.query_f64("CHAN1:OFFS?").unwrap(), 0.2);
    assert_eq!(scpi.query_f64("CHAN2:OFFS?").unwrap(), -1.5);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(scpi.query("TRIG:STAT?").unwrap(), "TD");

    // No signal on a channel that is on: nothing is changed.
    scpi.command("CHAN2:DISP OFF").unwrap();
    scpi.port_mut()
        .set_signal(1, quiet(VirtualWaveform::Off, 0.0, 0.0, 0.0));
    assert_eq!(code(scpi.command("AUT")), 100);
    assert_eq!(
        scpi.query("CHAN1:SCAL?;TIM:SCAL?").unwrap(),
        "1.0e-01;5.0e-05"
    );
}

#[test]
fn generator() {
    let mut scpi = scope();
    assert_eq!(
        scpi.query("SOUR:FUNC?;SOUR:FREQ?;SOUR:VOLT?;SOUR:VOLT:OFFS?;SOUR:PULS:DCYC?;OUTP?")
            .unwrap(),
        "SQU;1000;2.0e+00;0.0e+00;50;0"
    );
    scpi.command("SOUR:FUNC SIN;SOUR:FREQ 2 kHz;SOUR:VOLT 1;SOUR:VOLT:OFFS 500mV;OUTP ON")
        .unwrap();
    assert_eq!(
        scpi.query("SOUR:FUNC?;SOUR:FREQ?;SOUR:VOLT?;SOUR:VOLT:OFFS?;OUTP?")
            .unwrap(),
        "SIN;2000;1.0e+00;5.0e-01;1"
    );
    // The amplitude and the offset together cannot exceed 2.5 V.
    assert_eq!(code(scpi.command("SOUR:VOLT 2.5")), -222);
    assert_eq!(code(scpi.command("SOUR:FREQ 30MHz")), -222);
    assert_eq!(code(scpi.command("SOUR:FUNC NOISE")), -224);
    // A frequency above the limit of the new waveform is set to it.
    scpi.command("SOUR:FREQ 20MHz;SOUR:FUNC RAMP").unwrap();
    assert_eq!(scpi.query("SOUR:FREQ?").unwrap(), "1000000");
    scpi.command("SOUR:FUNC:RAMP:SYMM 30;SOUR:TRAP:RISE 10;SOUR:TRAP:HIGH 60")
        .unwrap();
    assert_eq!(code(scpi.command("SOUR:TRAP:FALL 40")), -222);
    assert_eq!(
        scpi.query("SOUR:FUNC:RAMP:SYMM?;SOUR:TRAP:RISE?;SOUR:TRAP:HIGH?;SOUR:TRAP:FALL?")
            .unwrap(),
        "30;10;60;20"
    );

    // Its output on channel 2: a sine of 1 V peak around 0.5 V.
    scpi.command("SOUR:FUNC SIN;SOUR:FREQ 2kHz").unwrap();
    scpi.port_mut()
        .set_signal(2, quiet(VirtualWaveform::Generator, 0.0, 0.0, 0.0));
    scpi.command("CHAN2:DISP ON;CHAN2:SCAL 0.5;CHAN1:DISP OFF")
        .unwrap();
    scpi.command("TRIG:EDGE:LEV 0.5;TIM:SCAL 200us;SING")
        .unwrap();
    scpi.query("*OPC?").unwrap();
    let (_, sine) = volts(&mut scpi, 2);
    let (low, high) = sine.iter().fold((f64::MAX, f64::MIN), |(low, high), &v| {
        (low.min(v), high.max(v))
    });
    assert!(
        (low + 0.5).abs() < 0.03 && (high - 1.5).abs() < 0.03,
        "{low} {high}"
    );

    // The screen of the generator has the scope stand still; the output
    // stays as it is.
    scpi.command("SYST:MODE GEN").unwrap();
    assert_eq!(scpi.query("SYST:MODE?;OUTP?").unwrap(), "GEN;1");
    assert_eq!(code(scpi.command("RUN")), -221);
    scpi.command("SYST:MODE SCOP").unwrap();
    scpi.command("*RST").unwrap();
    assert_eq!(
        scpi.query("SOUR:FUNC?;SOUR:FREQ?;OUTP?").unwrap(),
        "SQU;1000;0"
    );
}

#[test]
fn test_signal_of_a_model_without_generator() {
    let mut scpi = connect(VirtualScpi::without_generator());
    // The queries answer what the output carries.
    assert_eq!(
        scpi.query("SOUR:FUNC?;SOUR:FREQ?;SOUR:VOLT?;SOUR:VOLT:OFFS?;SOUR:PULS:DCYC?;OUTP?")
            .unwrap(),
        "SQU;1000;1.0e+00;1.0e+00;50;1"
    );
    // The frequency and the duty cycle can be set, the rest not.
    scpi.command("SOUR:FREQ 10 kHz;SOUR:PULS:DCYC 25").unwrap();
    scpi.command("SOUR:FUNC SQU;OUTP ON").unwrap();
    assert_eq!(code(scpi.command("SOUR:VOLT 2")), -241);
    assert_eq!(code(scpi.command("SOUR:VOLT:OFFS 0")), -241);
    assert_eq!(code(scpi.command("SOUR:FUNC SIN")), -241);
    assert_eq!(code(scpi.command("OUTP OFF")), -241);
    assert_eq!(
        scpi.query("SOUR:FREQ?;SOUR:PULS:DCYC?;OUTP?").unwrap(),
        "10000;25;1"
    );

    // On channel 1: from 0 V to 2 V, a quarter of the time high.
    scpi.port_mut()
        .set_signal(1, quiet(VirtualWaveform::Generator, 0.0, 0.0, 0.0));
    scpi.command("TIM:SCAL 100us;SING").unwrap();
    scpi.query("*OPC?").unwrap();
    let (_, volts) = volts(&mut scpi, 1);
    assert!(volts.iter().all(|&v| close(v, 0.0) || close(v, 2.0)));
    let high = volts.iter().filter(|&&v| v > 1.0).count();
    assert!((760..=776).contains(&high), "{high}");

    // Taken for a model with a generator, it takes the commands; its
    // output is the square wave whatever is set.
    scpi.command("SYST:AWG:FORC ON").unwrap();
    assert!(scpi.query_bool("SYST:AWG:PRES?").unwrap());
    scpi.command("SOUR:FUNC SIN;SOUR:VOLT 0.5;OUTP OFF")
        .unwrap();
    assert_eq!(
        scpi.query("SOUR:FUNC?;SOUR:VOLT?;OUTP?").unwrap(),
        "SIN;5.0e-01;0"
    );
    scpi.command("SYST:AWG:FORC OFF").unwrap();
    assert_eq!(
        scpi.query("SOUR:FUNC?;SOUR:VOLT?;OUTP?;SYST:AWG:PRES?")
            .unwrap(),
        "SQU;1.0e+00;1;0"
    );
    scpi.command("*RST").unwrap();
    assert_eq!(
        scpi.query("SOUR:FREQ?;SOUR:PULS:DCYC?;OUTP?").unwrap(),
        "1000;50;1"
    );
}

/// A frame of the multimeter chip as the firmware reads it: the digits
/// with their point, `L` as 10.
fn frame_digits(hex: &str) -> (Vec<u8>, usize) {
    assert_eq!(hex.len(), 28);
    let frame: Vec<u8> = (0..14)
        .map(|n| u8::from_str_radix(&hex[2 * n..2 * n + 2], 16).unwrap())
        .collect();
    // The number of each byte is in its high nibble.
    assert!(
        frame
            .iter()
            .enumerate()
            .all(|(n, &b)| usize::from(b >> 4) == n + 1),
        "{hex}"
    );
    let mut decimals = 0;
    let digits = (0..4)
        .map(|n| {
            let (first, second) = (frame[1 + 2 * n], frame[2 + 2 * n]);
            if n != 0 && first & 8 != 0 {
                decimals = 4 - n;
            }
            match first & 7 | (second & 0x0f) << 4 {
                SEGMENTS_L => 10,
                0 => 11,
                segments => SEGMENTS.iter().position(|&s| s == segments).unwrap() as u8,
            }
        })
        .collect();
    (digits, decimals)
}

#[test]
fn multimeter() {
    let mut scpi = scope();
    // No reading in the oscilloscope mode.
    assert_eq!(code(scpi.query_f64("MEAS?")), -230);
    assert_eq!(code(scpi.query_f64("READ?")), -230);
    assert_eq!(code(scpi.command("SYST:DMM:HOLD ON")), -221);
    assert_eq!(code(scpi.command("SYST:DMM:REL ON")), -230);
    // A function selected there is set when the multimeter is selected.
    scpi.command("CONF:MVOL:DC").unwrap();
    scpi.command("SYST:MODE DMM").unwrap();
    assert_eq!(scpi.query("SYST:MODE?;FUNC?").unwrap(), "DMM;MVOL:DC");
    assert_eq!(scpi.query("MEAS?").unwrap(), "1.25e-01");
    assert_eq!(scpi.query("FETC?").unwrap(), "1.25e-01");
    assert_eq!(
        frame_digits(&scpi.query("SYST:DMM:PACK?").unwrap()),
        (vec![1, 2, 5, 0], 1)
    );
    // The scope stands still, and can be set meanwhile.
    for refused in ["RUN", "SING", "AUT", "CAL:ZERO"] {
        assert_eq!(code(scpi.command(refused)), -221, "{refused}");
    }
    scpi.command("CHAN1:SCAL 1").unwrap();

    for (function, name, reading) in [
        ("CONF:VOLT:DC", "VOLT:DC", "3.3e+00"),
        ("CONF:VOLT:AC", "VOLT:AC", "7.07e-01"),
        ("CONF:RES", "RES", "1.0e+03"),
        ("CONF:CAP", "CAP", "4.7e-08"),
        ("CONF:CURR:DC", "CURR:DC", "1.25e-01"),
        ("CONF:MCUR:AC", "MCUR:AC", "2.5e-02"),
        // Nothing between the leads: over the range.
        ("CONF:CONT", "CONT", "9.9e+37"),
        ("CONF:DIOD", "DIOD", "9.9e+37"),
    ] {
        scpi.command(function).unwrap();
        assert_eq!(
            scpi.query("FUNC?;MEAS?").unwrap(),
            format!("{name};{reading}")
        );
    }
    assert_eq!(
        frame_digits(&scpi.query("SYST:DMM:PACK?").unwrap()),
        (vec![11, 0, 10, 11], 3)
    );
    assert_eq!(code(scpi.command("SYST:DMM:REL ON")), -230);

    // The next reading comes within a third of a second.
    scpi.command("CONF:VOLT:AC").unwrap();
    assert_eq!(scpi.query("READ?").unwrap(), "7.07e-01");
    assert_eq!(
        frame_digits(&scpi.query("SYST:DMM:PACK?").unwrap()),
        (vec![0, 7, 0, 7], 3)
    );
    let statistics = scpi.query("SYST:DMM:STAT?").unwrap();
    assert!(
        statistics.contains(",7.07e-01,7.07e-01,7.07e-01,0,"),
        "{statistics}"
    );
    scpi.command("SYST:DMM:HOLD ON;SYST:DMM:REL ON;SYST:DMM:STAT:RES")
        .unwrap();
    assert_eq!(
        scpi.query("SYST:DMM:HOLD?;SYST:DMM:REL?;MEAS?").unwrap(),
        "1;1;7.07e-01"
    );
    // The difference is that of the next reading, which a hold keeps away.
    scpi.command("SYST:DMM:HOLD OFF").unwrap();
    assert_eq!(scpi.query("READ?").unwrap(), "0.0e+00");
    assert!(
        scpi.query("SYST:DMM:READ?").unwrap().starts_with("0,"),
        "not a difference"
    );
    // The frame is that of the chip, which does not know of it.
    assert_eq!(
        frame_digits(&scpi.query("SYST:DMM:PACK?").unwrap()),
        (vec![0, 7, 0, 7], 3)
    );
    scpi.command("SYST:DMM:HOLD ON").unwrap();
    // A new function ends the hold and the relative mode.
    scpi.command("CONF:VOLT:DC").unwrap();
    assert_eq!(
        scpi.query("SYST:DMM:HOLD?;SYST:DMM:REL?;MEAS?").unwrap(),
        "0;0;3.3e+00"
    );

    scpi.command("SYST:MODE SCOP").unwrap();
    assert_eq!(
        scpi.query("SYST:MODE?;CHAN1:SCAL?").unwrap(),
        "SCOP;1.0e+00"
    );
    scpi.command("SING").unwrap();
    assert_eq!(scpi.query("*OPC?").unwrap(), "1");
    // `*RST` selects the oscilloscope and DC voltage.
    scpi.command("CONF:RES;SYST:MODE DMM;*RST").unwrap();
    assert_eq!(scpi.query("SYST:MODE?;FUNC?").unwrap(), "SCOP;VOLT:DC");
}

/// `SYST:DMM:RES?` and `SYST:DMM:STAT?`, with and without a reading.
#[test]
fn multimeter_as_openosc_has_it() {
    let mut scpi = scope();
    let fields = |reply: String| -> Vec<String> { reply.split(',').map(str::to_string).collect() };
    // In the mode of the scope there is the function, and no error.
    assert_eq!(
        scpi.query("SYST:DMM:RES?;SYST:DMM:STAT?").unwrap(),
        "0,NAN,1,NAN,0,0,-1,0,0,0,0;0,NAN,NAN,NAN,0,0"
    );
    scpi.command("SYST:MODE DMM;CONF:MVOL:DC").unwrap();
    scpi.query("READ?").unwrap();
    let first = fields(scpi.query("SYST:DMM:RES?").unwrap());
    assert_eq!(first.len(), 11);
    assert_eq!(
        first[..9],
        ["8", "1.25e-01", "0", "NAN", "0", "0", "1", "0", "0"]
    );
    let sequence = |fields: &[String]| fields[9].parse::<u32>().unwrap();
    assert!(sequence(&first) > 0 && first[10] != "0");

    // While it is held there is no other reading, and then there is.
    scpi.command("SYST:DMM:HOLD ON").unwrap();
    let held = fields(scpi.query("SYST:DMM:RES?").unwrap());
    let counted = scpi.query("SYST:DMM:STAT?").unwrap();
    assert_eq!(held[7], "1");
    scpi.query("READ?").unwrap();
    assert_eq!(fields(scpi.query("SYST:DMM:RES?").unwrap()), held);
    assert_eq!(scpi.query("SYST:DMM:STAT?").unwrap(), counted);
    scpi.command("SYST:DMM:HOLD OFF").unwrap();
    scpi.query("READ?").unwrap();
    let released = fields(scpi.query("SYST:DMM:RES?").unwrap());
    assert!(sequence(&released) > sequence(&held));
    // Not one for every frame that came meanwhile.
    assert!(sequence(&released) <= sequence(&held) + 2, "{released:?}");

    // Over the range: a status, and not counted. The number goes on.
    scpi.command("CONF:CONT").unwrap();
    scpi.query("READ?").unwrap();
    let over = fields(scpi.query("SYST:DMM:RES?").unwrap());
    assert_eq!(over[..3], ["3", "NAN", "6"]);
    assert!(sequence(&over) > sequence(&released));
    let statistics = scpi.query("SYST:DMM:STAT?").unwrap();
    assert!(statistics.starts_with("0,NAN,NAN,NAN,0,"), "{statistics}");
}

/// The numbers of a reply, `NAN` as `f64` reads it.
fn numbers(reply: &str) -> Vec<f64> {
    reply
        .split(',')
        .map(|field| field.parse().unwrap_or(f64::NAN))
        .collect()
}

#[track_caller]
fn near(value: f64, wanted: f64, part: f64) {
    assert!((value - wanted).abs() <= wanted.abs() * part, "{value}");
}

/// The code of the error of a query that fails, which answers `NAN`.
#[track_caller]
fn refused(scpi: &mut Scpi<VirtualScpi>, query: &str) -> i32 {
    assert_eq!(scpi.query(query).unwrap(), "NAN", "{query}");
    scpi.next_error().unwrap().expect("an error").code
}

#[test]
fn measurements() {
    let mut scpi = scope();
    // There is nothing to measure before the first capture.
    assert_eq!(refused(&mut scpi, "WAV:MEAS?"), -230);
    // A square wave of 1 kHz from 0 V to 2 V, as in the document.
    scpi.command("SING").unwrap();
    assert_eq!(scpi.query("*OPC?").unwrap(), "1");
    let reply = scpi.query("WAV:MEAS?").unwrap();
    assert_eq!(scpi.query("WAV:MEAS? SCR").unwrap(), reply);
    assert_eq!(scpi.query("WAV:MEAS? REC").unwrap(), reply);
    let fields = numbers(&reply);
    assert_eq!(fields.len(), 17);
    for (field, wanted) in [
        (0, 1000.0),
        (1, 2.0),
        (2, 2f64.sqrt()),
        (3, 1e-3),
        (4, 1.0),
        (6, 2.0),
        (7, 1.0),
        (8, 50.0),
    ] {
        near(fields[field], wanted, 0.03);
    }
    assert_eq!(fields[5], 0.0);
    assert!((29.0..=31.0).contains(&fields[9]), "{reply}");
    assert!(reply.ends_with(",NAN,NAN,NAN,NAN,NAN,0,EDGE"), "{reply}");
    assert_eq!(refused(&mut scpi, "WAV:MEAS? X"), -224);

    // The items are of the whole capture, whatever `WAV:STOP` is.
    scpi.command("WAV:STOP 50").unwrap();
    let part = scpi.query("WAV:MEAS?").unwrap();
    assert!(
        part.starts_with("NAN,") && part.ends_with(",NONE"),
        "{part}"
    );
    for (item, wanted) in [
        ("VMAX", 2.0),
        ("VPP", 2.0),
        ("VAVG", 1.0),
        ("VRMS", 2f64.sqrt()),
        ("FREQ", 1000.0),
        ("PER", 1e-3),
        ("PDUT,CHAN1", 50.0),
    ] {
        near(
            scpi.query_f64(&format!("MEAS:ITEM? {item}")).unwrap(),
            wanted,
            0.03,
        );
    }
    assert_eq!(scpi.query("MEAS:ITEM? VMIN").unwrap(), "0.0e+00");
    // An edge between two samples: 0.8 of the 10 us between them.
    assert_eq!(
        scpi.query("MEASurement:ITEM? RTIM;MEAS:ITEM? FTIMe")
            .unwrap(),
        "8.0e-06;8.0e-06"
    );
    assert_eq!(refused(&mut scpi, "MEAS:ITEM? VTOP"), -224);
    assert_eq!(refused(&mut scpi, "MEAS:ITEM?"), -109);
    // Channel 2 was off when the capture was taken.
    assert_eq!(refused(&mut scpi, "MEAS:ITEM? VPP,CHAN2"), -230);
    assert_eq!(refused(&mut scpi, "MEAS:ITEM? VPP,CHAN3"), -114);

    // More than the range holds.
    scpi.command("WAV:STOP 3072;CHAN1:SCAL 0.1;SING").unwrap();
    assert_eq!(scpi.query("*OPC?").unwrap(), "1");
    assert!(
        scpi.query("WAV:MEAS?").unwrap().ends_with(",1,EDGE"),
        "not clipped"
    );
}

/// The keys that do what a command does, and the one that chooses the
/// channel of the cursors.
#[test]
fn keys() {
    let mut scpi = scope();
    scpi.command("STOP;CHAN2:SCAL 1").unwrap();
    for (key, query, told) in [
        ("Run/Stop", "TRIG:STAT?", "WAIT"),
        ("run/stop", "TRIG:STAT?", "STOP"),
        ("DMM", "SYST:MODE?;SYST:DMM:HOLD?", "DMM;0"),
        ("Run/Stop", "SYST:DMM:HOLD?", "1"),
        ("Run/Stop", "SYST:DMM:HOLD?", "0"),
        ("AWG", "SYST:MODE?;OUTP?", "GEN;0"),
        ("Run/Stop", "OUTP?", "1"),
        // Not a key of this screen.
        ("Channel", "CURS:SOUR?", "CHAN1"),
        ("Scope", "SYST:MODE?;OUTP?", "SCOP;1"),
        // The voltages are of the channel: 1 V/div is twice as much.
        ("Channel", "CURS:SOUR?;CURS:YA?", "CHAN2;2.0e+00"),
        // From the time base back to the channel, and to the other one.
        ("Time", "CURS:SOUR?", "CHAN2"),
        ("Channel", "CURS:SOUR?", "CHAN2"),
        ("Channel", "CURS:SOUR?", "CHAN1"),
        ("F3", "CURS:SOUR?", "CHAN1"),
        ("Multi", "CURS:SOUR?", "CHAN1"),
        ("F3", "CURS:SOUR?", "CHAN2"),
    ] {
        scpi.command(&format!("SYST:KEY {key}")).unwrap();
        assert_eq!(scpi.query(query).unwrap(), told, "{key}");
    }
    // `Auto`: three periods of 1 kHz.
    scpi.command("TIM:SCAL 1;SYST:KEY Auto").unwrap();
    assert!(scpi.query_f64("TIM:SCAL?").unwrap() < 1e-3);

    // The output of a model without a generator stays on.
    let mut without = connect(VirtualScpi::without_generator());
    without.command("SYST:KEY AWG;SYST:KEY Run/Stop").unwrap();
    assert_eq!(without.query("SYST:MODE?;OUTP?").unwrap(), "GEN;1");
}

/// How many captures there are a second, as counted on a device.
#[test]
fn frames_a_second() {
    for (set, wanted) in [
        ("TIM:SCAL 1e-6", 21.0..=24.0),
        ("TIM:SCAL 1e-3", 20.0..=23.5),
        ("CHAN2:DISP ON;TIM:SCAL 2e-7", 19.0..=22.0),
        ("SYST:REM ON;TIM:SCAL 1e-6", 45.0..=63.0),
        ("SYST:REM ON;TIM:SCAL 1e-3", 20.0..=24.0),
        ("SYST:REM ON;CHAN2:DISP ON;TIM:SCAL 2e-7", 32.0..=36.0),
    ] {
        let mut scpi = scope();
        // Above 1 kHz, so that the trigger is not waited for.
        scpi.command("CHAN1:SCAL 0.5").unwrap();
        scpi.command(set).unwrap();
        scpi.query_block("WAV:FRAM?").unwrap();
        let began = Instant::now();
        const FRAMES: u32 = 10;
        for _ in 0..FRAMES {
            scpi.query_block("WAV:FRAM?").unwrap();
        }
        let rate = f64::from(FRAMES) / began.elapsed().as_secs_f64();
        // Slower on a computer that is busy, but not faster, but for
        // where in a capture the time was begun to be taken.
        assert!(
            rate <= wanted.end() * 1.1 && rate >= wanted.start() / 2.0,
            "{set}: {rate}, not {wanted:?}"
        );
    }
}

#[test]
fn bandwidth_limit_and_the_steps_of_the_generator() {
    let mut scpi = connect(VirtualScpi::new());
    // The RMS, for which it does not matter where the samples are.
    let mut rms = |limit: &str| {
        scpi.port_mut()
            .set_signal(1, quiet(VirtualWaveform::Sine, 10e6, 2.0, 0.0));
        scpi.command(&format!(
            "CHAN1:BWL {limit};TRIG:EDGE:LEV 0;TIM:SCAL 5e-8;SING"
        ))
        .unwrap();
        assert_eq!(scpi.query("*OPC?").unwrap(), "1");
        numbers(&scpi.query("WAV:MEAS?").unwrap())[7]
    };
    // Seen on a device: 10 MHz is 8 % smaller with the limit.
    near(rms("20M") / rms("OFF"), 0.92, 0.01);

    // 1 Hz is 0.9895 Hz, seen on a device.
    let mut scpi = connect(VirtualScpi::without_generator());
    scpi.port_mut()
        .set_signal(1, quiet(VirtualWaveform::Generator, 0.0, 0.0, 0.0));
    scpi.command("SOUR:FREQ 1;TIM:SCAL 0.1;SING").unwrap();
    assert_eq!(scpi.query("SOUR:FREQ?").unwrap(), "1");
    while scpi.query("TRIG:STAT?").unwrap() != "STOP" {
        std::thread::sleep(Duration::from_millis(50));
    }
    near(scpi.query_f64("MEAS:ITEM? FREQ").unwrap(), 0.9895, 0.002);
}

#[test]
fn cursors() {
    let mut scpi = scope();
    let all = "CURS:MODE?;CURS:XA?;CURS:XB?;CURS:YA?;CURS:YB?;CURS:XDEL?;CURS:YDEL?;CURS:SOUR?";
    // Two divisions either side of the middle, at 1 ms and 500 mV.
    let start = "OFF;-2.0e-03;2.0e-03;1.0e+00;-1.0e+00;4.0e-03;-2.0e+00;CHAN1";
    assert_eq!(scpi.query(all).unwrap(), start);
    for mode in ["TIME", "VOLT", "BOTH"] {
        scpi.command(&format!("CURS:MODE {mode}")).unwrap();
        assert_eq!(scpi.query("CURS:MODE?").unwrap(), mode);
    }
    assert_eq!(code(scpi.command("CURS:MODE X")), -224);
    // The nearest column and row: 40 us and 20 mV.
    scpi.command("CURS:XA 1.01ms;CURS:YB 0.333").unwrap();
    assert_eq!(scpi.query("CURS:XA?;CURS:YB?").unwrap(), "1.0e-03;3.4e-01");
    assert_eq!(code(scpi.command("CURS:XA 6.1ms")), -222);
    assert_eq!(code(scpi.command("CURS:YA 2.1")), -222);
    // They stay where they are on the screen.
    scpi.command("TIM:SCAL 1e-4;CHAN1:SCAL 1;CHAN1:OFFS 1")
        .unwrap();
    assert_eq!(scpi.query("CURS:XA?;CURS:YA?").unwrap(), "1.0e-04;1.0e+00");
    scpi.command("*RST").unwrap();
    assert_eq!(scpi.query(all).unwrap(), start);
}

#[test]
fn enable_register_and_capabilities() {
    let mut scpi = scope();
    assert_eq!(scpi.query("*ESE?").unwrap(), "0");
    scpi.command("*ESE 200;*CLS;*RST").unwrap();
    assert_eq!(scpi.query("*ESE?").unwrap(), "200");
    assert_eq!(code(scpi.command("*ESE 256")), -222);
    assert_eq!(code(scpi.command("*ESE -1")), -222);
    assert_eq!(
        scpi.query("SYST:CAP?").unwrap(),
        "MODEL=2D72,FW=0.1.0,CHAN=2,GEN=AWG,DATA=WAVE;ENV;FRAM;MEAS;SPEC,CODES=25,TIMEBASE=5e-9..500,\
         VDIV=0.01;0.02;0.05;0.1;0.2;0.5;1;2;5;10,PROBE=1;10;100;1000,\
         COUP=DC;AC;GND,BWL=20M,SLOPE=POS;NEG;RFAL,ROLL=MODE;0.1,REM=1,TRIGREC=FIXED"
    );
    let mut without = VirtualScpi::without_generator();
    without.set_quick(true);
    let mut without = Scpi::new(without, Duration::from_secs(1));
    assert_eq!(
        without
            .query("SYST:CAP?;SYST:AWG:FORC ON;SYST:CAP?")
            .unwrap(),
        "MODEL=2C72,FW=0.1.0,CHAN=2,GEN=PIN,DATA=WAVE;ENV;FRAM;MEAS;SPEC,\
         CODES=25,TIMEBASE=5e-9..500,\
         VDIV=0.01;0.02;0.05;0.1;0.2;0.5;1;2;5;10,PROBE=1;10;100;1000,\
         COUP=DC;AC;GND,BWL=20M,SLOPE=POS;NEG;RFAL,ROLL=MODE;0.1,REM=1,TRIGREC=FIXED;\
         MODEL=2C72,FW=0.1.0,CHAN=2,GEN=AWG,DATA=WAVE;ENV;FRAM;MEAS;SPEC,CODES=25,TIMEBASE=5e-9..500,\
         VDIV=0.01;0.02;0.05;0.1;0.2;0.5;1;2;5;10,PROBE=1;10;100;1000,\
         COUP=DC;AC;GND,BWL=20M,SLOPE=POS;NEG;RFAL,ROLL=MODE;0.1,REM=1,TRIGREC=FIXED"
    );
}

#[test]
fn the_rest() {
    let mut scpi = scope();
    // The backlight has ten steps.
    assert_eq!(scpi.query("DISP:BRIG?").unwrap(), "100");
    scpi.command("DISP:BRIG 44").unwrap();
    assert_eq!(scpi.query("DISP:BRIG?").unwrap(), "40");
    assert_eq!(code(scpi.command("DISP:BRIG 0")), -222);
    assert_eq!(scpi.query("DISP:PERS?").unwrap(), "OFF");
    for (set, told) in [("5", "5"), ("1 s", "1"), ("INF", "INF"), ("OFF", "OFF")] {
        scpi.command(&format!("DISP:PERS {set}")).unwrap();
        assert_eq!(scpi.query("DISP:PERS?").unwrap(), told);
    }
    assert_eq!(code(scpi.command("DISP:PERS 2")), -224);
    scpi.command("SYST:BEEP:STAT OFF;SYST:LOG ON").unwrap();
    assert_eq!(scpi.query("SYST:BEEP:STAT?;SYST:LOG?").unwrap(), "0;1");
    assert_eq!(scpi.query("SYST:STOR?").unwrap(), "blank,blank,blank,blank");
    assert!(scpi.query_i64("SYST:STAC?").unwrap() > 0);

    scpi.command("SYST:KEY F1").unwrap();
    scpi.command("syst:key run/stop,1200").unwrap();
    assert_eq!(code(scpi.command("SYST:KEY F9")), -224);
    assert_eq!(code(scpi.command("SYST:KEY F1,20000")), -222);

    // The screen: a BMP file of 320 by 240 pixels, 16 bits each.
    let screen = scpi.query_block("DISP:DATA?").unwrap();
    assert_eq!(screen.len(), 153_666);
    assert_eq!(&screen[..2], b"BM");
    assert_eq!(
        u32::from_le_bytes(screen[2..6].try_into().unwrap()),
        153_666
    );
    assert_eq!(scpi.query("*IDN?").unwrap().split(',').count(), 4);

    // The zero calibration needs the inputs at 0 V. It measures the
    // halves of the ADC at four sample rates, of each channel that is on.
    let none = "NAN,NAN,NAN,NAN,NAN,NAN,NAN,NAN";
    let found = "0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0";
    assert_eq!(
        scpi.query("CAL:ZERO:INT?").unwrap(),
        format!("{none},{none}")
    );
    assert_eq!(code(scpi.command("CAL:ZERO")), -340);
    scpi.port_mut()
        .set_signal(1, quiet(VirtualWaveform::Off, 0.0, 0.0, 0.0));
    scpi.command("CAL:ZERO").unwrap();
    assert_eq!(
        scpi.query("CAL:ZERO:INT?").unwrap(),
        format!("{found},{none}")
    );
    scpi.command("CAL:ZERO:CLE").unwrap();
    assert_eq!(
        scpi.query("CAL:ZERO:INT?").unwrap(),
        format!("{none},{none}")
    );
    scpi.port_mut()
        .set_signal(2, quiet(VirtualWaveform::Off, 0.0, 0.0, 0.0));
    scpi.command("CHAN2:DISP ON").unwrap();
    scpi.command("CAL:ZERO").unwrap();
    assert_eq!(
        scpi.query("CAL:ZERO:INT?").unwrap(),
        format!("{found},{found}")
    );
}

#[test]
fn takes_its_time() {
    // Not told to be quick, it answers when the firmware would.
    let mut scpi = Scpi::new(VirtualScpi::new(), TIMEOUT);
    let began = Instant::now();
    scpi.command("SYST:KEY F1,150").unwrap();
    assert!(began.elapsed() >= Duration::from_millis(150));
    let began = Instant::now();
    scpi.command("SYST:MODE DMM").unwrap();
    assert!(began.elapsed() >= FUNCTION_TIME);
    // The first reading comes a third of a second later.
    assert_eq!(code(scpi.query_f64("MEAS?")), -230);
    assert_eq!(scpi.query("READ?").unwrap(), "3.3e+00");
    assert!(began.elapsed() >= FUNCTION_TIME + FRAME_PERIOD);

    // A line is executed in its order: what follows a command that
    // waits is done after it.
    scpi.command("SYST:MODE SCOP").unwrap();
    let began = Instant::now();
    assert_eq!(
        scpi.query("SYST:KEY F1,100;CHAN1:DISP?;SYST:KEY F2,100;CHAN2:DISP?")
            .unwrap(),
        "1;0"
    );
    assert!(began.elapsed() >= Duration::from_millis(200));
}

#[test]
fn frames() {
    let mut scpi = scope();
    scpi.command("CHAN2:DISP ON;CHAN2:SCAL 1;CHAN2:OFFS -1")
        .unwrap();
    // Every frame is another capture, with both channels of it.
    let first = scpi.query_frame_within(TIMEOUT).unwrap();
    assert_eq!(first.channels.len(), 2);
    for (channel, frame) in first.channels.iter().enumerate() {
        assert_eq!(usize::from(frame.channel), channel + 1);
        assert_eq!(frame.points.len(), 3072);
        assert_eq!(frame.preamble.points, 3072);
        assert!(close(frame.preamble.x_increment, 1e-5));
        assert_eq!(frame.preamble.x_origin, first.channels[0].preamble.x_origin);
    }
    assert!(close(first.channels[0].preamble.y_increment, 0.02));
    assert!(close(first.channels[1].preamble.y_increment, 0.04));
    assert_eq!(first.channels[1].preamble.y_origin, -25.0);
    // The trigger is on CH1, rising at 1 V.
    let ch1 = &first.channels[0];
    let edge = (-ch1.preamble.x_origin / ch1.preamble.x_increment).round() as usize;
    assert!((1534..=1536).contains(&edge), "{edge}");
    assert!(ch1.preamble.volts(ch1.points[edge - 1]) < 1.0);
    assert!(ch1.preamble.volts(ch1.points[edge + 1]) > 1.0);
    let mut last = first.sequence;
    for _ in 0..5 {
        let frame = scpi.query_frame_within(TIMEOUT).unwrap();
        assert_ne!(frame.sequence, last);
        last = frame.sequence;
    }
    assert_eq!(scpi.query_i64("WAV:SEQ?").unwrap(), i64::from(last));

    // `WAV:STAR` and `WAV:STOP` choose the points, `WAV:SOUR` nothing.
    scpi.command("WAV:STAR 1001;WAV:STOP 1100;WAV:SOUR CHAN2")
        .unwrap();
    let part = scpi.query_frame_within(TIMEOUT).unwrap();
    assert_eq!(part.channels[0].points.len(), 100);
    assert_eq!(part.channels[1].preamble.points, 100);
    assert!(close(part.channels[0].preamble.x_origin, -0.00536));
    scpi.command("WAV:STAR 1;WAV:STOP 3072").unwrap();

    // A channel that is off has no line and no points.
    scpi.command("CHAN1:DISP OFF").unwrap();
    let one = scpi.query_frame_within(TIMEOUT).unwrap();
    assert_eq!(one.channels.len(), 1);
    assert_eq!(one.channels[0].channel, 2);
    scpi.command("CHAN1:DISP ON;CHAN2:DISP OFF;TRIG:EDGE:SOUR CHAN1;TRIG:EDGE:LEV 1")
        .unwrap();

    // Stopped, it is the capture that is held, every time.
    scpi.command("STOP").unwrap();
    let held = scpi.query_frame_within(TIMEOUT).unwrap();
    assert_eq!(scpi.query_frame_within(TIMEOUT).unwrap(), held);
    // The query after `WAV:SNAP` waits for another one while the scope
    // runs.
    scpi.command("RUN").unwrap();
    let sequence = scpi.query_i64("WAV:SEQ?").unwrap();
    scpi.command("WAV:SNAP").unwrap();
    assert_ne!(scpi.query_i64("WAV:SEQ?").unwrap(), sequence);

    // A normal sweep without a trigger: no frame after the time a
    // capture takes and 1 s more.
    scpi.port_mut()
        .set_signal(1, quiet(VirtualWaveform::Off, 0.0, 0.0, 0.0));
    scpi.command("TRIG:SWE NORM").unwrap();
    // The capture of before was not sent yet.
    let before = scpi.query_frame_within(TIMEOUT).unwrap();
    let began = std::time::Instant::now();
    assert_eq!(code(scpi.query_frame_within(TIMEOUT)), -230);
    let took = began.elapsed();
    assert!(
        (Duration::from_millis(1000)..Duration::from_millis(1500)).contains(&took),
        "{took:?}"
    );
    // `WAV:SNAP` does not wait itself, the query after it does.
    scpi.command("WAV:SNAP").unwrap();
    assert_eq!(code(scpi.query_text("WAV:PRE?")), -230);
    // Stopped, the capture of before is still held.
    scpi.command("STOP").unwrap();
    assert_eq!(scpi.query_frame_within(TIMEOUT).unwrap(), before);
}

#[test]
fn fewer_points() {
    let mut scpi = scope();
    scpi.command("CHAN2:DISP ON;SING").unwrap();
    scpi.query("*OPC?").unwrap();
    assert_eq!(scpi.query("WAV:POIN?;WAV:POIN:MODE?").unwrap(), "0;STR");
    let whole = scpi.query_frame_within(TIMEOUT).unwrap();
    let points = &whole.channels[0].points;

    // Without `WAV:POIN` the preamble is that of the whole capture.
    scpi.command("WAV:SOUR CHAN1;WAV:STAR 101;WAV:STOP 1100")
        .unwrap();
    let whole_preamble = scpi.query_text("WAV:PRE?").unwrap();
    assert!(whole_preamble.starts_with("0,0,3072,1,1.0e-05,"));
    assert_eq!(scpi.query_block("WAV:DATA?").unwrap(), points[100..1100]);

    // 1000 points as 300 at the most: every fourth.
    scpi.command("WAV:POIN 300").unwrap();
    let preamble = scpi.query_text("WAV:PRE?").unwrap();
    assert!(preamble.starts_with("0,0,250,1,4.0e-05,"), "{preamble}");
    let every: Vec<u8> = points[100..1100].iter().step_by(4).copied().collect();
    assert_eq!(scpi.query_block("WAV:DATA?").unwrap(), every);
    assert_eq!(scpi.query_block("WAV:RAW?").unwrap(), points[100..1100]);

    scpi.command("WAV:POIN:MODE PEAK").unwrap();
    let pairs = scpi.query_frame_within(TIMEOUT).unwrap();
    for (pairs, whole) in pairs.channels.iter().zip(&whole.channels) {
        let buckets = whole.points[100..1100].chunks(4);
        let lows: Vec<u8> = buckets.clone().map(|b| *b.iter().min().unwrap()).collect();
        let highs: Vec<u8> = buckets.map(|b| *b.iter().max().unwrap()).collect();
        assert_eq!((&pairs.points, &pairs.highs), (&lows, &highs));
        assert!(close(
            pairs.preamble.x_origin,
            whole.preamble.x_origin + 100.0 * whole.preamble.x_increment
        ));
    }
    scpi.command("WAV:POIN:MODE MEAN").unwrap();
    assert_eq!(scpi.query_block("WAV:DATA?").unwrap().len(), 1000);
    assert!(scpi.query_text("WAV:PRE?").unwrap().starts_with("0,2,250,"));

    // The envelope is of the whole capture, whatever is set.
    let envelope = crate::scpi::Frame::parse(&scpi.query_block("WAV:ENV?").unwrap()).unwrap();
    assert_eq!(envelope.sequence, whole.sequence);
    assert_eq!(envelope.channels[1].preamble.points, 1024);
    let envelope = crate::scpi::Frame::parse(&scpi.query_block("WAV:ENV? 100").unwrap()).unwrap();
    assert_eq!(envelope.channels[0].highs.len(), 100);

    assert_eq!(code(scpi.command("WAV:POIN 99")), -222);
    assert_eq!(code(scpi.command("WAV:POIN 524289")), -222);
    assert_eq!(code(scpi.command("WAV:POIN:MODE NORM")), -224);
    assert_eq!(code(scpi.query_block("WAV:ENV? 99")), -222);
    assert_eq!(scpi.query("WAV:POIN?;WAV:POIN:MODE?").unwrap(), "300;MEAN");
    // The next program gets every point.
    scpi.port_mut().reopen();
    assert_eq!(scpi.query("WAV:POIN?;WAV:POIN:MODE?").unwrap(), "0;STR");
}

#[test]
fn the_trigger_in_percent() {
    let mut scpi = scope();
    scpi.command("TIM:SCAL 1e-3").unwrap();
    for (percent, seconds) in [(0.0, 5e-3), (25.0, 2.5e-3), (50.0, 0.0), (100.0, -5e-3)] {
        scpi.command(&format!("TRIG:POS {percent}")).unwrap();
        let offset = scpi.query_f64("TIM:OFFS?").unwrap();
        // To the nearest column, 1/25 of a division.
        assert!((offset - seconds).abs() <= 2.1e-5, "{percent}: {offset}");
        let position = scpi.query_f64("TRIG:POS?").unwrap();
        assert!(close(offset, (0.5 - position / 100.0) * 1e-2));
    }
    assert_eq!(code(scpi.command("TRIG:POS 100.1")), -222);
    assert_eq!(code(scpi.command("TRIG:POS -1")), -222);
    // `TIM:OFFS` goes further.
    scpi.command("TIM:OFFS -0.009").unwrap();
    assert_eq!(scpi.query_f64("TRIG:POS?").unwrap(), 140.0);
}

#[test]
fn what_came_later() {
    let mut scpi = scope();
    // The bandwidth limit, as a Rigol names it.
    assert_eq!(scpi.query("CHAN1:BWL?").unwrap(), "OFF");
    scpi.command("CHAN1:BWL 20M").unwrap();
    assert_eq!(scpi.query("CHAN1:BWL?;CHAN2:BWL?").unwrap(), "20M;OFF");
    scpi.command("CHAN1:BWL OFF;CHAN2:BWL ON").unwrap();
    assert_eq!(scpi.query("CHAN1:BWL?;CHAN2:BWL?").unwrap(), "OFF;20M");
    assert_eq!(code(scpi.command("CHAN1:BWL 10M")), -224);

    // The remote mode ends with `*RST` and with the port.
    assert_eq!(scpi.query("SYST:REM?").unwrap(), "0");
    scpi.command("SYST:REM ON").unwrap();
    assert_eq!(scpi.query("SYST:REM?").unwrap(), "1");
    scpi.port_mut().reopen();
    assert_eq!(scpi.query("SYST:REM?").unwrap(), "0");
    scpi.command("SYST:REM ON;*RST").unwrap();
    assert_eq!(scpi.query("SYST:REM?;CHAN2:BWL?").unwrap(), "0;OFF");

    // The reading of the multimeter as its screen has it.
    assert_eq!(scpi.query("*IDN?").unwrap().split(',').nth(1), Some("2D72"));
    assert_eq!(code(scpi.query_text("SYST:DMM:READ?")), -230);
    scpi.command("CONF:MVOL:DC;SYST:MODE DMM").unwrap();
    assert_eq!(scpi.query("READ?").unwrap(), "1.25e-01");
    assert_eq!(scpi.query("SYST:DMM:READ?").unwrap(), "1250,1,-3,V,DC AUTO");
    scpi.command("SYST:DMM:HOLD ON").unwrap();
    assert_eq!(
        scpi.query("SYST:DMM:READ?").unwrap(),
        "1250,1,-3,V,DC AUTO HOLD"
    );
    scpi.command("SYST:DMM:HOLD OFF;CONF:CONT").unwrap();
    scpi.query("READ?").unwrap();
    assert_eq!(
        scpi.query("SYST:DMM:READ?").unwrap(),
        "OL,1,0,Ohm,AUTO CONT"
    );
    let mut without = connect(VirtualScpi::without_generator());
    assert_eq!(
        without.query("*IDN?").unwrap().split(',').nth(1),
        Some("2C72")
    );
}

#[test]
fn highest_sample_rate() {
    let mut scpi = scope();
    assert_eq!(scpi.query("ACQ:SRAT:MAX?").unwrap(), "2.0e+08");
    // The fastest that is not above the value, the slowest below all.
    scpi.command("ACQ:SRAT:MAX 150e6").unwrap();
    assert_eq!(
        scpi.query("ACQ:SRAT:MAX?;ACQ:SRAT:LIM?").unwrap(),
        "1.428571e+08;1"
    );
    scpi.command("ACQ:SRAT:MAX 1").unwrap();
    assert_eq!(scpi.query("ACQ:SRAT:MAX?").unwrap(), "7.692307e+07");
    scpi.command("ACQ:SRAT:MAX 1e9").unwrap();
    assert_eq!(
        scpi.query("ACQ:SRAT:MAX?;ACQ:SRAT:LIM?").unwrap(),
        "2.5e+08;0"
    );
    scpi.command("ACQ:SRAT:LIM ON").unwrap();
    assert_eq!(scpi.query("ACQ:SRAT:MAX?").unwrap(), "2.0e+08");
    // What the query answers sets the same again, though it is below.
    for reply in ["1.428571e+08", "7.692307e+07"] {
        scpi.command(&format!("ACQ:SRAT:MAX {reply}")).unwrap();
        assert_eq!(scpi.query("ACQ:SRAT:MAX?").unwrap(), reply);
    }
    // But nothing above what is asked for.
    scpi.command("ACQ:SRAT:MAX 199.9e6").unwrap();
    assert_eq!(scpi.query("ACQ:SRAT:MAX?").unwrap(), "1.428571e+08");

    // 500 MHz / 7 for each half from 1 us/div down, 500 MHz / 13 from
    // 2 us/div down; the slower time bases are as they were.
    scpi.command("ACQ:SRAT:MAX 142857143").unwrap();
    // The reply has seven digits.
    let near = |a: f64, b: f64| (a / b - 1.0).abs() < 1e-6;
    let rate = |scpi: &mut Scpi<VirtualScpi>, scale: &str| {
        scpi.command(&format!("TIM:SCAL {scale}")).unwrap();
        scpi.query_f64("ACQ:SRAT?").unwrap()
    };
    assert!(near(rate(&mut scpi, "5ns"), 1e9 / 7.0));
    assert!(near(rate(&mut scpi, "1us"), 5e8 / 7.0));
    assert_eq!(rate(&mut scpi, "2us"), 50e6);
    scpi.command("ACQ:SRAT:MAX 76.9e6").unwrap();
    assert!(near(rate(&mut scpi, "5ns"), 1e9 / 13.0));
    assert!(near(rate(&mut scpi, "2us"), 5e8 / 13.0));
    assert_eq!(rate(&mut scpi, "5us"), 20e6);
    scpi.command("CHAN2:DISP ON").unwrap();
    assert!(near(rate(&mut scpi, "5ns"), 5e8 / 13.0));
}

#[test]
fn interleaved_sampling() {
    let mut scpi = scope();
    scpi.command("TIM:SCAL 500ns").unwrap();
    assert_eq!(scpi.query("ACQ:INT?;ACQ:SRAT?").unwrap(), "1;2.0e+08");
    // One half of the ADC: the rate of two channels on.
    scpi.command("ACQ:INT OFF").unwrap();
    assert_eq!(scpi.query("ACQ:INT?;ACQ:SRAT?").unwrap(), "0;1.0e+08");
    scpi.command("CHAN2:DISP ON").unwrap();
    assert_eq!(scpi.query_f64("ACQ:SRAT?").unwrap(), 100e6);
    // 1 us/div and slower are not interleaved anyway.
    scpi.command("CHAN2:DISP OFF;:TIM:SCAL 1us").unwrap();
    assert_eq!(scpi.query_f64("ACQ:SRAT?").unwrap(), 100e6);
    assert_eq!(code(scpi.command("ACQ:INT 2")), -224);
    scpi.command("*RST").unwrap();
    assert_eq!(scpi.query("ACQ:INT?").unwrap(), "1");
}

#[test]
fn lost_reply() {
    let mut scpi = scope();
    scpi.set_timeout(Duration::from_millis(100));
    scpi.port_mut().set_read_timeout(Duration::from_millis(10));
    scpi.port_mut().lose_reply("TIM:SCAL");
    assert!(matches!(
        scpi.query("TIM:SCAL 1e-3;TIM:SCAL?"),
        Err(ScpiError::Timeout)
    ));
    // The line was executed, and the next reply is lost no more.
    assert_eq!(scpi.query_f64("TIM:SCAL?").unwrap(), 1e-3);
    assert_eq!(scpi.query_f64("TIM:SCAL?").unwrap(), 1e-3);
}

/// What `WAV:SPEC?` answers: the line before the levels, its fields, and
/// the amplitude of each bin in counts.
fn spectrum(scpi: &mut Scpi<VirtualScpi>, line: &str) -> (Vec<String>, Vec<f32>) {
    let block = scpi.query_block(line).unwrap();
    let end = block.iter().position(|&b| b == b'\n').unwrap();
    let head = std::str::from_utf8(&block[..end]).unwrap();
    let fields = head.split(',').map(str::to_string).collect();
    let amplitudes: Vec<f32> = block[end + 1..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| f32::from_le_bytes(b))
        .collect();
    assert_eq!(amplitudes.len(), 512, "{head}");
    (fields, amplitudes)
}

#[test]
fn spectrum_mode() {
    let mut scpi = scope();
    scpi.command("CHAN2:DISP ON").unwrap();
    // Not without the spectrum on the screen.
    assert_eq!(scpi.query("WAV:SPEC?").unwrap(), "NAN");
    assert_eq!(scpi.errors().unwrap()[0].code, -221);
    // It keeps the channel that the keys act on, and turns the other off.
    scpi.command("TIM:MODE FFT").unwrap();
    assert_eq!(
        scpi.query("TIM:MODE?;CHAN1:DISP?;CHAN2:DISP?").unwrap(),
        "FFT;1;0"
    );
    // Or the other one if that is off.
    scpi.command("CHAN2:DISP ON").unwrap();
    assert_eq!(scpi.query("TIM:MODE?").unwrap(), "MAIN");
    scpi.command("CHAN1:DISP OFF;:TIM:MODE FFT").unwrap();
    assert_eq!(
        scpi.query("TIM:MODE?;CHAN1:DISP?;CHAN2:DISP?").unwrap(),
        "FFT;0;1"
    );
    scpi.command("TIM:MODE MAIN").unwrap();
    assert_eq!(scpi.query("TIM:MODE?").unwrap(), "MAIN");
    scpi.command("TIM:MODE FFT;:TIM:SCAL 100ms;:TIM:MODE ROLL")
        .unwrap();
    assert_eq!(scpi.query("TIM:MODE?;ACQ:ROLL?").unwrap(), "ROLL;1");
    scpi.command("TIM:MODE XY").unwrap();
    assert_eq!(
        scpi.query("TIM:MODE?;CHAN1:DISP?;CHAN2:DISP?").unwrap(),
        "XY;1;1"
    );
    assert_eq!(code(scpi.command("TIM:MODE YT")), -224);
}

#[test]
fn spectrum_settings() {
    let mut scpi = scope();
    assert_eq!(
        scpi.query("DISP:FFT:WIND?;DISP:FFT:AVER?;DISP:FFT:REF?;DISP:FFT:SCAL?;DISP:FFT:FREQ?")
            .unwrap(),
        "HANN;OFF;1.0e+01;10;LIN"
    );
    scpi.command("DISP:FFT:WIND FLATTOP;:DISP:FFT:AVER 16;:DISP:FFT:REF -35.5 DBV")
        .unwrap();
    scpi.command("DISP:FFT:SCAL 2;:DISP:FFT:FREQ LOG").unwrap();
    assert_eq!(
        scpi.query("DISP:FFT:WIND?;DISP:FFT:AVER?;DISP:FFT:REF?;DISP:FFT:SCAL?;DISP:FFT:FREQ?")
            .unwrap(),
        "FLAT;16;-3.55e+01;2;LOG"
    );
    scpi.command("DISP:FFT:AVER MAX").unwrap();
    assert_eq!(scpi.query("DISP:FFT:AVER?").unwrap(), "MAX");
    scpi.command("DISP:FFT:AVER 1").unwrap();
    assert_eq!(scpi.query("DISP:FFT:AVER?").unwrap(), "OFF");
    for (line, error) in [
        ("DISP:FFT:AVER 0", -224),
        ("DISP:FFT:AVER 8", -224),
        ("DISP:FFT:SCAL 3", -224),
        ("DISP:FFT:REF 121", -222),
        ("DISP:FFT:WIND KAISER", -224),
        ("DISP:FFT:FREQ SQRT", -224),
    ] {
        assert_eq!(code(scpi.command(line)), error, "{line}");
    }
    scpi.command("*RST").unwrap();
    assert_eq!(
        scpi.query("DISP:FFT:WIND?;DISP:FFT:AVER?;DISP:FFT:REF?;DISP:FFT:SCAL?;DISP:FFT:FREQ?")
            .unwrap(),
        "HANN;OFF;1.0e+01;10;LIN"
    );
    // `AUT` puts the top of the grid at the next 10 dB above a sine of
    // four divisions: at 200 mV/div 0.8 V peak, -4.95 dBV.
    scpi.command("CHAN2:DISP ON;:CHAN1:DISP OFF;:TIM:MODE FFT;:AUT")
        .unwrap();
    assert_eq!(scpi.query("CHAN2:SCAL?").unwrap(), "2.0e-01");
    assert_eq!(scpi.query("DISP:FFT:REF?").unwrap(), "0.0e+00");
}

#[test]
fn spectrum_of_a_sine() {
    let mut scpi = scope();
    // The sine of 5 kHz, 1 V peak to peak, at 200 mV/div: 62.5 counts.
    // 100 kSa/s, so a bin is 97.66 Hz and the sine at bin 51.2.
    scpi.command("CHAN2:DISP ON;:CHAN1:DISP OFF;:CHAN2:SCAL 0.2")
        .unwrap();
    scpi.command("TIM:MODE FFT;:DISP:FFT:WIND FLAT").unwrap();
    let (head, amplitudes) = spectrum(&mut scpi, "WAV:SNAP;WAV:SPEC?");
    assert_eq!(
        [&head[..4], &head[5..]].concat(),
        ["1", "CHAN2", "512", "9.765625e+01", "8.0e-03", "FLAT", "1"]
    );
    let peak: f64 = head[4].parse().unwrap();
    // Within 0.15 of a bin with the flat top.
    assert!((peak - 5000.0).abs() < 15.0, "{peak}");
    let highest = amplitudes[51].max(amplitudes[52]);
    assert!((highest - 62.5).abs() < 1.0, "{highest}");
    // Elsewhere the noise of the rounding to whole counts, the DC gone.
    assert!(
        amplitudes[0] < 0.5 && amplitudes[200] < 0.5,
        "{amplitudes:?}"
    );

    // Averaged: the count goes up to the number, one spectrum a capture.
    // The capture that is held goes in at once, as the firmware shows it
    // anew after the change, and a newer one after `WAV:SNAP`.
    scpi.command("DISP:FFT:AVER 4").unwrap();
    let (head, _) = spectrum(&mut scpi, "WAV:SPEC?");
    assert_eq!(head[7], "1");
    for count in ["2", "3", "4", "4"] {
        let (head, _) = spectrum(&mut scpi, "WAV:SNAP;WAV:SPEC?");
        assert_eq!(head[7], count);
    }
    scpi.command("DISP:FFT:AVER MAX").unwrap();
    let (head, _) = spectrum(&mut scpi, "WAV:SNAP;WAV:SPEC?");
    assert_eq!(head[7], "MAX");

    // Another V/div: none until the next capture has its spectrum.
    scpi.command("DISP:FFT:AVER OFF;:CHAN2:SCAL 0.5").unwrap();
    assert_eq!(scpi.query("WAV:SPEC?").unwrap(), "NAN");
    assert_eq!(scpi.errors().unwrap()[0].code, -230);
    let (head, _) = spectrum(&mut scpi, "WAV:SNAP;WAV:SPEC?");
    assert_eq!(head[5], "2.0e-02");

    // Stopped, the capture that is held is shown with another window,
    // and with the probe of now, but not with another V/div.
    scpi.command("STOP;:DISP:FFT:WIND RECT;:CHAN2:PROB 10")
        .unwrap();
    let (head, _) = spectrum(&mut scpi, "WAV:SPEC?");
    assert_eq!((head[5].as_str(), head[6].as_str()), ("2.0e-01", "RECT"));
    scpi.command("WAV:SOUR CHAN2").unwrap();
    assert_eq!(preamble(&mut scpi).y_increment, 0.2);
    scpi.command("CHAN2:SCAL 2").unwrap();
    assert_eq!(scpi.query("WAV:SPEC?").unwrap(), "NAN");
    assert_eq!(scpi.errors().unwrap()[0].code, -230);
}

#[test]
fn spectrum_cursors() {
    let mut scpi = scope();
    scpi.command("TIM:MODE FFT").unwrap();
    // 100 kSa/s: 2 kHz/div, 80 Hz a column. A cursor is at the left edge
    // of its column.
    scpi.command("CURS:XA 5 kHz;:CURS:XB 0").unwrap();
    assert_eq!(
        scpi.query("CURS:XA?;CURS:XB?;CURS:XDEL?").unwrap(),
        "4.96e+03;0.0e+00;-4.96e+03"
    );
    assert_eq!(code(scpi.command("CURS:XA 30 kHz")), -222);
    // 10 dB/div from 10 dBV at the top: 0.4 dB a row.
    scpi.command("CURS:YA -20 DBV;:CURS:YB 9.9").unwrap();
    assert_eq!(
        scpi.query("CURS:YA?;CURS:YB?;CURS:YDEL?").unwrap(),
        "-2.0e+01;1.0e+01;3.0e+01"
    );
    assert_eq!(code(scpi.command("CURS:YA 11")), -222);
    // Out of the spectrum, of the time and the voltage again.
    scpi.command("TIM:MODE MAIN;:CURS:XA 1ms").unwrap();
    assert_eq!(scpi.query("CURS:XA?").unwrap(), "1.0e-03");
}
