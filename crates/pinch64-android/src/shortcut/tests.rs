// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use tempfile::tempdir;

// Original v1 writer, source bytes "ABC". Keep this independent of the codec.
const LEGACY: &[u8] = b"LCSOqAyVklXvr+FluDAEON5nu4HYc4v0mO33aboIkZQ=1\n\
                       tdQEXD9Gb6kf4sxqvnkjKhpXzfEE96JucW4KHieJ33g=\n\
                       content://example/document/1";

#[test]
fn preserve_the_v1_bytes_and_verify_every_position() {
    let parsed = decode(LEGACY).unwrap();
    assert_eq!(parsed.uri, "content://example/document/1");
    assert_eq!(parsed.source, checksum(b"ABC"));
    assert_eq!(encode(&parsed).unwrap(), LEGACY);
    for i in 0..LEGACY.len() {
        let mut broken = LEGACY.to_vec();
        broken[i] ^= 1;
        assert!(decode(&broken).is_none());
        assert!(decode(&LEGACY[..i]).is_none());
    }
}

#[test]
fn valid_checksums_do_not_excuse_bad_version_encoding_or_field_width() {
    let checked = |s: &[u8]| decode(&[checksum(s).as_bytes(), s].concat());
    let mut invalid = LEGACY[HEADER..].to_owned();
    invalid[0] = b'2';
    assert_eq!(checked(&invalid), None);
    invalid[0] = b'1';
    invalid.push(0xff);
    assert_eq!(checked(&invalid), None);
    for width in [21, 22, 23] {
        let body = format!("1\n{}\ncontent://example/2", "🎮".repeat(width));
        assert_eq!(checked(body.as_bytes()).is_some(), width == 22);
    }
}

#[test]
fn only_missing_or_exactly_cleared_means_empty_and_limit_is_in_bytes() -> io::Result<()> {
    let root = tempdir()?;
    let path = root.path().join("game.shortcut");
    assert_eq!(read(&path)?, None);
    assert!(read(root.path()).is_err());
    for data in [b"".as_slice(), b"No shortcut", b"No shortcut\n\n"] {
        fs::write(&path, data)?;
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
    fs::write(&path, EMPTY)?;
    assert_eq!(read(&path)?, None);
    let mut record = decode(LEGACY).unwrap();
    record.uri.push_str(&"x".repeat(LIMIT - LEGACY.len()));
    let mut raw = encode(&record)?;
    assert_eq!(raw.len(), LIMIT);
    fs::write(&path, &raw)?;
    assert_eq!(read(&path)?, Some(record.clone()));
    raw.push(b'x');
    fs::write(&path, &raw)?;
    assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
    record.uri.push('x');
    assert_eq!(
        encode(&record).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuse_links_and_nonregular_paths_even_if_the_bytes_are_valid() -> io::Result<()> {
    let root = tempdir()?;
    let path = root.path().join("game.shortcut");
    let other = root.path().join("other");
    std::os::unix::fs::symlink(&other, &path)?;
    assert!(read(&path).is_err()); // dangling
    fs::write(&other, LEGACY)?;
    assert!(read(&path).is_err());
    fs::remove_file(&path)?;
    let _listener = std::os::unix::net::UnixListener::bind(&path)?;
    assert!(read(&path).is_err());
    Ok(())
}
