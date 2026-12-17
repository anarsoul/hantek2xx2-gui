//! The virtual device of hantek2xx2-fw for the tests of both crates: the
//! firmware itself, run on the computer, with a model of the hardware.
//!
//! The tests that need it are skipped unless `HANTEK2XX2_SIM` names the
//! program, with its whole path. In the repository of the firmware:
//!
//!     cargo build --profile sim --target host-tuple --no-default-features
//!
//! makes it, `target/<host>/sim/hantek2xx2-fw`.

use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// The virtual device, until it is dropped.
pub struct Simulator {
    child: Child,
    pub address: String,
    /// Kept open: the program ends if it cannot write there.
    messages: BufReader<ChildStderr>,
}

impl Simulator {
    /// Starts one, with its default settings. `arguments` are those of the
    /// program, `["--ch1", "sine,1000,2"]`. None if there is none to run.
    pub fn start(arguments: &[&str]) -> Option<Self> {
        let Some(program) = std::env::var_os("HANTEK2XX2_SIM") else {
            eprintln!("skipped: HANTEK2XX2_SIM is not set");
            return None;
        };
        // Each test has one of its own, at a port of its own. Below those
        // that the system gives to connections.
        static NEXT: AtomicU16 = AtomicU16::new(0);
        let base = 10_000 + (std::process::id() % 100) as u16 * 100;
        // Another program may have the port: the next one then.
        for _ in 0..10 {
            let port = base + NEXT.fetch_add(1, Ordering::Relaxed);
            if let Some(simulator) = Self::at(&program, format!("127.0.0.1:{port}"), arguments) {
                return Some(simulator);
            }
        }
        panic!("the virtual device does not listen");
    }

    /// None if the program ends without listening at `address`.
    fn at(program: &OsStr, address: String, arguments: &[&str]) -> Option<Self> {
        let mut child = Command::new(program)
            .args(["--headless", "--quiet", "--listen", &address])
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("HANTEK2XX2_SIM is to be the virtual device of hantek2xx2-fw");
        let messages = BufReader::new(child.stderr.take().unwrap());
        let mut simulator = Self {
            child,
            address,
            messages,
        };
        // It says `SCPI on` once it listens.
        let mut line = String::new();
        while !line.starts_with("SCPI on") {
            line.clear();
            if simulator.messages.read_line(&mut line).unwrap() == 0 {
                return None;
            }
        }
        simulator.wait_for_a_capture().unwrap();
        Some(simulator)
    }

    /// The scope stands still for the first 0.3 s after the start.
    fn wait_for_a_capture(&self) -> io::Result<()> {
        let mut to = TcpStream::connect(&self.address)?;
        let mut from = BufReader::new(to.try_clone()?);
        let mut state = String::new();
        let since = Instant::now();
        while !["TD", "AUTO"].contains(&state.trim_end()) {
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "the virtual device does not capture: {state}"
            );
            thread::sleep(Duration::from_millis(10));
            to.write_all(b"TRIG:STAT?\n")?;
            state.clear();
            from.read_line(&mut state)?;
        }
        Ok(())
    }
}

impl Drop for Simulator {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
