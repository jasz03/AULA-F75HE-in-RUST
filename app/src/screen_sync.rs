//! Reads the colors of the main screen. Only a tiny copy is made, in memory, and it is
//! dropped as soon as the key colors are known.

use crate::gif_import::{KeyColors, key_colors};
use image::RgbaImage;
use protocol::Rgb;
use std::io;
use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN},
};

/// Size of the copy. About 20 by 20 pixels for each key.
const WIDTH: u16 = 320;
const HEIGHT: u16 = 120;

/// Colors of the keys, with the screen stretched over the whole keyboard.
pub fn colors() -> io::Result<KeyColors> {
    let pixels =
        copy_screen().ok_or_else(|| io::Error::other("Windows did not show the screen"))?;
    let image = RgbaImage::from_raw(WIDTH.into(), HEIGHT.into(), pixels);
    Ok(key_colors(&image.expect("the buffer fits the size")))
}

/// Color of the screen under the mouse, on any monitor.
#[allow(unsafe_code)]
pub fn color_at_mouse() -> Option<Rgb> {
    let mut at = POINT::default();
    // SAFETY: `at` outlives the call, and the screen handle is released after its only use.
    let color = unsafe {
        GetCursorPos(&mut at).ok()?;
        let screen = GetDC(None);
        let color = GetPixel(screen, at.x, at.y);
        ReleaseDC(None, screen);
        color
    };
    let [red, green, blue, _] = color.0.to_le_bytes();
    (color.0 != CLR_INVALID).then_some([red, green, blue])
}

#[allow(unsafe_code)]
fn copy_screen() -> Option<Vec<u8>> {
    let (width, height) = (i32::from(WIDTH), i32::from(HEIGHT));
    let mut pixels = vec![0u8; usize::from(WIDTH) * usize::from(HEIGHT) * 4];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative means that the top row comes first.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: every handle is used only between its creation and its release below, and
    // `pixels` has room for all rows at 4 bytes per pixel, as `info` describes.
    let copied = unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let before = SelectObject(memory, bitmap.into());
        let (from_width, from_height) =
            (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let drawn = StretchBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(screen),
            0,
            0,
            from_width,
            from_height,
            SRCCOPY,
        );
        SelectObject(memory, before);
        let rows = GetDIBits(
            memory,
            bitmap,
            0,
            HEIGHT.into(),
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        drawn.as_bool() && rows == height
    };
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let [blue, green, red, _] = *pixel;
        *pixel = [red, green, blue, 255];
    }
    copied.then_some(pixels)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "reads the real screen"]
    fn reads_the_real_color_under_the_mouse() {
        let color = super::color_at_mouse();
        println!("under the mouse: {color:?}");
        assert!(color.is_some());
    }

    #[test]
    #[ignore = "reads the real screen"]
    fn reads_the_real_screen() {
        let start = std::time::Instant::now();
        for _ in 0..10 {
            super::colors().unwrap();
        }
        let colors = super::colors().unwrap();
        println!("{:?} each, {colors:?}", start.elapsed() / 11);
        assert!(colors.iter().any(|color| *color != [0, 0, 0]));
    }
}
