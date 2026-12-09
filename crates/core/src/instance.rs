//! Keeps Tetherworks to one running copy.
//!
//! The first copy claims a localhost port and listens on it. Launching the app again finds
//! the port taken, asks the running copy to bring its window to the front, then exits before
//! opening a window of its own.
//!
//! Handshake (all on 127.0.0.1):
//!   running copy → "tetherworks <pid>\n"
//!   new launch   → "show\n"
//! The pid lets the new launch, which Windows treats as the app the user just opened, pass its
//! permission to take focus to the running copy. Without that, Windows usually only flashes
//! the taskbar button instead of bringing the window forward.

use eframe::egui;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

/// Next to the EVE login callback port (51791).
pub const INSTANCE_PORT: u16 = 51792;
/// Passed by the updater to the freshly installed exe.
pub const AFTER_UPDATE_ARG: &str = "--after-update";

const GREETING: &str = "tetherworks";
/// What a running copy says once the app is Artifex Horizon (1.0). Accepted too, so this build
/// and a 1.0 copy still find each other on the port.
const NEXT_GREETING: &str = "artifexhorizon";
const SHOW: &str = "show";

pub enum Claim {
    /// This is the only copy: keep the listener and pass it to [`Primary::listen`] once the window exists.
    Primary(Primary),
    /// Another copy is running and has been asked to show itself. Exit without opening a window.
    HandedOff,
    /// Couldn't tell (e.g. something else is using the port). Start normally.
    Unavailable,
}

pub struct Primary(TcpListener);

/// Works out whether this is the only running copy.
pub fn claim() -> Claim {
    // Right after an in-app update the old copy is still closing and holds the port for a
    // moment. Wait for it rather than handing off to a window that's about to disappear.
    let after_update = std::env::args().any(|a| a == AFTER_UPDATE_ARG);
    let attempts = if after_update { 40 } else { 1 }; // 40 × 250 ms = 10 s
    for i in 0..attempts {
        if let Ok(l) = TcpListener::bind(("127.0.0.1", INSTANCE_PORT)) {
            return Claim::Primary(Primary(l));
        }
        if i + 1 < attempts {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    if after_update {
        // The old copy is slow to close. Never hand off to it: that would leave the user on
        // the old version. Start anyway; this copy just won't answer later launches.
        return Claim::Unavailable;
    }
    match hand_off() {
        Ok(()) => Claim::HandedOff,
        Err(_) => Claim::Unavailable,
    }
}

/// Asks the running copy to show its window.
fn hand_off() -> std::io::Result<()> {
    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], INSTANCE_PORT).into(), timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let pid = parse_greeting(&line)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not Tetherworks on the instance port"))?;
    allow_focus(pid);
    stream.write_all(format!("{SHOW}\n").as_bytes())?;
    stream.flush()
}

fn parse_greeting(line: &str) -> Option<u32> {
    let line = line.trim();
    let rest = line.strip_prefix(GREETING).or_else(|| line.strip_prefix(NEXT_GREETING))?;
    rest.trim().parse().ok()
}

impl Primary {
    /// Starts answering later launches. Call once the window exists (from the eframe creator).
    pub fn listen(self, cc: &eframe::CreationContext<'_>) {
        let window = Window::new(cc);
        let listener = self.0;
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if answer(stream).unwrap_or(false) {
                    window.bring_to_front();
                }
            }
        });
    }
}

/// Greets a new launch and returns whether it asked us to show the window.
fn answer(mut stream: TcpStream) -> std::io::Result<bool> {
    let timeout = Duration::from_secs(2);
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(format!("{GREETING} {}\n", std::process::id()).as_bytes())?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    Ok(line.trim() == SHOW)
}

/// What the listener thread needs to raise the main window.
struct Window {
    ctx: egui::Context,
    /// The native window handle as an integer (raw handles aren't `Send`).
    #[cfg(windows)]
    hwnd: Option<isize>,
}

impl Window {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(windows)]
        let hwnd = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match cc.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => Some(h.hwnd.get()),
                _ => None,
            }
        };
        Self {
            ctx: cc.egui_ctx.clone(),
            #[cfg(windows)]
            hwnd,
        }
    }

    fn bring_to_front(&self) {
        // On Windows go straight to the OS: it works even while the window is minimised and
        // egui isn't running frames.
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd {
            use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow};
            let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
            // SAFETY: a window handle owned by this process; these calls only post messages to it.
            unsafe {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
            }
            return;
        }
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.ctx.request_repaint();
    }
}

/// Lets the running copy take focus, using the permission this new launch has.
#[cfg(windows)]
fn allow_focus(pid: u32) {
    // SAFETY: plain Win32 call with no pointers.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
    }
}

#[cfg(not(windows))]
fn allow_focus(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_parses() {
        assert_eq!(parse_greeting("tetherworks 1234\n"), Some(1234));
        assert_eq!(parse_greeting("tetherworks 1234"), Some(1234));
        assert_eq!(parse_greeting("HTTP/1.1 400 Bad Request\r\n"), None);
        assert_eq!(parse_greeting("tetherworks\n"), None);
        assert_eq!(parse_greeting("artifexhorizon 1234\n"), Some(1234), "a 1.0 copy");
        assert_eq!(parse_greeting("artifexhorizon\n"), None);
        assert_eq!(parse_greeting(""), None);
    }

    #[test]
    fn handshake_round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || answer(listener.accept().unwrap().0).unwrap());

        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        assert_eq!(parse_greeting(&line), Some(std::process::id()));
        stream.write_all(b"show\n").unwrap();

        assert!(server.join().unwrap());
    }

    #[test]
    fn other_requests_dont_show() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || answer(listener.accept().unwrap().0).unwrap());

        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();

        assert!(!server.join().unwrap());
    }
}
