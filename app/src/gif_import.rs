//! Turns an animated GIF into per-key colors.

use image::{
    AnimationDecoder, Delay, Frame, ImageDecoder, Limits, RgbaImage,
    codecs::gif::{GifDecoder, GifEncoder, Repeat},
};
use protocol::{Key, LAYOUT_SIZE, Rgb, keys};
use std::{fs::File, io::BufReader, ops::Range, path::Path, time::Duration};

const MAX_SIDE: u32 = 4096;
pub const MAX_FRAMES: usize = 1000;
/// Size of the GIFs that the app writes, about 20 pixels for each key width.
const PICTURE: (u32, u32) = (320, 123);
/// Shortest time on show. Keeps the live frame rate well under what others report as safe.
pub const MIN_DELAY: Duration = Duration::from_millis(70);

/// Colors of the 80 keys, in the order of [`keys`].
pub type KeyColors = Vec<Rgb>;

#[derive(Clone, Debug)]
pub struct Gif {
    pub name: String,
    pub frames: Vec<KeyColors>,
    /// How long each frame stays on show.
    pub delays: Vec<Duration>,
}

/// Loads every frame, stretched over the whole keyboard.
pub fn load(path: &Path) -> Result<Gif, String> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (frames, delays): (Vec<_>, Vec<_>) = decode(path)
        .map_err(|error| format!("Cannot open {name}: {error}"))?
        .into_iter()
        .unzip();
    if frames.is_empty() {
        return Err(format!("{name} has no frames"));
    }
    Ok(Gif {
        name,
        frames,
        delays,
    })
}

fn decode(path: &Path) -> image::ImageResult<Vec<(KeyColors, Duration)>> {
    let mut decoder = GifDecoder::new(BufReader::new(File::open(path)?))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    decoder.set_limits(limits)?;
    decoder
        .into_frames()
        .take(MAX_FRAMES)
        .map(|frame| frame.map(|frame| (key_colors(frame.buffer()), delay(&frame))))
        .collect()
}

/// Like web browsers, treats a missing delay as 100 ms.
fn delay(frame: &image::Frame) -> Duration {
    let delay = Duration::from(frame.delay());
    if delay < Duration::from_millis(20) {
        Duration::from_millis(100)
    } else {
        delay.max(MIN_DELAY)
    }
}

pub fn key_colors(image: &RgbaImage) -> KeyColors {
    keys().map(|key| average_under(image, &key)).collect()
}

/// Columns and rows of the pixels under a key in a picture of this size.
fn pixels_under(key: &Key, (width, height): (u32, u32)) -> (Range<u32>, Range<u32>) {
    let span = |from: f32, to: f32, whole: f32, size: u32| {
        let start = ((from / whole * size as f32) as u32).min(size - 1);
        let end = ((to / whole * size as f32) as u32).clamp(start + 1, size);
        start..end
    };
    let columns = span(key.x, key.x + key.width, LAYOUT_SIZE.0, width);
    let rows = span(key.y, key.y + 1.0, LAYOUT_SIZE.1, height);
    (columns, rows)
}

/// Draws `gif` as a file that [`load`] reads back with exactly the same colors.
pub fn encode(gif: &Gif) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    let mut encoder = GifEncoder::new(&mut data);
    let frames = gif.frames.iter().zip(&gif.delays).map(|(colors, delay)| {
        let (width, height) = PICTURE;
        let mut image = RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 255]));
        for (key, [red, green, blue]) in keys().zip(colors) {
            let (columns, rows) = pixels_under(&key, PICTURE);
            for (x, y) in rows.flat_map(|y| columns.clone().map(move |x| (x, y))) {
                image.put_pixel(x, y, image::Rgba([*red, *green, *blue, 255]));
            }
        }
        Frame::from_parts(image, 0, 0, Delay::from_saturating_duration(*delay))
    });
    encoder
        .set_repeat(Repeat::Infinite)
        .and_then(|()| encoder.encode_frames(frames))
        .map_err(|error| format!("Cannot write the GIF: {error}"))?;
    drop(encoder);
    Ok(data)
}

/// Mean color of the pixels under a key. Transparent pixels count as unlit.
fn average_under(image: &RgbaImage, key: &Key) -> Rgb {
    let (columns, rows) = pixels_under(key, image.dimensions());
    let (mut sum, mut count) = ([0u64; 3], 0u64);
    for y in rows {
        for x in columns.clone() {
            let [r, g, b, a] = image.get_pixel(x, y).0;
            for (total, value) in sum.iter_mut().zip([r, g, b]) {
                *total += value as u64 * a as u64;
            }
            count += 255;
        }
    }
    sum.map(|total| (total / count) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn write_gif(path: &Path, frames: Vec<RgbaImage>) {
        let mut encoder = GifEncoder::new(File::create(path).unwrap());
        encoder
            .encode_frames(frames.into_iter().map(Frame::new))
            .unwrap();
    }

    #[test]
    fn frames_map_left_to_right_onto_the_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("halves.gif");
        let solid = RgbaImage::from_pixel(160, 60, Rgba([0, 255, 0, 255]));
        let halves = RgbaImage::from_fn(160, 60, |x, _| {
            if x < 80 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 255, 255])
            }
        });
        write_gif(&path, vec![solid, halves]);

        let gif = load(&path).unwrap();
        assert_eq!((gif.name.as_str(), gif.frames.len()), ("halves.gif", 2));
        assert_eq!(
            gif.delays,
            [Duration::from_millis(100); 2],
            "no delay given"
        );
        assert!(gif.frames[0].iter().all(|color| *color == [0, 255, 0]));
        let color_of = |label: &str| {
            let at = keys().position(|key| key.label == label).unwrap();
            gif.frames[1][at]
        };
        assert_eq!(color_of("Esc"), [255, 0, 0]);
        assert_eq!(color_of("A"), [255, 0, 0]);
        assert_eq!(color_of("Enter"), [0, 0, 255]);
        assert_eq!(color_of("Right"), [0, 0, 255]);
    }

    #[test]
    fn a_written_gif_reads_back_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("own.gif");
        // 80 different colors in each frame, with dark keys among them.
        let frame = |seed: usize| {
            let color = |place: usize| match place % 9 {
                0 => [0; 3],
                _ => [37, 91, 151].map(|step| ((place + seed) * step % 256) as u8),
            };
            (0..keys().count()).map(color).collect()
        };
        let gif = Gif {
            name: "own.gif".into(),
            frames: (0..12).map(frame).collect(),
            delays: (0..12)
                .map(|n| Duration::from_millis(70 + 130 * n))
                .collect(),
        };
        std::fs::write(&path, encode(&gif).unwrap()).unwrap();
        let read = load(&path).unwrap();
        assert_eq!(read.frames, gif.frames);
        assert_eq!(read.delays, gif.delays);
    }

    #[test]
    fn frame_delays_are_kept_but_never_too_short() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timed.gif");
        let mut encoder = GifEncoder::new(File::create(&path).unwrap());
        for ms in [500, 30] {
            let image = RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]));
            let delay = Delay::from_saturating_duration(Duration::from_millis(ms));
            encoder
                .encode_frame(Frame::from_parts(image, 0, 0, delay))
                .unwrap();
        }
        drop(encoder);
        let delays = load(&path).unwrap().delays;
        assert_eq!(delays, [500, 70].map(Duration::from_millis));
    }

    #[test]
    fn tiny_and_transparent_images_work() {
        let pixel = RgbaImage::from_pixel(1, 1, Rgba([10, 20, 30, 255]));
        assert!(
            key_colors(&pixel)
                .iter()
                .all(|color| *color == [10, 20, 30])
        );
        let clear = RgbaImage::from_pixel(32, 12, Rgba([255, 255, 255, 0]));
        assert!(key_colors(&clear).iter().all(|color| *color == [0, 0, 0]));
    }

    #[test]
    fn a_file_that_is_not_a_gif_gives_a_named_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.gif");
        std::fs::write(&path, "hello").unwrap();
        assert!(
            load(&path)
                .unwrap_err()
                .starts_with("Cannot open notes.gif: ")
        );
    }
}
