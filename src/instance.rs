//! Keeps AutoKey to one running copy. Starting it again – for example while it sits in the
//! tray – brings the existing window to the front instead of opening a second AutoKey
//! (which would add a second tray icon and fight over the hotkeys).
//!
//! The first copy listens on a loopback port derived from the settings folder; a second
//! copy asks it to show itself and exits. Copies with different settings folders (e.g.
//! other users on the same computer) do not see each other.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

const REQUEST: &[u8] = b"AUTOKEY SHOW\n";
const REPLY: &[u8] = b"AUTOKEY OK\n";

pub enum Instance {
    /// This is the only AutoKey. The listener (if the port was free) receives "show" requests.
    First(Option<TcpListener>),
    /// Another AutoKey is running and has been asked to show its window.
    AlreadyRunning,
}

fn address() -> SocketAddr {
    let key = crate::platform::config_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
    // FNV-1a: stable across builds, so different versions of AutoKey find each other.
    let hash =
        key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3));
    // 24000–31999: below the ephemeral port ranges of Windows and macOS.
    SocketAddr::from((Ipv4Addr::LOCALHOST, 24_000 + (hash % 8_000) as u16))
}

/// Call before creating any window.
pub fn acquire() -> Instance {
    let addr = address();
    match TcpListener::bind(addr) {
        Ok(listener) => Instance::First(Some(listener)),
        Err(_) if ask_to_show(addr) => Instance::AlreadyRunning,
        // The port belongs to some other program: run normally, just without this check.
        Err(_) => Instance::First(None),
    }
}

fn read_line(stream: &mut TcpStream, expected: &[u8]) -> bool {
    let mut buf = [0u8; 32];
    let mut len = 0;
    while len < expected.len() {
        match stream.read(&mut buf[len..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => len += n,
        }
    }
    &buf[..len] == expected
}

fn ask_to_show(addr: SocketAddr) -> bool {
    // This process was just started by the user, so it may hand the right to come to the
    // foreground to the running AutoKey.
    #[cfg(windows)]
    // SAFETY: AllowSetForegroundWindow has no memory-safety preconditions.
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        AllowSetForegroundWindow(ASFW_ANY);
    }
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    // The running copy may still be starting up; give it a moment to answer.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    stream.write_all(REQUEST).is_ok() && read_line(&mut stream, REPLY)
}

/// Answers "show" requests from later copies on a background thread.
pub fn listen(listener: TcpListener, on_show: impl Fn() + Send + 'static) {
    let _ = std::thread::Builder::new().name("autokey-instance".into()).spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            if read_line(&mut stream, REQUEST) {
                let _ = stream.write_all(REPLY);
                on_show();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_copy_reaches_the_first() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        listen(listener, move || tx.send(()).unwrap());
        assert!(ask_to_show(addr));
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
    }

    #[test]
    fn an_unrelated_listener_is_not_mistaken_for_autokey() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });
        assert!(!ask_to_show(addr));
    }
}
