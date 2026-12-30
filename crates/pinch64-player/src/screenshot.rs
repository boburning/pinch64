// SPDX-License-Identifier: GPL-3.0-or-later

//! Screenshots of the game picture, saved as PNG files in the profile's
//! `screenshots` folder. A screenshot never replaces an existing file.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use image::RgbImage;
use image::imageops::{self, FilterType};
use pinch64_host::cartridge_clock::WallClock;

/// The profile folder that holds screenshots.
pub const FOLDER: &str = "screenshots";
/// Bytes kept from a game name, well under the common 255-byte file name
/// limit with the date and number added.
const NAME_BYTES: usize = 150;
/// Numbered names tried after a name that is already taken.
const ATTEMPTS: u32 = 100;

/// Save an opaque RGBA picture as `<game> <local date and time>.png` and
/// return its path. Lines or columns are repeated to the shown 4:3 shape. A
/// `wider` picture is then stretched to the 16:9 it is shown in.
pub fn save(
    profile: &Path,
    game: &str,
    size: (u32, u32),
    wider: bool,
    rgba: &[u8],
) -> io::Result<PathBuf> {
    let png = encode(size, wider, rgba)?;
    let folder = profile.join(FOLDER);
    fs::create_dir_all(&folder)?;
    let (date, [hour, minute, second]) = local_time(WallClock::now());
    let stem = format!("{} {date} {hour}-{minute}-{second}", file_name(game));
    for attempt in 1..=ATTEMPTS {
        let name = match attempt {
            1 => format!("{stem}.png"),
            n => format!("{stem} ({n}).png"),
        };
        let path = folder.join(name);
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            opened => opened?,
        };
        if let Err(error) = file.write_all(&png).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "every screenshot name for this second is taken",
    ))
}

/// Whole-number repeats of columns and rows that bring a picture closest to
/// the 4:3 shape the player shows, such as doubled lines for 640x240.
fn repeats(width: u32, height: u32) -> (u32, u32) {
    let (w, h) = (f64::from(width), f64::from(height));
    let rows = (w * 3.0 / (h * 4.0)).round().max(1.0) as u32;
    let columns = (h * 4.0 / (w * 3.0)).round().max(1.0) as u32;
    (columns, rows)
}

/// PNG bytes of an RGBA picture in its shown shape, without alpha.
fn encode((width, height): (u32, u32), wider: bool, rgba: &[u8]) -> io::Result<Vec<u8>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "picture size mismatch");
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .filter(|&pixels| pixels != 0 && pixels.checked_mul(4) == Some(rgba.len()))
        .ok_or_else(invalid)?;
    let (columns, rows) = repeats(width, height);
    let (out_width, out_height) = (
        width.checked_mul(columns).ok_or_else(invalid)?,
        height.checked_mul(rows).ok_or_else(invalid)?,
    );
    let mut rgb = Vec::with_capacity(pixels * 3 * (columns * rows) as usize);
    for line in rgba.chunks_exact(width as usize * 4) {
        let start = rgb.len();
        for [r, g, b, _] in line.as_chunks::<4>().0 {
            for _ in 0..columns {
                rgb.extend_from_slice(&[*r, *g, *b]);
            }
        }
        let end = rgb.len();
        for _ in 1..rows {
            rgb.extend_from_within(start..end);
        }
    }
    let (rgb, out_width) = if wider {
        let wide = out_width.checked_mul(4).ok_or_else(invalid)?.div_ceil(3);
        let picture = RgbImage::from_raw(out_width, out_height, rgb).ok_or_else(invalid)?;
        let stretched = imageops::resize(&picture, wide, out_height, FilterType::Triangle);
        (stretched.into_raw(), wide)
    } else {
        (rgb, out_width)
    };
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, out_width, out_height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&rgb))
        .map_err(io::Error::other)?;
    Ok(bytes)
}

/// A game name that is a valid file name on Windows, macOS and Linux.
fn file_name(game: &str) -> String {
    let mut name = String::new();
    for c in game.chars().filter(|c| !c.is_control()) {
        if name.len() + c.len_utf8() > NAME_BYTES {
            break;
        }
        name.push(match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c => c,
        });
    }
    // Windows drops trailing dots and spaces, and a leading dot hides a
    // file on Unix.
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if name.is_empty() {
        return "Pinch64".to_owned();
    }
    // Windows opens a device for CON, NUL, COM1 and the like before the
    // first dot, whatever follows.
    let device = name.split('.').next().unwrap_or_default().trim_end();
    let reserved = matches!(
        device.to_ascii_uppercase().as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
    ) || device
        .get(..3)
        .zip(device.get(3..))
        .is_some_and(|(stem, port)| {
            matches!(stem.to_ascii_uppercase().as_str(), "COM" | "LPT")
                && port.chars().count() == 1
                && port
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
        });
    if reserved {
        format!("_{name}")
    } else {
        name.to_owned()
    }
}

/// The local date as `YYYY-MM-DD`, and the hour, minute and second in two
/// digits each.
pub(crate) fn local_time(clock: WallClock) -> (String, [String; 3]) {
    let local = clock
        .unix_seconds
        .saturating_add(i64::from(clock.utc_offset_seconds));
    let (days, seconds) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    // Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
    // civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (
        format!("{year:04}-{month:02}-{day:02}"),
        [seconds / 3600, seconds / 60 % 60, seconds % 60].map(|part| format!("{part:02}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_file_names() {
        assert_eq!(
            file_name("Legend of Zelda, The - Ocarina of Time (USA)"),
            "Legend of Zelda, The - Ocarina of Time (USA)"
        );
        assert_eq!(file_name("a/b\\c:d*e?f\"g<h>i|j"), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(file_name(" .hidden. "), "hidden");
        assert_eq!(file_name("..."), "Pinch64");
        assert_eq!(file_name("tab\there"), "tabhere");
        assert_eq!(file_name(&"x".repeat(200)).len(), NAME_BYTES);
        // Four-byte characters stop at a character boundary.
        assert_eq!(file_name(&"😀".repeat(64)).len(), 148);
        for device in ["CON", "nul", "aux.v2", "Com1", "LPT9.zip", "COM¹", "prn "] {
            assert_eq!(file_name(device), format!("_{}", device.trim_end()));
        }
        for ordinary in ["Console", "COM10", "Nulla", "LPT"] {
            assert_eq!(file_name(ordinary), ordinary);
        }
    }

    #[test]
    fn pictures_keep_the_shown_shape() {
        assert_eq!(repeats(320, 240), (1, 1));
        assert_eq!(repeats(640, 480), (1, 1));
        assert_eq!(repeats(640, 240), (1, 2));
        assert_eq!(repeats(320, 480), (2, 1));
        assert_eq!(repeats(1, 1), (1, 1));
        let rgba = [1, 2, 3, 255, 4, 5, 6, 255];
        let png = encode((2, 1), false, &rgba).unwrap();
        let mut reader = png::Decoder::new(io::Cursor::new(png)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        // Two columns by one line is shown as two by two.
        assert_eq!((info.width, info.height), (2, 2));
        assert_eq!(
            &pixels[..info.buffer_size()],
            [1, 2, 3, 4, 5, 6, 1, 2, 3, 4, 5, 6]
        );
        // Three repeats give three lines, not a doubling run.
        let rgba = [9, 8, 7, 255].repeat(4);
        let png = encode((4, 1), false, &rgba).unwrap();
        let mut reader = png::Decoder::new(io::Cursor::new(png)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((info.width, info.height), (4, 3));
        assert_eq!(&pixels[..info.buffer_size()], [9, 8, 7].repeat(12));
        // A wider view is saved as 16:9, with its left and right in place.
        let rgba = [[[250, 0, 0, 255]; 320], [[0, 0, 250, 255]; 320]].concat();
        let png = encode((640, 240), true, &rgba.as_flattened().repeat(240)).unwrap();
        let mut reader = png::Decoder::new(io::Cursor::new(png)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((info.width, info.height), (854, 480));
        let line = &pixels[..854 * 3];
        assert_eq!(
            (&line[..3], &line[400 * 3..][..3]),
            (&[250, 0, 0][..], &[250, 0, 0][..])
        );
        assert_eq!(
            (&line[454 * 3..][..3], &line[853 * 3..]),
            (&[0, 0, 250][..], &[0, 0, 250][..])
        );
    }

    #[test]
    fn local_time_formats_the_civil_date() {
        let at = |unix_seconds, utc_offset_seconds| {
            let (date, time) = local_time(WallClock {
                unix_seconds,
                utc_offset_seconds,
            });
            format!("{date} {}", time.join("-"))
        };
        assert_eq!(at(0, 0), "1970-01-01 00-00-00");
        // 2000-02-29T23:59:59Z, a leap day in a century leap year.
        assert_eq!(at(951_868_799, 0), "2000-02-29 23-59-59");
        // 2026-12-21T14:05:09Z in UTC-5.
        assert_eq!(at(1_797_861_909, -5 * 3600), "2026-12-21 09-05-09");
        assert_eq!(at(-1, 0), "1969-12-31 23-59-59");
    }

    #[test]
    fn saves_never_replace_files_and_decode_to_the_picture() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let profile = Scratch(
            std::env::temp_dir().join(format!("pinch64-screenshot-{}", std::process::id())),
        );
        let profile = &profile.0;
        let rgba = [255, 0, 0, 255, 0, 255, 0, 0, 0, 0, 255, 7, 1, 2, 3, 255];
        let first = save(profile, "Game", (2, 2), false, &rgba).unwrap();
        let second = save(profile, "Game", (2, 2), false, &rgba).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.parent().unwrap(), profile.join(FOLDER));
        for path in [&first, &second] {
            let decoder = png::Decoder::new(io::BufReader::new(fs::File::open(path).unwrap()));
            let mut reader = decoder.read_info().unwrap();
            let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut pixels).unwrap();
            assert_eq!((info.width, info.height), (2, 2));
            assert_eq!(info.color_type, png::ColorType::Rgb);
            assert_eq!(
                &pixels[..info.buffer_size()],
                [255, 0, 0, 0, 255, 0, 0, 0, 255, 1, 2, 3]
            );
        }
        assert!(save(profile, "Game", (3, 2), false, &rgba).is_err());
        assert!(save(profile, "Game", (0, 0), false, &[]).is_err());
    }
}
