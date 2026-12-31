//! A device on a TCP port: the virtual device of hantek2xx2-fw, which is
//! the firmware run on the computer, or a serial port that another
//! computer has put on the network.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Where the virtual device of hantek2xx2-fw listens unless it is told
/// otherwise.
pub const VIRTUAL_DEVICE: &str = "127.0.0.1:5025";

/// How long a connection is waited for.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a read waits for bytes. The client reads again until its own
/// time is up.
const READ_TIMEOUT: Duration = Duration::from_millis(10);

/// Has the system send again what was not acknowledged after 20 ms, or
/// what the way there and back takes if that is longer, and not after
/// 200 ms at the least. A query is one small packet, and the device sends
/// nothing until it comes: over WiFi, where packets are lost, that wait was
/// most of the time.
///
/// Linux has this since 6.15. Without it all works as before.
#[cfg(target_os = "linux")]
fn send_again_soon(stream: &TcpStream) {
    use std::os::fd::AsRawFd;

    /// Of `linux/tcp.h`; its value is in us.
    const TCP_RTO_MIN_US: libc::c_int = 45;
    let least: libc::c_int = 20_000;
    // Safety: the descriptor is open, and the value as long as it says.
    let result = unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::IPPROTO_TCP,
            TCP_RTO_MIN_US,
            (&raw const least).cast(),
            size_of_val(&least) as libc::socklen_t,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        log::debug!("lost packets are sent again late: {error}");
    }
}

#[cfg(not(target_os = "linux"))]
fn send_again_soon(_stream: &TcpStream) {}

/// Whether a program listens at `address`, an address of this computer.
///
/// It does not connect to find out: the virtual device serves one
/// connection at a time, and those that only looked would wait in its
/// queue while a program is connected, 0.1 s each once it is their turn.
/// An address that is in use cannot be taken, and that is tried here: the
/// program that has it does not notice.
pub fn is_listening(address: &str) -> bool {
    matches!(
        TcpListener::bind(address),
        Err(error) if error.kind() == io::ErrorKind::AddrInUse
    )
}

/// The error of a connection that the device has closed.
pub fn closed() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "the device closed the connection",
    )
}

/// An open connection.
pub struct TcpPort {
    stream: TcpStream,
}

impl TcpPort {
    /// Connects to `address`, `127.0.0.1:5025`.
    pub fn open(address: &str) -> io::Result<Self> {
        let resolved = address
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::other("the address has no host"))?;
        let stream = TcpStream::connect_timeout(&resolved, CONNECT_TIMEOUT)?;
        stream.set_read_timeout(Some(READ_TIMEOUT))?;
        stream.set_nodelay(true)?;
        send_again_soon(&stream);
        Ok(Self { stream })
    }

    /// Whether the other side has closed the connection. Takes nothing of
    /// what was received, and sends nothing.
    pub fn is_closed(&self) -> bool {
        match self.stream.peek(&mut [0]) {
            Ok(count) => count == 0,
            Err(error) => !matches!(
                error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ),
        }
    }
}

impl Drop for TcpPort {
    /// Ends the connection, after what was sent. Closing it does so only
    /// with the last handle of it, and another process may have one: seen
    /// on Windows, where the device took the next connection seconds later.
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Write);
    }
}

impl Read for TcpPort {
    /// The end of the connection is an error: the device is gone, and not
    /// only silent.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.stream.read(buf)? {
            0 if !buf.is_empty() => Err(closed()),
            count => Ok(count),
        }
    }
}

impl Write for TcpPort {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_is_seen_without_a_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        assert!(is_listening(&address));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        // With a program connected too.
        let _port = TcpPort::open(&address).unwrap();
        assert!(is_listening(&address));
        drop(listener);
        assert!(!is_listening("no address"));
    }

    /// Replies that come while a read gives up are not lost.
    #[test]
    fn late_replies_all_come() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut port = TcpPort::open(&listener.local_addr().unwrap().to_string()).unwrap();
        let (mut other, _) = listener.accept().unwrap();
        std::thread::spawn(move || {
            let mut number = [0];
            while let Ok(1) = other.read(&mut number) {
                // Around the time that a read waits, in steps of 0.1 ms.
                std::thread::sleep(Duration::from_micros(8_000 + 100 * (number[0] as u64 % 40)));
                other.write_all(&number).unwrap();
            }
        });
        for number in 0..250 {
            port.write_all(&[number]).unwrap();
            let since = std::time::Instant::now();
            let mut reply = [0];
            while port.read(&mut reply).is_err() {
                assert!(
                    since.elapsed() < Duration::from_secs(5),
                    "reply {number} was lost"
                );
            }
            assert_eq!(reply, [number]);
        }
    }

    /// Also while there is another handle of the connection.
    #[test]
    fn dropping_it_ends_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut port = TcpPort::open(&listener.local_addr().unwrap().to_string()).unwrap();
        let (mut other, _) = listener.accept().unwrap();
        let _handle = port.stream.try_clone().unwrap();
        port.write_all(b"SYST:REM OFF\n").unwrap();
        drop(port);
        other
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut sent = String::new();
        other.read_to_string(&mut sent).unwrap();
        assert_eq!(sent, "SYST:REM OFF\n");
    }

    #[test]
    fn closed_connection_is_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut port = TcpPort::open(&listener.local_addr().unwrap().to_string()).unwrap();
        let (mut other, _) = listener.accept().unwrap();
        // Silent, but there.
        assert!(!port.is_closed());
        assert!(matches!(
            port.read(&mut [0; 8]).unwrap_err().kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ));
        other.write_all(b"1\n").unwrap();
        drop(other);
        // What came before the end is read first.
        let mut read = [0; 2];
        port.read_exact(&mut read).unwrap();
        assert_eq!(&read, b"1\n");
        assert_eq!(
            port.read(&mut [0; 8]).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert!(port.is_closed());
    }
}
