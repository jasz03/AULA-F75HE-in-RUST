//! Notices which app the user works in. Only the file name of its program is read.

use std::{
    path::Path,
    sync::mpsc::Sender,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::CloseHandle,
        System::Threading::*,
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    },
    core::PWSTR,
};

const CHECK: Duration = Duration::from_secs(1);
/// An app counts only after this long in front, so that passing through a window while
/// switching does nothing.
pub const SETTLE: Duration = Duration::from_secs(3);

/// Program name of the window in front, such as `game.exe`. `None` if it is our own or
/// Windows does not say.
#[allow(unsafe_code)]
fn front() -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: `path` and `length` outlive the calls, `length` is the size of `path`, and
    // the process handle is closed once, after its only use.
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut id));
        if id == 0 || id == GetCurrentProcessId() {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let text = PWSTR(path.as_mut_ptr());
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, text, &mut length);
        let _ = CloseHandle(process);
        named.ok()?;
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    let name = Path::new(&path).file_name()?;
    Some(name.to_string_lossy().into_owned())
}

/// Reports an app once it has stayed in front for [`SETTLE`].
#[derive(Default)]
struct Settle {
    seen: Option<(String, Instant)>,
    told: Option<String>,
}

impl Settle {
    fn look(&mut self, front: Option<String>, now: Instant) -> Option<String> {
        let Some(front) = front else {
            // After a visit to our own window, every app is news again.
            *self = Self::default();
            return None;
        };
        match &self.seen {
            Some((name, since)) if *name == front => {
                let news = self.told.as_ref() != Some(&front);
                if news && now.duration_since(*since) >= SETTLE {
                    self.told = Some(front.clone());
                    return Some(front);
                }
            }
            _ => self.seen = Some((front, now)),
        }
        None
    }
}

/// Sends the name of each app that the user settles in, until the receiver is gone.
pub fn watch(apps: Sender<String>, wake: impl Fn() + Send + 'static) {
    thread::spawn(move || {
        let mut settle = Settle::default();
        loop {
            if let Some(app) = settle.look(front(), Instant::now()) {
                if apps.send(app).is_err() {
                    return;
                }
                wake();
            }
            thread::sleep(CHECK);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_app_that_stays_in_front_is_reported_and_only_once() {
        let start = Instant::now();
        let mut settle = Settle::default();
        let mut look = |front: &str, second: u64| {
            let front = (front != "own").then(|| front.to_owned());
            settle.look(front, start + Duration::from_secs(second))
        };
        assert_eq!(look("game.exe", 0), None);
        assert_eq!(look("game.exe", 2), None);
        assert_eq!(look("game.exe", 3).as_deref(), Some("game.exe"));
        assert_eq!(look("game.exe", 9), None, "only once");
        assert_eq!(look("chat.exe", 10), None);
        assert_eq!(look("game.exe", 12), None);
        assert_eq!(look("game.exe", 15), None, "a quick look at another app");
        assert_eq!(look("own", 16), None);
        assert_eq!(look("game.exe", 17), None);
        assert_eq!(look("game.exe", 20).as_deref(), Some("game.exe"));
    }

    #[test]
    #[ignore = "looks at the real desktop"]
    fn names_the_real_app_in_front() {
        println!("in front: {:?}", front());
    }
}
