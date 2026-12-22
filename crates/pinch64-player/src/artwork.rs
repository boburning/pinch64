// SPDX-License-Identifier: GPL-3.0-or-later

//! Pictures that a person chose for their games. The profile keeps its own
//! small copy of each, by the SHA-256 of the normalized cartridge image, so
//! a picture outlives a renamed game, a new index and the loss of the file
//! it came from. That file is only read. Nothing here affects what a game
//! runs with or where it saves.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use pinch64_host::{WriteStateError, write_owned_state};

/// The profile folder that holds the copies.
pub const FOLDER: &str = "artwork";
/// The longest side of a copy, enough for the panel at twice its size.
const SIDE: u32 = 512;
/// A larger file is not a picture of a game box.
const FILE_LIMIT: u64 = 32 << 20;
const SOURCE_SIDE: u32 = 8192;
/// For decoding one picture, and nearly all that takes. It is enough for
/// 8192x8192 with 8 bits a channel, unless a JPEG is progressive.
const MEMORY: u64 = 256 << 20;

/// Opaque or not, as rows of RGBA with plain alpha.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Artwork {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub enum ArtworkError {
    /// The file can't be read, or is not a picture within the limits.
    Source,
    /// The profile refused the copy.
    Profile,
}

fn path(profile: &Path, game: &[u8; 32]) -> PathBuf {
    let mut name = String::new();
    for byte in game {
        let _ = write!(name, "{byte:02x}");
    }
    // Other kinds of picture can follow under other names.
    profile.join(FOLDER).join(name + ".cover.png")
}

/// Read a picture, keep a copy for this game in place of the last one, and
/// return the copy. The last one stays when anything fails.
pub fn add(profile: &Path, game: &[u8; 32], source: &Path) -> Result<Artwork, ArtworkError> {
    /// One large picture in memory at a time. Reading the file is not part
    /// of it, so a drive that does not answer holds up nothing else.
    static DECODING: Mutex<()> = Mutex::new(());
    let bytes = read(source)
        .map_err(|_| ArtworkError::Source)?
        .ok_or(ArtworkError::Source)?;
    let turn = DECODING.lock().unwrap_or_else(PoisonError::into_inner);
    let (picture, orientation) =
        decode(&bytes, SOURCE_SIDE, MEMORY).map_err(|_| ArtworkError::Source)?;
    let mut picture = if picture.width().max(picture.height()) > SIDE {
        picture.thumbnail(SIDE, SIDE)
    } else {
        picture
    };
    drop(turn);
    // Turning makes a second picture, so only the small one is turned.
    picture.apply_orientation(orientation);
    let picture = DynamicImage::from(picture.into_rgba8());
    let mut bytes = Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|_| ArtworkError::Source)?;
    let path = path(profile, game);
    fs::create_dir_all(profile.join(FOLDER)).map_err(|_| ArtworkError::Profile)?;
    match write_owned_state(&path, bytes.get_ref()) {
        // Replaced, though storage did not confirm it.
        Ok(()) | Err(WriteStateError::DirectorySync(_)) => Ok(artwork(picture)),
        Err(_) => Err(ArtworkError::Profile),
    }
}

/// The copy kept for this game. A damaged one is an error.
pub fn load(profile: &Path, game: &[u8; 32]) -> io::Result<Option<Artwork>> {
    let Some(bytes) = read(&path(profile, game))? else {
        return Ok(None);
    };
    let (picture, _) = decode(&bytes, SIDE, MEMORY)?;
    Ok(Some(artwork(picture)))
}

/// Delete the copy kept for this game, damaged or not.
pub fn remove(profile: &Path, game: &[u8; 32]) -> io::Result<()> {
    match fs::remove_file(path(profile, game)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn artwork(picture: DynamicImage) -> Artwork {
    let picture = picture.into_rgba8();
    Artwork {
        width: picture.width(),
        height: picture.height(),
        rgba: picture.into_raw(),
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not a usable picture")
}

/// None when there is no such file.
fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    // Opening a pipe or a device could wait forever.
    match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(found) if !found.is_file() => return Err(invalid()),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(invalid());
    }
    Ok(Some(bytes))
}

/// What the decoder needs for a JPEG besides the picture. None when the file
/// ends before the picture does, which would decode to gray. Anything after
/// the picture, such as the video of a motion photo, does not count.
fn jpeg_memory(bytes: &[u8]) -> Option<u64> {
    let (mut at, mut samples, mut channels, mut whole) = (0, 0, 0, true);
    loop {
        // Within a scan, ff is followed by 0 or by a restart marker.
        let marker = *bytes.get(at + 1)?;
        if bytes[at] != 0xff || matches!(marker, 0 | 1 | 0xd0..=0xd8 | 0xff) {
            at += 1;
            continue;
        }
        if marker == 0xd9 {
            // Two bytes for each value of a picture that comes in parts.
            return Some(if whole { 0 } else { samples * 2 });
        }
        let length = usize::from(u16::from_be_bytes([
            *bytes.get(at + 2)?,
            *bytes.get(at + 3)?,
        ]));
        let segment = bytes.get(at + 4..)?;
        match marker {
            // A frame. The three left out are tables and a reserved one.
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                let side = |at: usize| {
                    let two = segment.get(at..at + 2)?;
                    // Whole blocks of up to 32 pixels.
                    Some(u64::from(u16::from_be_bytes([two[0], two[1]])).next_multiple_of(32))
                };
                channels = *segment.get(5)?;
                samples = side(1)? * side(3)? * u64::from(channels);
                whole = !matches!(marker, 0xc2 | 0xc6 | 0xca | 0xce);
            }
            0xda => whole &= *segment.first()? == channels,
            _ => {}
        }
        at += 2 + length;
    }
}

/// Phones store photos sideways and say so, which the picture does not
/// reflect yet.
fn decode(bytes: &[u8], side: u32, memory: u64) -> io::Result<(DynamicImage, Orientation)> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(memory);
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    // The decoders do not count all that they need themselves.
    if reader.format() == Some(ImageFormat::Jpeg) {
        let extra = jpeg_memory(bytes).ok_or_else(invalid)?;
        limits.reserve(extra).map_err(|_| invalid())?;
    }
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|_| invalid())?;
    limits
        .reserve(decoder.total_bytes())
        .map_err(|_| invalid())?;
    let orientation = decoder.orientation().map_err(|_| invalid())?;
    let picture = DynamicImage::from_decoder(decoder).map_err(|_| invalid())?;
    Ok((picture, orientation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb, RgbImage, Rgba, RgbaImage};

    const GAME: [u8; 32] = [0xa5; 32];

    fn profile() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path().join("profile");
        (directory, profile)
    }

    #[test]
    fn a_picture_is_copied_small_and_outlives_its_source() {
        let (directory, profile) = profile();
        assert_eq!(load(&profile, &GAME).unwrap(), None);
        // Left half red, right half blue, wider than it is tall.
        let source = directory.path().join("box.jpg");
        let blue = Rgb([0, 0, 255]);
        RgbImage::from_fn(
            1200,
            800,
            |x, _| if x < 600 { Rgb([255, 0, 0]) } else { blue },
        )
        .save(&source)
        .unwrap();
        let original = fs::read(&source).unwrap();
        let added = add(&profile, &GAME, &source).unwrap();
        assert_eq!((added.width, added.height), (512, 341));
        assert!(added.rgba[0] > 240 && added.rgba[2] < 15);
        assert!(added.rgba[511 * 4] < 15 && added.rgba[511 * 4 + 2] > 240);
        assert_eq!(fs::read(&source).unwrap(), original);
        fs::remove_file(&source).unwrap();
        assert_eq!(load(&profile, &GAME).unwrap(), Some(added));
        assert_eq!(load(&profile, &[1; 32]).unwrap(), None);
        remove(&profile, &GAME).unwrap();
        assert_eq!(load(&profile, &GAME).unwrap(), None);
        remove(&profile, &GAME).unwrap();
    }

    #[test]
    fn a_small_picture_keeps_its_pixels_and_transparency() {
        let (directory, profile) = profile();
        let source = directory.path().join("logo.PNG");
        let picture = RgbaImage::from_raw(2, 1, vec![1, 2, 3, 0, 4, 5, 6, 128]).unwrap();
        picture.save_with_format(&source, ImageFormat::Png).unwrap();
        let added = add(&profile, &GAME, &source).unwrap();
        assert_eq!((added.width, added.height), (2, 1));
        assert_eq!(added.rgba, picture.into_raw());
    }

    #[test]
    fn a_file_that_is_no_usable_picture_leaves_the_last_one() {
        let (directory, profile) = profile();
        let good = directory.path().join("good.png");
        RgbImage::new(4, 4).save(&good).unwrap();
        let kept = add(&profile, &GAME, &good).unwrap();
        let bad = directory.path().join("bad.png");
        let png = fs::read(&good).unwrap();
        // The header promises more than the limit, or more than follows.
        let mut huge = png.clone();
        huge[16..20].copy_from_slice(&100_000_u32.to_be_bytes());
        let jpeg = directory.path().join("good.jpg");
        RgbImage::from_fn(64, 64, |x, y| Rgb([x as u8 * 4, y as u8 * 4, 0]))
            .save(&jpeg)
            .unwrap();
        let jpeg = fs::read(jpeg).unwrap();
        for bytes in [
            &jpeg[..jpeg.len() - 20],
            &b""[..],
            b"not a picture",
            &png[..png.len() / 2],
            &huge,
        ] {
            fs::write(&bad, bytes).unwrap();
            let result = add(&profile, &GAME, &bad);
            assert!(matches!(result, Err(ArtworkError::Source)), "{result:?}");
        }
        File::create(&bad).unwrap().set_len(FILE_LIMIT + 1).unwrap();
        for source in [&*bad, directory.path(), Path::new("gone.png")] {
            let result = add(&profile, &GAME, source);
            assert!(matches!(result, Err(ArtworkError::Source)), "{result:?}");
        }
        assert_eq!(load(&profile, &GAME).unwrap(), Some(kept));
    }

    #[test]
    fn a_picture_that_needs_too_much_memory_is_refused() {
        let (directory, _) = profile();
        let source = directory.path().join("deep.png");
        // Eight bytes a pixel.
        ImageBuffer::<Rgba<u16>, _>::new(100, 100)
            .save(&source)
            .unwrap();
        let deep = fs::read(&source).unwrap();
        assert!(decode(&deep, 100, 79_999).is_err());
        assert!(decode(&deep, 100, 80_000).is_ok());
        assert!(decode(&deep, 99, 80_000).is_err());
    }

    /// 16x16 gray with this frame marker: the headers, a scan, the end.
    fn jpeg(frame: u8, scans: usize) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8];
        // A preview with an end of its own, within a segment.
        bytes.extend([0xff, 0xe1, 0, 6, 0xff, 0xda, 0xff, 0xd9]);
        bytes.extend([0xff, frame, 0, 11, 8, 0, 16, 0, 16, 1, 1, 0x11, 0]);
        for _ in 0..scans {
            bytes.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
            bytes.extend([0x12, 0xff, 0, 0xd9, 0xff, 0xd0, 0x34]);
        }
        bytes.extend([0xff, 0xd9]);
        bytes
    }

    #[test]
    fn a_progressive_jpeg_counts_its_parts() {
        assert_eq!(jpeg_memory(&jpeg(0xc0, 1)), Some(0));
        assert_eq!(jpeg_memory(&jpeg(0xc2, 3)), Some(32 * 32 * 2));
        for end in 0..jpeg(0xc2, 3).len() {
            assert_eq!(jpeg_memory(&jpeg(0xc2, 3)[..end]), None, "{end}");
        }
    }

    #[test]
    fn what_follows_a_jpeg_does_not_matter() {
        let (directory, _) = profile();
        let source = directory.path().join("motion.jpg");
        RgbImage::new(64, 64).save(&source).unwrap();
        let mut bytes = fs::read(&source).unwrap();
        bytes.extend([0, 1, 0xff, 0xda, 0, 9, 0xff, 0xc2, 0xff]);
        assert!(decode(&bytes, 64, MEMORY).is_ok());
    }

    #[test]
    fn a_sideways_photo_is_turned() {
        let (directory, profile) = profile();
        let source = directory.path().join("photo.jpg");
        RgbImage::new(800, 400).save(&source).unwrap();
        let mut bytes = fs::read(&source).unwrap();
        // One tag: turn a quarter to the right.
        let exif = b"\xff\xe1\0\x22Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        bytes.splice(2..2, *exif);
        fs::write(&source, bytes).unwrap();
        let added = add(&profile, &GAME, &source).unwrap();
        assert_eq!((added.width, added.height), (256, 512));
        assert_eq!(load(&profile, &GAME).unwrap(), Some(added));
    }

    #[test]
    fn a_damaged_copy_is_an_error_that_can_be_replaced_or_removed() {
        let (directory, profile) = profile();
        let good = directory.path().join("good.png");
        RgbImage::new(4, 4).save(&good).unwrap();
        add(&profile, &GAME, &good).unwrap();
        fs::write(path(&profile, &GAME), b"damaged").unwrap();
        assert!(load(&profile, &GAME).is_err());
        add(&profile, &GAME, &good).unwrap();
        assert!(load(&profile, &GAME).unwrap().is_some());
        fs::write(path(&profile, &GAME), b"damaged").unwrap();
        remove(&profile, &GAME).unwrap();
        assert_eq!(load(&profile, &GAME).unwrap(), None);
    }

    #[test]
    fn a_profile_that_can_not_store_says_so() {
        let (directory, profile) = profile();
        let good = directory.path().join("good.png");
        RgbImage::new(4, 4).save(&good).unwrap();
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join(FOLDER), b"").unwrap();
        let result = add(&profile, &GAME, &good);
        assert!(matches!(result, Err(ArtworkError::Profile)), "{result:?}");
    }
}
