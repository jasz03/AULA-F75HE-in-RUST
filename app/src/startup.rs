//! Opening the app when the user signs in to Windows: one entry for this user in the
//! registry, which is only touched by the checkbox in the window.

use std::{env, io, ptr};
use windows_sys::Win32::System::Registry::*;

/// The list of programs that Windows opens at sign-in.
pub const SIGN_IN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Tells the app that Windows opened it, not the user.
pub const IN_TRAY: &str = "--in-tray";
const NAME: &str = "AULA F75 HE";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// What Windows has to run to open this copy of the app.
fn command() -> io::Result<String> {
    Ok(format!("\"{}\" {IN_TRAY}", env::current_exe()?.display()))
}

/// Whether the entry in `list` opens this copy of the app. An entry for a copy in another
/// folder does not count, so that ticking the box again corrects it.
pub fn is_on(list: &str) -> bool {
    command().is_ok_and(|command| read(list).as_deref() == Some(&command))
}

pub fn set(list: &str, on: bool) -> io::Result<()> {
    if on {
        write(list, &command()?)
    } else {
        remove(list)
    }
}

#[allow(unsafe_code)]
fn read(list: &str) -> Option<String> {
    let (list, name) = (wide(list), wide(NAME));
    let mut text = [0u16; 1024];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: both names end in zero, and `bytes` is the size of `text`.
    let error = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            list.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let text = text.split(|unit| *unit == 0).next()?;
    (error == 0).then(|| String::from_utf16_lossy(text))
}

#[allow(unsafe_code)]
fn write(list: &str, command: &str) -> io::Result<()> {
    let (list, name, command) = (wide(list), wide(NAME), wide(command));
    // SAFETY: both names and the text end in zero, and the size is that of the text.
    let error = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            list.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            command.as_ptr().cast(),
            size_of_val(command.as_slice()) as u32,
        )
    };
    result(error)
}

#[allow(unsafe_code)]
fn remove(list: &str) -> io::Result<()> {
    let (list, name) = (wide(list), wide(NAME));
    // SAFETY: both names end in zero.
    result(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, list.as_ptr(), name.as_ptr()) })
}

fn result(error: u32) -> io::Result<()> {
    match error {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

/// A list of its own in the registry, which Windows does not use. Removed when dropped.
#[cfg(test)]
pub struct TestList(pub String);

#[cfg(test)]
impl TestList {
    pub fn new(test: &str) -> Self {
        let id = std::process::id();
        Self(format!(r"Software\AULA F75 HE test {id} {test}"))
    }
}

#[cfg(test)]
impl Drop for TestList {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        let list = wide(&self.0);
        // SAFETY: the name ends in zero. It is the key that only this test made.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, list.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_is_written_read_and_removed() {
        let list = TestList::new("entry");
        assert!(!is_on(&list.0));
        set(&list.0, true).unwrap();
        assert!(is_on(&list.0));
        let command = read(&list.0).unwrap();
        let exe = env::current_exe().unwrap();
        assert_eq!(command, format!("\"{}\" --in-tray", exe.display()));
        set(&list.0, false).unwrap();
        assert_eq!(read(&list.0), None);
    }

    #[test]
    fn an_entry_for_a_moved_app_counts_as_off_and_is_corrected() {
        let list = TestList::new("moved");
        write(&list.0, r#""C:\old\f75he.exe" --in-tray"#).unwrap();
        assert!(!is_on(&list.0));
        set(&list.0, true).unwrap();
        assert!(is_on(&list.0));
    }
}
