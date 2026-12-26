//! Bound a setup-only, loopback SDK probe by a total deadline. Controller
//! count is a read-only request shared by OpenRGB protocol versions 0 through
//! 6. No version exchange, device discovery, mode selection or LED commands.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const COUNT_REQUEST: [u8; 16] = *b"ORGB\0\0\0\0\0\0\0\0\0\0\0\0";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Endpoint {
    #[default]
    Offline,
    Occupied,
    Ready(u32),
}

impl Endpoint {
    pub(crate) fn count(self) -> Option<u32> {
        match self {
            Self::Ready(count) => Some(count),
            _ => None,
        }
    }
}

pub(crate) fn status(timeout: Duration) -> Endpoint {
    query(
        SocketAddr::from((Ipv4Addr::LOCALHOST, crate::OPENRGB_PORT)),
        timeout,
    )
}

fn query(address: SocketAddr, timeout: Duration) -> Endpoint {
    if timeout.is_zero() || !address.ip().is_loopback() {
        return Endpoint::Offline;
    }
    let deadline = Instant::now() + timeout;
    let Ok(mut stream) = TcpStream::connect_timeout(&address, timeout) else {
        return Endpoint::Offline;
    };
    read_count(&mut stream, deadline).map_or(Endpoint::Occupied, Endpoint::Ready)
}

fn read_count(stream: &mut TcpStream, deadline: Instant) -> Option<u32> {
    stream
        .set_write_timeout(Some(deadline.checked_duration_since(Instant::now())?))
        .ok()?;
    stream.write_all(&COUNT_REQUEST).ok()?;

    // Ignore a bounded number of asynchronous device-list notifications.
    // Read only a fixed-size header and count, never a peer-provided length.
    for _ in 0..4 {
        let mut header = [0; 16];
        read_before(stream, &mut header, deadline).ok()?;
        if &header[..4] != b"ORGB" {
            return None;
        }
        let packet = u32::from_le_bytes(header[8..12].try_into().ok()?);
        let len = u32::from_le_bytes(header[12..].try_into().ok()?);
        if packet == 100 && len == 0 {
            continue;
        }
        if header[4..8] != [0; 4] || packet != 0 || len != 4 {
            return None;
        }
        let mut count = [0; 4];
        read_before(stream, &mut count, deadline).ok()?;
        return Some(u32::from_le_bytes(count));
    }
    None
}

fn read_before(stream: &mut TcpStream, mut dst: &mut [u8], deadline: Instant) -> io::Result<()> {
    while !dst.is_empty() {
        let timeout = deadline
            .checked_duration_since(Instant::now())
            .ok_or(io::ErrorKind::TimedOut)?;
        stream.set_read_timeout(Some(timeout))?;
        let n = stream.read(dst)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        dst = &mut dst[n..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn reply(bytes: &[u8]) -> Endpoint {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = socket.local_addr().unwrap();
        std::thread::scope(|scope| {
            let client = scope.spawn(|| query(address, Duration::from_secs(2)));
            let (mut stream, _) = socket.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0; 16];
            stream.read_exact(&mut request).unwrap();
            assert_eq!(request, COUNT_REQUEST);
            for chunk in bytes.chunks(3) {
                if stream.write_all(chunk).is_err() {
                    break;
                }
            }
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let result = client.join().unwrap();
            // The one count request is the only traffic. No controller writes.
            assert!(!matches!(stream.read(&mut [0; 1]), Ok(1)));
            result
        })
    }

    #[test]
    fn sdk_count_accepts_zero_and_split_frames_and_ignores_list_notifications() {
        for count in [0u32, 1, 96] {
            let mut bytes = COUNT_REQUEST.to_vec();
            bytes[8] = 100;
            let mut header = COUNT_REQUEST;
            header[12] = 4;
            bytes.extend_from_slice(&header);
            bytes.extend_from_slice(&count.to_le_bytes());
            assert_eq!(reply(&bytes), Endpoint::Ready(count));
        }
    }

    #[test]
    fn a_tcp_connection_or_unrelated_service_is_not_an_sdk() {
        assert_eq!(reply(b""), Endpoint::Occupied);
        assert_eq!(reply(b"HTTP/1.1 200 OK\r\n"), Endpoint::Occupied);
        let mut bytes = COUNT_REQUEST;
        bytes[12..].fill(0xff);
        assert_eq!(reply(&bytes), Endpoint::Occupied);
        bytes[12..].copy_from_slice(&4u32.to_le_bytes());
        bytes[8] = 1;
        assert_eq!(reply(&bytes), Endpoint::Occupied);
    }

    #[test]
    fn a_silent_peer_cannot_extend_the_total_probe_deadline() {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = socket.local_addr().unwrap();
        let started = Instant::now();
        // Keep the listener alive without ever sending a reply.
        assert_eq!(
            query(address, Duration::from_millis(100)),
            Endpoint::Occupied
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
