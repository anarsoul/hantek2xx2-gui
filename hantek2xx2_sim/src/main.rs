//! A simulated Hantek 2xx2 with the open firmware, on a TCP port: what is
//! sent to the port is a line of SCPI for `VirtualScpi` of the library,
//! and what that answers is sent back.
//!
//! It is one device: what one connection set is still set for the next,
//! as with a device whose port is closed and opened again, and only one
//! program can have it at a time.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::ExitCode;
use std::time::Duration;

use hantek2xx2_lib::models::{VIRTUAL_NOISE, VirtualSignal, VirtualWaveform};
use hantek2xx2_lib::scpi::VirtualScpi;

const USAGE: &str = "Usage: hantek2xx2_sim [--listen ADDRESS] [--ch1 SIGNAL] [--ch2 SIGNAL]
                      [--no-generator] [--quick] [--verbose]

A simulated Hantek 2xx2 oscilloscope with the hantek2xx2-fw firmware. It
accepts SCPI commands on a TCP port and answers as the firmware does, with
captures of generated signals.

Options:
  --listen ADDRESS    address and port to listen on. Default: 127.0.0.1:5025
  --ch1 SIGNAL        signal at the CH1 input. Default: square,1000,2,1
  --ch2 SIGNAL        signal at the CH2 input. Default: out
                      SIGNAL is one of:
                        out   the output of the device: the generator, or
                              the test signal of a model without one
                        off   0 V
                        sine,HZ,VPP[,OFFSET] or square,HZ,VPP[,OFFSET]
                              frequency in Hz, peak-to-peak voltage and
                              DC offset in V, as sine,1000,2,0.5
  --no-generator      simulate a 2C72, which has no signal generator.
                      Default: a 2D72
  --quick             answer at once where the firmware takes its time:
                      AUT, CAL:ZERO, DISP:DATA?, SYST:KEY with a time and
                      the multimeter functions. Captures take their time
                      in any case
  --verbose           print the commands and the replies
  -h, --help          print this help
  -V, --version       print the version

One program can be connected at a time. The settings are kept from one
connection to the next. Try it with: nc 127.0.0.1 5025";

/// Where a SCPI device listens when it is on a network, by convention.
const DEFAULT_ADDRESS: &str = "127.0.0.1:5025";

/// How long one turn waits for bytes of the program before it looks what
/// the device has to say: a reply may come long after its command.
const TURN: Duration = Duration::from_millis(2);

struct Options {
    listen: String,
    signals: [VirtualSignal; 2],
    generator: bool,
    quick: bool,
    verbose: bool,
}

/// A signal as the arguments name it.
fn signal(text: &str) -> Option<VirtualSignal> {
    let mut fields = text.split(',');
    let waveform = match fields.next()?.to_ascii_lowercase().as_str() {
        "out" => VirtualWaveform::Generator,
        "off" => VirtualWaveform::Off,
        "sine" => VirtualWaveform::Sine,
        "square" => VirtualWaveform::Square,
        _ => return None,
    };
    let numbers: Vec<f64> = fields
        .map(|field| field.trim().parse().ok().filter(|n: &f64| n.is_finite()))
        .collect::<Option<_>>()?;
    let shaped = matches!(waveform, VirtualWaveform::Sine | VirtualWaveform::Square);
    let (frequency, amplitude, offset) = match numbers[..] {
        [] if !shaped => (1000.0, 0.0, 0.0),
        [frequency, amplitude] if shaped => (frequency, amplitude, 0.0),
        [frequency, amplitude, offset] if shaped => (frequency, amplitude, offset),
        _ => return None,
    };
    if frequency <= 0.0 || amplitude < 0.0 {
        return None;
    }
    Some(VirtualSignal {
        waveform,
        frequency,
        amplitude,
        offset,
        noise: VIRTUAL_NOISE,
    })
}

fn options() -> Result<Option<Options>, String> {
    let mut options = Options {
        listen: DEFAULT_ADDRESS.to_string(),
        signals: [
            signal("square,1000,2,1").expect("valid"),
            signal("out").expect("valid"),
        ],
        generator: true,
        quick: false,
        verbose: false,
    };
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--listen" => match arguments.next() {
                Some(address) => options.listen = address,
                None => return Err("--listen needs an address, as 127.0.0.1:5025".into()),
            },
            "--ch1" | "--ch2" => {
                let channel = usize::from(argument == "--ch2");
                match arguments.next().as_deref().and_then(signal) {
                    Some(signal) => options.signals[channel] = signal,
                    None => {
                        return Err(format!(
                            "{argument} needs a signal: out, off, sine,HZ,VPP[,OFFSET] \
                             or square,HZ,VPP[,OFFSET]"
                        ));
                    }
                }
            }
            "--no-generator" => options.generator = false,
            "--quick" => options.quick = true,
            "--verbose" => options.verbose = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("hantek2xx2_sim {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Some(options))
}

/// What goes over the port, for `--verbose`: text as it is, and of a
/// block only how long it is.
fn show(direction: &str, bytes: &[u8]) {
    let text = bytes
        .iter()
        .all(|&b| b == b'\n' || (b' '..=b'~').contains(&b));
    if text {
        for line in String::from_utf8_lossy(bytes).lines() {
            println!("{direction} {line}");
        }
    } else {
        println!("{direction} ({} bytes)", bytes.len());
    }
}

/// Carries bytes between the program and the device until the program
/// closes the connection.
fn serve(stream: &mut TcpStream, device: &mut VirtualScpi, verbose: bool) -> io::Result<()> {
    stream.set_read_timeout(Some(TURN))?;
    stream.set_nodelay(true)?;
    let mut buffer = [0; 4096];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                if verbose {
                    show(">", &buffer[..count]);
                }
                device.write_all(&buffer[..count])?;
            }
            // Nothing was sent in this turn.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
        loop {
            match device.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if verbose {
                        show("<", &buffer[..count]);
                    }
                    stream.write_all(&buffer[..count])?;
                }
                // No reply is due yet.
                Err(error) if error.kind() == io::ErrorKind::TimedOut => break,
                Err(error) => return Err(error),
            }
        }
    }
}

fn run(options: &Options) -> io::Result<()> {
    let listener = TcpListener::bind(&options.listen)?;
    let address = listener.local_addr()?;
    let mut device = if options.generator {
        VirtualScpi::new()
    } else {
        VirtualScpi::without_generator()
    };
    device.set_quick(options.quick);
    for (channel, signal) in options.signals.iter().enumerate() {
        device.set_signal(channel + 1, *signal);
    }
    // The turn waits at the connection, not here.
    device.set_read_timeout(Duration::ZERO);
    println!(
        "Simulated Hantek {} listening on {address}. Press Ctrl+C to quit.",
        if options.generator { "2D72" } else { "2C72" }
    );
    if !address.ip().is_loopback() {
        println!("Warning: any computer that can reach {address} can connect.");
    }
    for stream in listener.incoming() {
        let mut stream = stream?;
        let peer = stream.peer_addr().map_or_else(
            |_| "unknown".to_string(),
            |peer: SocketAddr| peer.to_string(),
        );
        println!("Connected: {peer}");
        match serve(&mut stream, &mut device, options.verbose) {
            Ok(()) => println!("Disconnected: {peer}"),
            Err(error) => println!("Disconnected: {peer}: {error}"),
        }
        // As when the serial port of the device is closed: what was not
        // executed and not read is gone, and a command that waits, waits
        // no more.
        device.reopen();
    }
    Ok(())
}

fn main() -> ExitCode {
    let options = match options() {
        Ok(Some(options)) => options,
        Ok(None) => return ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Cannot listen on {}: {error}", options.listen);
            ExitCode::FAILURE
        }
    }
}
