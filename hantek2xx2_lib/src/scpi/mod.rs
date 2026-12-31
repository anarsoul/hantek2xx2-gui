//! SCPI as hantek2xx2-fw speaks it, from the side of the computer: lines
//! out, replies in. See `docs/scpi.md` of the firmware.
//!
//! [`Scpi`] works over anything that is `Read + Write`: the serial port of
//! a device, or a TCP connection to one. Nothing in here knows what the commands mean; that is for what is built on it.
//!
//! What the firmware does that this relies on:
//!
//! - A line that has a query in it is answered with one line, the replies
//!   of its queries with `;` between them. A line without a query is not
//!   answered at all, so whether it did what it says is only known from
//!   `SYST:ERR?`. [`Scpi::command`] asks that in the same line.
//! - A query that fails answers `NAN` and puts the error into the queue.
//! - `WAV:DATA?` and `DISP:DATA?` answer a block: `#9`, the number of bytes
//!   as nine digits, the bytes, LF. The bytes may hold any value, an LF
//!   too, so a block is read by its length.
//! - The device answers when the command is done, not before: after
//!   `CAL:ZERO` that is 70 s. The time a reply is waited for is that of
//!   [`Scpi::set_timeout`], or the one given to [`Scpi::query_within`].
//!
//! OpenOSC, whose commands the firmware took, differs in the first of
//! these, and [`Replies::Separate`] is for it: what is built on this writes
//! its lines and reads the replies the same for both.

mod frame;

use std::borrow::Cow;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use log::{debug, trace};
use thiserror::Error;

pub use frame::{Frame, FrameChannel, FrameError, Preamble};

/// What the firmware takes of a line, in bytes, the LF not counted.
pub const LINE_MAX: usize = 128;
/// What a query that failed answers.
const FAILED: &str = "NAN";
/// The query of the error queue, and what it answers when it is empty.
const ERROR_QUERY: &str = "SYST:ERR?";
/// More errors than the queue of the firmware holds, which is 8: reading
/// it ends.
const ERRORS_MOST: usize = 16;
/// The query of a capture.
const FRAME_QUERY: &str = "WAVeform:FRAMe?";
/// How long the port has to be silent at the least when a capture was
/// asked for ahead: the device may be silent for 0.9 s before it answers.
const FRAME_QUIET: Duration = Duration::from_millis(1500);
/// How long nothing is done after a read that gave nothing, where the
/// port did not wait by itself.
const IDLE: Duration = Duration::from_millis(1);

/// An error of the device's queue, as `SYST:ERR?` tells it:
/// `-222,"Data out of range"`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeviceError {
    pub code: i32,
    pub message: String,
}

impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for DeviceError {}

impl DeviceError {
    /// Of a reply to `SYST:ERR?`; `Ok(None)` if it says that there is no
    /// error.
    fn parse(reply: &str) -> Result<Option<Self>, ScpiError> {
        let unexpected = || ScpiError::Unexpected {
            reply: reply.to_string(),
        };
        let (code, message) = reply.split_once(',').ok_or_else(unexpected)?;
        let code: i32 = code.trim().parse().map_err(|_| unexpected())?;
        let message = message.trim().trim_matches('"').to_string();
        Ok((code != 0).then_some(Self { code, message }))
    }
}

#[derive(Error, Debug)]
pub enum ScpiError {
    #[error("input/output error: {0}")]
    Io(#[from] io::Error),

    #[error("the device did not answer in time")]
    Timeout,

    #[error("the command is longer than the {LINE_MAX} characters the device accepts")]
    LineTooLong,

    #[error("the command has a line break in it")]
    LineBreak,

    #[error("the device reported an error: {0}")]
    Device(#[from] DeviceError),

    #[error("unexpected reply from the device: {reply}")]
    Unexpected { reply: String },

    #[error("{0}")]
    Frame(#[from] FrameError),
}

impl ScpiError {
    /// Whether the device seems to be gone: the port failed, not the
    /// device.
    pub fn is_io(&self) -> bool {
        matches!(self, Self::Io(_))
    }
}

/// How a device answers a line with several queries.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Replies {
    /// In one line, with `;` between the replies: hantek2xx2-fw.
    #[default]
    Joined,
    /// In a line for each query: OpenOSC. There a header after a `;` also
    /// goes on from the one before it, as IEEE 488.2 has it: `SYST:ERR?`
    /// after `TIM:SCAL 1` is `TIM:SYST:ERR?`, unless it begins with `:`.
    Separate,
}

impl Replies {
    /// A line as the device is to get it: each header from the root.
    fn line(self, line: &str) -> Cow<'_, str> {
        if self == Self::Joined || !line.contains(';') {
            return Cow::Borrowed(line);
        }
        let units: Vec<String> = line
            .split(';')
            .map(|unit| match unit.trim_start() {
                unit if unit.is_empty() || unit.starts_with([':', '*']) => unit.to_string(),
                unit => format!(":{unit}"),
            })
            .collect();
        Cow::Owned(units.join(";"))
    }

    /// How many lines the replies to a line are.
    fn lines(self, line: &str) -> usize {
        let query = |unit: &&str| {
            let header = unit.split_whitespace().next();
            header.is_some_and(|header| header.ends_with('?'))
        };
        match self {
            Self::Joined => 1,
            Self::Separate => line.split(';').filter(query).count().max(1),
        }
    }
}

/// The device as lines and replies.
pub struct Scpi<T> {
    port: T,
    replies: Replies,
    /// What was received and is not taken yet.
    received: Vec<u8>,
    timeout: Duration,
    /// A capture was asked for and its reply is not read yet: how long it
    /// may take. See [`Self::query_frame_and_next`].
    coming: Option<Duration>,
}

impl<T: Read + Write> Scpi<T> {
    /// `timeout` is how long a reply is waited for. A port that waits by
    /// itself when asked to read should do so for a short time, tens of
    /// ms: a reply is not waited for longer than `timeout` plus that.
    pub fn new(port: T, timeout: Duration) -> Self {
        Self {
            port,
            replies: Replies::default(),
            received: Vec::new(),
            timeout,
            coming: None,
        }
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// How the device answers a line with several queries.
    pub fn set_replies(&mut self, replies: Replies) {
        self.replies = replies;
    }

    /// What the lines go through.
    pub fn port(&self) -> &T {
        &self.port
    }

    pub fn port_mut(&mut self) -> &mut T {
        &mut self.port
    }

    pub fn into_port(self) -> T {
        self.port
    }

    /// Sends a line that has no query in it. The device does not answer
    /// one: whether it did what the line says is not known after this.
    /// See [`Self::command`].
    pub fn send(&mut self, line: &str) -> Result<(), ScpiError> {
        if line.contains(['\n', '\r']) {
            return Err(ScpiError::LineBreak);
        }
        if line.len() > LINE_MAX {
            return Err(ScpiError::LineTooLong);
        }
        self.drop_coming()?;
        self.write_line(line)
    }

    fn write_line(&mut self, line: &str) -> Result<(), ScpiError> {
        let line = self.replies.line(line);
        trace!("> {line}");
        self.port.write_all(line.as_bytes())?;
        self.port.write_all(b"\n")?;
        self.port.flush()?;
        Ok(())
    }

    /// Sends a line that has no query in it and asks in the same line
    /// whether there was an error. It returns when the device has done
    /// what the line says, or with the error.
    ///
    /// The error is the oldest of the queue: one of an earlier line that
    /// was sent with [`Self::send`] and not asked for comes first.
    pub fn command(&mut self, line: &str) -> Result<(), ScpiError> {
        self.command_within(line, self.timeout)
    }

    /// As [`Self::command`], for a command that takes longer than the
    /// others.
    pub fn command_within(&mut self, line: &str, timeout: Duration) -> Result<(), ScpiError> {
        let reply = self.query_within(&format!("{line};{ERROR_QUERY}"), timeout)?;
        match DeviceError::parse(&reply)? {
            Some(error) => Err(ScpiError::Device(error)),
            None => Ok(()),
        }
    }

    /// As [`Self::command`], for a command whose value is a block of
    /// bytes: `SOUR:ARB:DATA`. Its bytes may hold LF, and do not count to
    /// the length of the line.
    pub fn command_block(&mut self, header: &str, block: &[u8]) -> Result<(), ScpiError> {
        // A definite-length block: `#`, the number of digits of the
        // length, the length, the bytes. hantek2xx2-fw takes one only
        // after a space, and executes the line, the error query after the
        // block too, when its LF comes after the bytes.
        let length = block.len().to_string();
        let text = format!("{header} #{}{length};{ERROR_QUERY}", length.len());
        if text.contains(['\n', '\r']) {
            return Err(ScpiError::LineBreak);
        }
        if text.len() > LINE_MAX {
            return Err(ScpiError::LineTooLong);
        }
        self.drop_coming()?;
        let text = self.replies.line(&text).into_owned();
        // The block goes before the error query, the last unit.
        let (before, after) = text.split_at(text.rfind(';').unwrap_or(text.len()));
        let mut line = before.as_bytes().to_vec();
        line.extend_from_slice(block);
        line.extend_from_slice(after.as_bytes());
        line.push(b'\n');
        trace!("> {before}<{} bytes>{after}", block.len());
        self.port.write_all(&line)?;
        self.port.flush()?;
        let deadline = Instant::now() + self.timeout;
        let reply = self.read_rest(self.replies.lines(&text), deadline)?;
        trace!("< {reply}");
        match DeviceError::parse(&reply)? {
            Some(error) => Err(ScpiError::Device(error)),
            None => Ok(()),
        }
    }

    /// Sends a line with a query in it and returns the reply, without the
    /// end of the line. With several queries in the line the replies have
    /// `;` between them.
    pub fn query(&mut self, line: &str) -> Result<String, ScpiError> {
        self.query_within(line, self.timeout)
    }

    /// As [`Self::query`], for a reply that takes longer than the others.
    pub fn query_within(&mut self, line: &str, timeout: Duration) -> Result<String, ScpiError> {
        self.send(line)?;
        let deadline = Instant::now() + timeout;
        let reply = self.read_rest(self.replies.lines(line), deadline)?;
        trace!("< {reply}");
        Ok(reply)
    }

    /// A query that answers a number: `TIM:SCAL?`. A query that failed
    /// gives the error of the device.
    pub fn query_f64(&mut self, line: &str) -> Result<f64, ScpiError> {
        let reply = self.query(line)?;
        self.value(&reply, |text| text.parse::<f64>().ok())
    }

    /// A query that answers a whole number: `ACQ:MDEP?`.
    pub fn query_i64(&mut self, line: &str) -> Result<i64, ScpiError> {
        let reply = self.query(line)?;
        self.value(&reply, |text| text.parse::<i64>().ok())
    }

    /// A query that answers `1` or `0`: `CHAN1:DISP?`.
    pub fn query_bool(&mut self, line: &str) -> Result<bool, ScpiError> {
        let reply = self.query(line)?;
        self.value(&reply, |text| match text {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        })
    }

    /// A query that answers a word or a list: `TRIG:SWE?`, `WAV:PRE?`. As
    /// [`Self::query`], but a query that failed gives the error of the
    /// device.
    pub fn query_text(&mut self, line: &str) -> Result<String, ScpiError> {
        let reply = self.query(line)?;
        self.value(&reply, |text| Some(text.to_string()))
    }

    /// A query that answers a block: `WAV:DATA?`, `DISP:DATA?`. The bytes
    /// of the block.
    pub fn query_block(&mut self, line: &str) -> Result<Vec<u8>, ScpiError> {
        self.query_block_within(line, self.timeout)
    }

    /// As [`Self::query_block`], for a block that takes longer than the
    /// other replies: the screen takes about 1 s.
    pub fn query_block_within(
        &mut self,
        line: &str,
        timeout: Duration,
    ) -> Result<Vec<u8>, ScpiError> {
        self.send(line)?;
        match self.read_block(line, None, timeout)? {
            (Some(block), rest) if rest.is_empty() => Ok(block),
            // Nothing is left of a line with one query.
            (Some(_), rest) => Err(ScpiError::Unexpected { reply: rest }),
            // No block: the query failed, most likely.
            (None, reply) => self.value(&reply, |_| None),
        }
    }

    /// One capture, all channels that are on: `WAV:FRAM?`. While the
    /// scope runs the device waits for a capture that it did not send
    /// yet, or for more points of the one it sent. hantek2xx2-fw waits
    /// 0.9 s at the most and then answers `NAN` without an error: none
    /// here, nothing new yet, and the query is to be sent again. Earlier
    /// versions of it and OpenOSC wait for the time a capture takes and
    /// 1 s more, and fail with -230: `timeout` is to be longer than that.
    ///
    /// The error is asked for in the same line. The device reads all
    /// channels before it sends the block, so a block has the points of
    /// all of them; a capture that a key spoiled is not sent, and after
    /// three of them the reply is `NAN`. An error after a block is an
    /// error here all the same: the frame is not used.
    pub fn query_frame_within(&mut self, timeout: Duration) -> Result<Option<Frame>, ScpiError> {
        self.read_frame(false, timeout)
    }

    /// As [`Self::query_frame_within`], and asks for the next capture as
    /// soon as this one begins to come. The device has the query then when
    /// it is done with this one, and does not wait for the way of a reply
    /// and of a line: over WiFi they take a good part of the time of a
    /// capture.
    ///
    /// The next call of either gives that capture. Whatever else is asked
    /// before waits for it, and drops it. When no capture comes the next
    /// is not asked for, so the device never waits for two.
    pub fn query_frame_and_next(&mut self, timeout: Duration) -> Result<Option<Frame>, ScpiError> {
        self.read_frame(true, timeout)
    }

    /// Whether a capture was asked for that was not read:
    /// see [`Self::query_frame_and_next`].
    pub fn frame_is_coming(&self) -> bool {
        self.coming.is_some()
    }

    /// Reads the capture that was asked for ahead, if one was, and drops
    /// it: the next reply is that to the next line.
    fn drop_coming(&mut self) -> Result<(), ScpiError> {
        let Some(timeout) = self.coming else {
            return Ok(());
        };
        match self.read_frame(false, timeout) {
            Err(error @ (ScpiError::Io(_) | ScpiError::Timeout)) => Err(error),
            result => {
                debug!("a capture is dropped: {:?}", result.map(|it| it.is_some()));
                Ok(())
            }
        }
    }

    fn read_frame(&mut self, next: bool, timeout: Duration) -> Result<Option<Frame>, ScpiError> {
        let line = format!("{FRAME_QUERY};{ERROR_QUERY}");
        if self.coming.take().is_none() {
            self.write_line(&line)?;
        }
        let read = self.read_block(&line, next.then_some(&line), timeout);
        // It may come late: `discard_input` is to wait for it.
        if matches!(read, Err(ScpiError::Timeout)) {
            self.coming = Some(timeout);
        }
        let (block, rest) = read?;
        let Some((reply, error)) = rest.split_once(';') else {
            return Err(ScpiError::Unexpected { reply: rest });
        };
        if let Some(error) = DeviceError::parse(error)? {
            return Err(ScpiError::Device(error));
        }
        match block {
            Some(block) => Ok(Some(Frame::parse(&block)?)),
            None if reply.trim() == "NAN" => Ok(None),
            None => Err(ScpiError::Unexpected { reply: rest }),
        }
    }

    /// Reads the reply to `line`, whose first query answers a block. The
    /// bytes of the block and what follows it in the line, or no block and
    /// the line. Once a block begins, `next` is sent, a query of a capture.
    fn read_block(
        &mut self,
        line: &str,
        next: Option<&String>,
        timeout: Duration,
    ) -> Result<(Option<Vec<u8>>, String), ScpiError> {
        let deadline = Instant::now() + timeout;
        let lines = self.replies.lines(line);
        self.fill(2, deadline)?;
        if self.received[0] != b'#' {
            return Ok((None, self.read_rest(lines, deadline)?));
        }
        if let Some(next) = next {
            self.write_line(next)?;
            self.coming = Some(timeout);
        }
        let unexpected = |text: &[u8]| ScpiError::Unexpected {
            reply: String::from_utf8_lossy(text).into_owned(),
        };
        let digits = match self.received[1] {
            digit @ b'1'..=b'9' => usize::from(digit - b'0'),
            _ => return Err(unexpected(&self.received[..2])),
        };
        self.fill(2 + digits, deadline)?;
        let header = &self.received[..2 + digits];
        let len: usize = std::str::from_utf8(&header[2..])
            .ok()
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| unexpected(header))?;
        self.fill(2 + digits + len, deadline)?;
        let block = self.received[2 + digits..2 + digits + len].to_vec();
        self.received.drain(..2 + digits + len);
        trace!("< block of {len} bytes");
        Ok((Some(block), self.read_rest(lines, deadline)?))
    }

    /// The rest of the replies to a line, `lines` lines of them, with `;`
    /// between.
    fn read_rest(&mut self, lines: usize, deadline: Instant) -> Result<String, ScpiError> {
        let mut rest = self.read_line(deadline)?;
        for _ in 1..lines {
            rest.push(';');
            rest.push_str(&self.read_line(deadline)?);
        }
        Ok(rest)
    }

    /// Reads and removes the oldest error of the device's queue; `None`
    /// if it is empty.
    pub fn next_error(&mut self) -> Result<Option<DeviceError>, ScpiError> {
        let reply = self.query(ERROR_QUERY)?;
        DeviceError::parse(&reply)
    }

    /// Reads the queue of the device empty: its errors, the oldest first.
    pub fn errors(&mut self) -> Result<Vec<DeviceError>, ScpiError> {
        let mut errors = Vec::new();
        while errors.len() < ERRORS_MOST {
            match self.next_error()? {
                Some(error) => errors.push(error),
                None => break,
            }
        }
        Ok(errors)
    }

    /// Drops what was received and not taken: after a reply that did not
    /// come in time, what comes late is not the reply to the next query.
    /// It waits `quiet` for more to come, and again after each byte that
    /// does; longer if a capture was asked for ahead.
    pub fn discard_input(&mut self, quiet: Duration) -> Result<(), ScpiError> {
        let quiet = match self.coming.take() {
            Some(_) => quiet.max(FRAME_QUIET),
            None => quiet,
        };
        loop {
            self.received.clear();
            match self.fill(1, Instant::now() + quiet) {
                Ok(()) => continue,
                Err(ScpiError::Timeout) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
    }

    /// What a reply says, or the error of the device if it is that of a
    /// query that failed.
    fn value<V>(
        &mut self,
        reply: &str,
        parse: impl FnOnce(&str) -> Option<V>,
    ) -> Result<V, ScpiError> {
        let unexpected = || ScpiError::Unexpected {
            reply: reply.to_string(),
        };
        if reply.trim() == FAILED {
            return Err(match self.next_error()? {
                Some(error) => ScpiError::Device(error),
                None => unexpected(),
            });
        }
        parse(reply.trim()).ok_or_else(unexpected)
    }

    /// Receives until there are `count` bytes that are not taken yet.
    fn fill(&mut self, count: usize, deadline: Instant) -> Result<(), ScpiError> {
        let mut buffer = [0u8; 4096];
        while self.received.len() < count {
            match self.port.read(&mut buffer) {
                Ok(0) => std::thread::sleep(IDLE),
                Ok(n) => {
                    self.received.extend_from_slice(&buffer[..n]);
                    continue;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(ScpiError::Io(error)),
            }
            if Instant::now() >= deadline {
                return Err(ScpiError::Timeout);
            }
        }
        Ok(())
    }

    /// Takes a line of what is received, without its end.
    fn read_line(&mut self, deadline: Instant) -> Result<String, ScpiError> {
        let mut searched = 0;
        let end = loop {
            if let Some(at) = self.received[searched..].iter().position(|&b| b == b'\n') {
                break searched + at;
            }
            searched = self.received.len();
            self.fill(searched + 1, deadline)?;
        };
        let line: Vec<u8> = self.received.drain(..=end).collect();
        let text = String::from_utf8_lossy(&line[..end]);
        Ok(text.trim_end_matches('\r').to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// A port that answers each line written to it with the next of the
    /// replies it was given, a few bytes at a time.
    struct Script {
        replies: VecDeque<Vec<u8>>,
        sent: Vec<u8>,
        pending: VecDeque<u8>,
    }

    impl Script {
        fn new(replies: &[&[u8]]) -> Scpi<Self> {
            let port = Self {
                replies: replies.iter().map(|reply| reply.to_vec()).collect(),
                sent: Vec::new(),
                pending: VecDeque::new(),
            };
            Scpi::new(port, Duration::from_millis(50))
        }
    }

    impl Write for Script {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.sent.extend_from_slice(buf);
            if buf.contains(&b'\n')
                && let Some(reply) = self.replies.pop_front()
            {
                self.pending.extend(reply);
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Read for Script {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pending.is_empty() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let count = buf.len().min(3).min(self.pending.len());
            for (to, byte) in buf.iter_mut().zip(self.pending.drain(..count)) {
                *to = byte;
            }
            Ok(count)
        }
    }

    #[test]
    fn queries() {
        let mut scpi = Script::new(&[b"1.0e-03\r\n", b"3072\n", b"1\n", b"CHAN1;NORM\n"]);
        assert_eq!(scpi.query_f64("TIM:SCAL?").unwrap(), 1e-3);
        assert_eq!(scpi.query_i64("ACQ:MDEP?").unwrap(), 3072);
        assert!(scpi.query_bool("CHAN1:DISP?").unwrap());
        assert_eq!(
            scpi.query("TRIG:EDGE:SOUR?;TRIG:SWE?").unwrap(),
            "CHAN1;NORM"
        );
        assert_eq!(
            scpi.port().sent,
            b"TIM:SCAL?\nACQ:MDEP?\nCHAN1:DISP?\nTRIG:EDGE:SOUR?;TRIG:SWE?\n"
        );
    }

    #[test]
    fn failed_query_gives_the_error_of_the_device() {
        let mut scpi = Script::new(&[b"NAN\n", b"-230,\"Data corrupt or stale\"\n"]);
        match scpi.query_f64("MEAS?") {
            Err(ScpiError::Device(error)) => {
                assert_eq!(error.code, -230);
                assert_eq!(error.message, "Data corrupt or stale");
                assert_eq!(error.to_string(), "Data corrupt or stale (-230)");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn command_asks_for_the_error() {
        let mut scpi = Script::new(&[b"0,\"No error\"\n", b"-222,\"Data out of range\"\n"]);
        scpi.command("CHAN1:SCAL 1").unwrap();
        assert!(matches!(
            scpi.command("CHAN1:OFFS 1000"),
            Err(ScpiError::Device(DeviceError { code: -222, .. }))
        ));
        assert_eq!(
            scpi.port().sent,
            b"CHAN1:SCAL 1;SYST:ERR?\nCHAN1:OFFS 1000;SYST:ERR?\n"
        );
    }

    #[test]
    fn block_is_read_by_its_length() {
        let mut scpi = Script::new(&[b"#9000000005a\n\x00;b\n", b"7\n"]);
        assert_eq!(scpi.query_block("WAV:DATA?").unwrap(), b"a\n\x00;b");
        // The line of the block is taken whole: the next reply is its own.
        assert_eq!(scpi.query_i64("X?").unwrap(), 7);
    }

    #[test]
    fn command_with_a_block() {
        let mut scpi = Script::new(&[b"0,\"No error\"\n", b"-223,\"Too much data\"\n"]);
        scpi.command_block("SOUR:ARB:DATA", b"\n\x00;a").unwrap();
        assert!(matches!(
            scpi.command_block("SOUR:ARB:DATA", &[0; 12]),
            Err(ScpiError::Device(DeviceError { code: -223, .. }))
        ));
        let mut sent = b"SOUR:ARB:DATA #14\n\x00;a;SYST:ERR?\n".to_vec();
        sent.extend_from_slice(b"SOUR:ARB:DATA #212");
        sent.extend_from_slice(&[0; 12]);
        sent.extend_from_slice(b";SYST:ERR?\n");
        assert_eq!(scpi.port().sent, sent);
    }

    #[test]
    fn block_that_is_none() {
        let mut scpi = Script::new(&[b"NAN\n", b"-230,\"Data corrupt or stale\"\n"]);
        assert!(matches!(
            scpi.query_block("WAV:DATA?"),
            Err(ScpiError::Device(DeviceError { code: -230, .. }))
        ));
        let mut scpi = Script::new(&[b"#0abc\n"]);
        assert!(matches!(
            scpi.query_block("WAV:DATA?"),
            Err(ScpiError::Unexpected { .. })
        ));
    }

    #[test]
    fn frame_or_nothing_new() {
        let mut scpi = Script::new(&[
            b"#900000005012,1,2,1e-6,3072\nCHAN1,0,0,2,1,1e-6,0,0,1,0,128\nab;0,\"No error\"\n",
            b"NAN;0,\"No error\"\n",
            b"NAN;-230,\"Data corrupt or stale\"\n",
            b"1;0,\"No error\"\n",
        ]);
        let timeout = Duration::from_millis(50);
        let frame = scpi.query_frame_within(timeout).unwrap().unwrap();
        assert_eq!(frame.sequence, 12);
        assert_eq!(frame.channels[0].points, *b"ab");
        // Nothing new within the time that hantek2xx2-fw waits.
        assert_eq!(scpi.query_frame_within(timeout).unwrap(), None);
        // Nothing within the time of a capture, as earlier versions and
        // OpenOSC tell it.
        assert!(matches!(
            scpi.query_frame_within(timeout),
            Err(ScpiError::Device(DeviceError { code: -230, .. }))
        ));
        assert!(matches!(
            scpi.query_frame_within(timeout),
            Err(ScpiError::Unexpected { .. })
        ));
    }

    /// A reply to the query of a frame, with the capture `sequence`.
    fn frame_reply(sequence: u32) -> Vec<u8> {
        let text = format!("{sequence},1,2,1e-6,3072\nCHAN1,0,0,2,1,1e-6,0,0,1,0,128\nab");
        format!("#9{:09}{text};0,\"No error\"\n", text.len()).into_bytes()
    }

    #[test]
    fn next_frame_is_asked_for_while_one_comes() {
        let (first, second) = (frame_reply(12), frame_reply(13));
        let nothing = b"NAN;0,\"No error\"\n";
        let mut scpi = Script::new(&[&first, &second, nothing, &first]);
        let timeout = Duration::from_millis(50);
        let asked = |scpi: &Scpi<Script>| {
            let sent = &scpi.port().sent;
            sent.iter().filter(|&&byte| byte == b'\n').count()
        };
        for (sequence, lines) in [(12, 2), (13, 3)] {
            let frame = scpi.query_frame_and_next(timeout).unwrap().unwrap();
            assert_eq!((frame.sequence, asked(&scpi)), (sequence, lines));
            assert!(scpi.frame_is_coming());
        }
        // Without a capture the next is not asked for.
        assert_eq!(scpi.query_frame_and_next(timeout).unwrap(), None);
        assert!(asked(&scpi) == 3 && !scpi.frame_is_coming());
        let frame = scpi.query_frame_within(timeout).unwrap().unwrap();
        assert_eq!((frame.sequence, asked(&scpi)), (12, 4));
        assert!(!scpi.frame_is_coming());
    }

    /// The reply to another line is not mistaken for the frame that was
    /// asked for before it.
    #[test]
    fn frame_that_comes_is_not_the_next_reply() {
        let frame = frame_reply(12);
        let error = b"0,\"No error\"\n";
        let mut scpi = Script::new(&[&frame, &frame, b"7\n", &frame, &frame, error]);
        let timeout = Duration::from_millis(50);
        scpi.query_frame_and_next(timeout).unwrap().unwrap();
        assert_eq!(scpi.query_i64("X?").unwrap(), 7);
        scpi.query_frame_and_next(timeout).unwrap().unwrap();
        scpi.command_block("SOUR:ARB:DATA", b"ab").unwrap();
        assert!(!scpi.frame_is_coming());
    }

    /// One that does not come in time is waited for by `discard_input`.
    #[test]
    fn frame_that_does_not_come() {
        let frame = frame_reply(12);
        let mut scpi = Script::new(&[&frame, b"", b"7\n"]);
        scpi.query_frame_and_next(Duration::from_millis(50))
            .unwrap()
            .unwrap();
        assert!(matches!(scpi.query("X?"), Err(ScpiError::Timeout)));
        scpi.discard_input(Duration::from_millis(5)).unwrap();
        assert_eq!(scpi.query_i64("X?").unwrap(), 7);
    }

    #[test]
    fn replies_in_a_line_each() {
        let mut scpi = Script::new(&[
            b"1e-3\nCHAN1\n",
            b"0,\"No error\"\n",
            b"#9000000038\n12,1\nCHAN1,0,0,2,1,1e-6,0,0,1,0,128\nab\n-230,\"Data corrupt or stale\"\n",
            b"NAN\n-230,\"Data corrupt or stale\"\n",
            b"1\n",
        ]);
        scpi.set_replies(Replies::Separate);
        assert_eq!(
            scpi.query("TIM:SCAL?;TRIG:EDGE:SOUR?").unwrap(),
            "1e-3;CHAN1"
        );
        scpi.command("*CLS;TIM:SCAL 1;*WAI").unwrap();
        // A header after a `;` is from the root.
        let sent = ":TIM:SCAL?;:TRIG:EDGE:SOUR?\n*CLS;:TIM:SCAL 1;*WAI;:SYST:ERR?\n";
        assert_eq!(scpi.port().sent, sent.as_bytes());
        // The error after a block, and after none, is of the same line.
        for _ in 0..2 {
            assert!(matches!(
                scpi.query_frame_within(Duration::from_millis(50)),
                Err(ScpiError::Device(DeviceError { code: -230, .. }))
            ));
        }
        assert!(scpi.query_bool("CHAN1:DISP?").unwrap());
    }

    #[test]
    fn errors_are_read_until_there_is_none() {
        let mut scpi = Script::new(&[
            b"-113,\"Undefined header\"\n",
            b"-222,\"Data out of range\"\n",
            b"0,\"No error\"\n",
        ]);
        let codes: Vec<i32> = scpi.errors().unwrap().iter().map(|e| e.code).collect();
        assert_eq!(codes, [-113, -222]);
    }

    #[test]
    fn no_reply_is_a_timeout() {
        let mut scpi = Script::new(&[]);
        assert!(matches!(scpi.query("*IDN?"), Err(ScpiError::Timeout)));
        // Half a reply too.
        let mut scpi = Script::new(&[b"hantek"]);
        assert!(matches!(scpi.query("*IDN?"), Err(ScpiError::Timeout)));
        scpi.discard_input(Duration::from_millis(5)).unwrap();
    }

    #[test]
    fn lines_that_cannot_be_sent() {
        let mut scpi = Script::new(&[]);
        assert!(matches!(scpi.send("RUN\nSTOP"), Err(ScpiError::LineBreak)));
        let long = "X".repeat(LINE_MAX + 1);
        assert!(matches!(scpi.send(&long), Err(ScpiError::LineTooLong)));
        assert!(scpi.port().sent.is_empty());
    }
}
