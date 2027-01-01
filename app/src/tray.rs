//! The icon near the Windows clock, which keeps the app within reach while its window is
//! closed. Runs on its own thread, because Windows reports clicks to the thread that made
//! the icon.

use std::{
    cell::RefCell,
    mem, ptr,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    w,
};

const CLASS: windows_sys::core::PCWSTR = w!("AULA F75 HE tray");

/// Something happened to the icon. Windows says what in the last argument.
const ICON: u32 = WM_APP + 1;
/// Another copy of the app was started, so this one comes forward.
const SHOW: u32 = WM_APP + 2;
const TELL_HIDDEN: u32 = WM_APP + 3;
const REMOVE: u32 = WM_APP + 4;

const OPEN_ITEM: usize = 1;
const EXIT_ITEM: usize = 2;

const SIZE: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayEvent {
    Open,
    Exit,
}

/// The icon goes away when this is dropped.
pub struct Tray {
    events: Receiver<TrayEvent>,
    /// Handle of the window that owns the icon. `None` without an icon.
    window: Option<isize>,
    told: bool,
}

struct Owner {
    events: Sender<TrayEvent>,
    wake: Box<dyn Fn()>,
    icon: HICON,
    /// Windows sends this after the taskbar was restarted and lost its icons.
    taskbar_created: u32,
}

thread_local! {
    static OWNER: RefCell<Option<Owner>> = const { RefCell::new(None) };
}

impl Tray {
    /// Shows the icon. `wake` is called after each event.
    pub fn start(wake: impl Fn() + Send + 'static) -> Self {
        let (event_tx, events) = mpsc::channel();
        let (window_tx, window_rx) = mpsc::channel();
        thread::spawn(move || run(event_tx, Box::new(wake), &window_tx));
        Self {
            events,
            window: window_rx.recv().ok(),
            told: false,
        }
    }

    #[cfg(test)]
    pub fn for_test(shown: bool) -> (Self, Sender<TrayEvent>) {
        let (sender, events) = mpsc::channel();
        let window = shown.then_some(0);
        let told = false;
        let tray = Self {
            events,
            window,
            told,
        };
        (tray, sender)
    }

    pub fn event(&self) -> Option<TrayEvent> {
        self.events.try_recv().ok()
    }

    /// Without an icon the user could not get a hidden window back.
    pub fn shown(&self) -> bool {
        self.window.is_some()
    }

    /// Says once where the app went.
    pub fn window_hidden(&mut self) {
        if !mem::replace(&mut self.told, true) {
            self.post(TELL_HIDDEN);
        }
    }

    #[allow(unsafe_code)]
    fn post(&self, message: u32) {
        if let Some(window) = self.window.filter(|window| *window != 0) {
            // SAFETY: passes plain numbers. Windows refuses a handle that is gone.
            unsafe { PostMessageW(window as HWND, message, 0, 0) };
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.post(REMOVE);
    }
}

/// Brings the copy of the app that is already running to the front. Returns whether there
/// is one that can be reached.
#[allow(unsafe_code)]
pub fn show_running() -> bool {
    // SAFETY: the class name is a constant that ends in zero, and the rest are numbers.
    unsafe {
        let window = FindWindowW(CLASS, ptr::null());
        if window.is_null() {
            return false;
        }
        // Only the program the user just started may hand over the front.
        AllowSetForegroundWindow(ASFW_ANY);
        PostMessageW(window, SHOW, 0, 0) != 0
    }
}

/// A light keycap with a darker front edge, as blue, green, red and opacity.
fn pixels() -> Vec<u8> {
    let inside = |x: usize, y: usize, left: f32, top: f32, right: f32, bottom: f32| {
        let (x, y, radius) = (x as f32 + 0.5, y as f32 + 0.5, 4.0);
        let dx = x - x.clamp(left + radius, right - radius);
        let dy = y - y.clamp(top + radius, bottom - radius);
        (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0)
    };
    let mut pixels = Vec::with_capacity(SIZE * SIZE * 4);
    for (y, x) in (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (y, x))) {
        let cap = inside(x, y, 2.0, 2.0, 30.0, 30.0);
        let face = inside(x, y, 6.0, 4.0, 26.0, 21.0);
        let mix = |edge: f32, top: f32| (edge + (top - edge) * face) as u8;
        pixels.extend([
            mix(110.0, 247.0),
            mix(95.0, 244.0),
            mix(86.0, 242.0),
            (cap * 255.0) as u8,
        ]);
    }
    pixels
}

fn copy_text(text: &str, to: &mut [u16]) {
    let end = to.len() - 1;
    for (to, unit) in to[..end].iter_mut().zip(text.encode_utf16()) {
        *to = unit;
    }
}

/// What every call about the icon needs.
fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

#[allow(unsafe_code)]
fn add_icon(window: HWND, icon: HICON) -> bool {
    let mut data = data(window);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = ICON;
    data.hIcon = icon;
    copy_text("AULA F75 HE", &mut data.szTip);
    // SAFETY: `data` is complete and outlives the call.
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 }
}

/// Makes the icon, sends its window to `ready` and serves it until [`REMOVE`]. Drops
/// `ready` unsent if Windows refuses.
#[allow(unsafe_code)]
fn run(events: Sender<TrayEvent>, wake: Box<dyn Fn()>, ready: &Sender<isize>) {
    // SAFETY: names are constants that end in zero. `pixels` holds 32 x 32 pixels of 32
    // bits and the mask one bit for each. `handle` is called on this thread only.
    unsafe {
        let module = GetModuleHandleW(ptr::null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(handle),
            hInstance: module,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        // Never visible. A message-only window would miss the news of a new taskbar.
        let (size, parent, menu) = (0, ptr::null_mut(), ptr::null_mut());
        let window = CreateWindowExW(
            0,
            CLASS,
            CLASS,
            WS_OVERLAPPED,
            size,
            size,
            size,
            size,
            parent,
            menu,
            module,
            ptr::null(),
        );
        if window.is_null() {
            return;
        }
        let mask = [0u8; SIZE * SIZE / 8];
        let side = SIZE as i32;
        let colors = pixels();
        let icon = CreateIcon(module, side, side, 1, 32, mask.as_ptr(), colors.as_ptr());
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let owner = Owner {
            events,
            wake,
            icon,
            taskbar_created,
        };
        OWNER.set(Some(owner));
        if !add_icon(window, icon) || ready.send(window as isize).is_err() {
            Shell_NotifyIconW(NIM_DELETE, &data(window));
            DestroyWindow(window);
            return;
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
        DestroyIcon(icon);
    }
}

fn send(event: TrayEvent) {
    OWNER.with_borrow(|owner| {
        if let Some(owner) = owner
            && owner.events.send(event).is_ok()
        {
            (owner.wake)();
        }
    });
}

#[allow(unsafe_code)]
fn open_menu(window: HWND) {
    let mut at = POINT::default();
    // SAFETY: `at` outlives the calls, the texts are constants that end in zero, and the
    // menu is destroyed once, after its only use.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        AppendMenuW(menu, MF_STRING, OPEN_ITEM, w!("Open AULA F75 HE"));
        AppendMenuW(menu, MF_STRING, EXIT_ITEM, w!("Exit"));
        GetCursorPos(&mut at);
        // Without this, the menu would stay open after a click somewhere else.
        SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, 0, window, ptr::null());
        DestroyMenu(menu);
        chosen
    };
    match chosen as usize {
        OPEN_ITEM => send(TrayEvent::Open),
        EXIT_ITEM => send(TrayEvent::Exit),
        _ => {}
    }
}

#[allow(unsafe_code)]
fn tell_hidden(window: HWND) {
    let mut data = data(window);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_NONE | NIIF_NOSOUND;
    copy_text("Still running", &mut data.szInfoTitle);
    let text = "Live lighting and auto profiles keep working. Right-click this icon to exit.";
    copy_text(text, &mut data.szInfo);
    // SAFETY: `data` is complete and outlives the call.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// Windows calls this for every message to the window of the icon.
#[allow(unsafe_code)]
unsafe extern "system" fn handle(
    window: HWND,
    message: u32,
    first: WPARAM,
    second: LPARAM,
) -> LRESULT {
    match message {
        ICON => match second as u32 {
            WM_LBUTTONUP | NIN_BALLOONUSERCLICK => send(TrayEvent::Open),
            WM_RBUTTONUP => open_menu(window),
            _ => {}
        },
        SHOW => send(TrayEvent::Open),
        TELL_HIDDEN => tell_hidden(window),
        // SAFETY: both calls are about our own window, on the thread that made it.
        REMOVE => unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data(window));
            DestroyWindow(window);
        },
        // SAFETY: only ends the message loop of this thread.
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => {
            let lost = OWNER.with_borrow(|owner| {
                let owner = owner.as_ref()?;
                (owner.taskbar_created == message).then_some(owner.icon)
            });
            if let Some(icon) = lost {
                add_icon(window, icon);
            }
            // SAFETY: passes on exactly what Windows sent.
            return unsafe { DefWindowProcW(window, message, first, second) };
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_is_a_solid_cap_with_clear_corners() {
        let pixels = pixels();
        assert_eq!(pixels.len(), SIZE * SIZE * 4);
        let at = |x: usize, y: usize| &pixels[(y * SIZE + x) * 4..][..4];
        assert_eq!(at(0, 0)[3], 0);
        assert_eq!(at(16, 12), [247, 244, 242, 255]);
        assert_eq!(at(16, 27), [110, 95, 86, 255]);
    }

    #[test]
    fn long_text_is_cut_and_still_ends_in_zero() {
        let mut to = [0; 4];
        copy_text("abcdef", &mut to);
        assert_eq!(to, [97, 98, 99, 0]);
    }
}
