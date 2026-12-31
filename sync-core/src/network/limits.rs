//! Incoming connection admission and absolute authentication deadlines.

use std::{
    collections::BTreeMap,
    io,
    net::{IpAddr, Shutdown, TcpStream},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

pub(super) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_INCOMING: usize = 4;
const MAX_PER_SOURCE: usize = 2;

/// Count connections by their TCP source address, never by an untrusted Hello identity.
#[derive(Default)]
pub(super) struct Incoming(Mutex<BTreeMap<IpAddr, usize>>);
impl Incoming {
    pub(super) fn reserve(self: &Arc<Self>, source: IpAddr) -> Option<IncomingSlot> {
        let mut active = self.0.lock().unwrap();
        if active.values().sum::<usize>() >= MAX_INCOMING
            || active.get(&source).copied().unwrap_or(0) >= MAX_PER_SOURCE
        {
            return None;
        }
        *active.entry(source).or_default() += 1;
        Some(IncomingSlot { incoming: self.clone(), source })
    }
}

/// Own capacity until the handler ends, including errors, spawn failure and unwinding.
pub(super) struct IncomingSlot {
    incoming: Arc<Incoming>,
    source: IpAddr,
}
impl Drop for IncomingSlot {
    fn drop(&mut self) {
        let mut active = self.incoming.0.lock().unwrap();
        if let Some(count) = active.get_mut(&self.source) {
            *count -= 1;
            if *count == 0 { active.remove(&self.source); }
        }
    }
}

/// Idle socket timeouts alone reset on progress. Shut down the socket at an absolute
/// deadline instead; dropping this guard after authentication cancels the watchdog.
/// Admission bounds both watchdog and handler threads. No store/socket-list locks are held.
pub(super) struct HandshakeDeadline(mpsc::Sender<()>);
impl HandshakeDeadline {
    pub(super) fn new(stream: &TcpStream, timeout: Duration) -> io::Result<Self> {
        let expires = Instant::now() + timeout;
        let stream = stream.try_clone()?;
        let (cancel, receive) = mpsc::channel();
        thread::Builder::new().name("monogram-sync-deadline".into()).spawn(move || {
            if matches!(receive.recv_timeout(expires.saturating_duration_since(Instant::now())), Err(mpsc::RecvTimeoutError::Timeout)) {
                let _ = stream.shutdown(Shutdown::Both);
            }
        })?;
        Ok(Self(cancel))
    }
}
impl Drop for HandshakeDeadline {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener},
        thread,
    };

    #[test]
    fn one_source_cannot_reserve_every_incoming_slot() {
        let incoming = Arc::new(Incoming::default());
        let first = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));
        let second = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 11));
        let third = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 12));
        let a = incoming.reserve(first).unwrap();
        let b = incoming.reserve(first).unwrap();
        assert!(incoming.reserve(first).is_none());
        let c = incoming.reserve(second).unwrap();
        let d = incoming.reserve(third).unwrap();
        assert!(incoming.reserve(second).is_none(), "global cap still applies");
        drop(a);
        assert!(incoming.reserve(first).is_some(), "dropping a slot restores capacity");
        drop((b, c, d));
        assert!(incoming.0.lock().unwrap().is_empty(), "idle source entries are removed");
    }

    #[test]
    fn unwinding_releases_connection_capacity() {
        let incoming = Arc::new(Incoming::default());
        let source = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let slot = incoming.reserve(source).unwrap();
        assert!(std::panic::catch_unwind(move || {
            let _slot = slot;
            panic!("simulated handler failure");
        }).is_err());
        let a = incoming.reserve(source).unwrap();
        let b = incoming.reserve(source).unwrap();
        assert!(incoming.reserve(source).is_none());
        drop((a, b));
    }

    fn sockets() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server = listener.accept().unwrap().0;
        server.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        (server, client)
    }

    #[test]
    fn authentication_deadline_expires_despite_continuing_io_progress() {
        let (mut server, mut client) = sockets();
        let _deadline = HandshakeDeadline::new(&server, Duration::from_millis(150)).unwrap();
        let sender = thread::spawn(move || {
            for _ in 0..100 {
                if client.write_all(b"x").is_err() { break; }
                thread::sleep(Duration::from_millis(10));
            }
        });
        let started = Instant::now();
        let mut received = 0;
        let mut byte = [0];
        while let Ok(1) = server.read(&mut byte) { received += 1; }
        assert!(received > 0, "exercise progress, not an idle socket");
        assert!(started.elapsed() < Duration::from_secs(1), "progress must not reset the deadline");
        sender.join().unwrap();
    }

    #[test]
    fn authentication_completion_disarms_the_deadline() {
        let (mut server, mut client) = sockets();
        let deadline = HandshakeDeadline::new(&server, Duration::from_millis(40)).unwrap();
        drop(deadline);
        let sender = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            client.write_all(b"authenticated").unwrap();
        });
        let mut bytes = [0; 13];
        server.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"authenticated");
        sender.join().unwrap();
    }
}
