use crate::Transport;
use hidapi::{DeviceInfo, HidApi, HidDevice, HidError};
use protocol::{Link, Request};
use std::{io, thread, time::Duration};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

const USAGE: u16 = 0x61;
const DONGLE_PRODUCT: &str = "AULA F75 HE Dongle";

/// The real keyboard, over USB-C or its 2.4 GHz dongle.
pub struct HidKeyboard {
    device: HidDevice,
    link: Link,
}

fn link_of(vid: u16, pid: u16, usage_page: u16, usage: u16, product: Option<&str>) -> Option<Link> {
    match (vid, pid, usage_page, usage) {
        (0x38A6, 0x2729, 0xFF68, USAGE) => Some(Link::Usb),
        // Other products share the dongle's USB IDs, so its name must match too.
        (0x0C45, 0xFEFE, 0xFF60, USAGE) if product == Some(DONGLE_PRODUCT) => Some(Link::Dongle),
        _ => None,
    }
}

fn io_error(error: HidError) -> io::Error {
    io::Error::other(error)
}

impl HidKeyboard {
    /// Opens the keyboard, preferring USB-C. Returns `None` if it is not plugged in.
    pub fn open() -> io::Result<Option<Self>> {
        let api = HidApi::new().map_err(io_error)?;
        let Some((link, info)) = find(&api) else {
            return Ok(None);
        };
        let device = info.open_device(&api).map_err(io_error)?;
        Ok(Some(Self { device, link }))
    }

    /// The connection [`HidKeyboard::open`] would use now. Asks Windows only and sends
    /// nothing to the keyboard.
    pub fn available() -> io::Result<Option<Link>> {
        let api = HidApi::new().map_err(io_error)?;
        Ok(find(&api).map(|(link, _)| link))
    }
}

fn find(api: &HidApi) -> Option<(Link, &DeviceInfo)> {
    api.device_list()
        .filter_map(|d| {
            let product = d.product_string();
            link_of(
                d.vendor_id(),
                d.product_id(),
                d.usage_page(),
                d.usage(),
                product,
            )
            .map(|link| (link, d))
        })
        .min_by_key(|(link, _)| *link != Link::Usb)
}

impl Transport for HidKeyboard {
    fn link(&self) -> Link {
        self.link
    }

    fn send(&mut self, request: &Request) -> io::Result<()> {
        let report = [&[0], request.bytes()].concat();
        self.device.write(&report).map(drop).map_err(io_error)
    }

    fn receive(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let mut frame = vec![0; self.link.frame_len()];
        // Round up so a wait under 1 ms does not turn into a poll.
        let ms = timeout.as_micros().div_ceil(1000) as i32;
        let length = self.device.read_timeout(&mut frame, ms).map_err(io_error)?;
        frame.truncate(length);
        Ok((length > 0).then_some(frame))
    }

    fn pause(&mut self, duration: Duration) {
        thread::sleep(duration);
    }
}

fn is_aula_hub(process: &str) -> bool {
    process.to_lowercase().starts_with("aula hub")
}

/// True while the Aula Hub desktop app is running, and also when the process list
/// cannot be read, so that writes stay blocked. It cannot see a browser version.
pub fn aula_hub_running() -> bool {
    let Ok(mut system) = System::new() else {
        return true;
    };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let processes = system.processes();
    processes.is_empty()
        || processes
            .values()
            .any(|process| is_aula_hub(&process.name().to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_vendor_interface_of_this_keyboard_matches() {
        let dongle = Some(DONGLE_PRODUCT);
        assert_eq!(link_of(0x38A6, 0x2729, 0xFF68, 0x61, None), Some(Link::Usb));
        assert_eq!(
            link_of(0x0C45, 0xFEFE, 0xFF60, 0x61, dongle),
            Some(Link::Dongle)
        );
        for (vid, pid, page, usage, product) in [
            (0x0C45, 0xFEFE, 0xFF60, 0x61, Some("Other Dongle")),
            (0x0C45, 0xFEFE, 0xFF60, 0x61, None),
            (0x0C45, 0xFEFE, 0xFF68, 0x61, dongle),
            (0x0C45, 0xFEFE, 0x0001, 0x06, dongle),
            (0x38A6, 0x2728, 0xFF68, 0x61, None),
        ] {
            assert_eq!(link_of(vid, pid, page, usage, product), None);
        }
    }

    #[test]
    fn aula_hub_is_recognised_by_process_name() {
        assert!(is_aula_hub("Aula Hub.exe"));
        assert!(!is_aula_hub("Claude.exe"));
        assert!(!is_aula_hub("app.exe"));
    }
}
