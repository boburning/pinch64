// SPDX-License-Identifier: GPL-3.0-or-later
//! Archive order, permissions and timestamps belong to the recipe, not the build directory.

use crate::inputs::{check_name, regular_files};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, GzBuilder, read::MultiGzDecoder, write::GzEncoder};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
};
use time::OffsetDateTime;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) type Tar = tar::Builder<GzEncoder<BufWriter<File>>>;

pub(crate) fn write_tar(
    path: &Path,
    epoch: u32,
    compression: u32,
    write: impl FnOnce(&mut Tar) -> Result<()>,
) -> Result<()> {
    let output = BufWriter::new(File::create_new(path)?);
    let stream = GzBuilder::new()
        .mtime(epoch)
        .write(output, Compression::new(compression));
    let mut tar = tar::Builder::new(stream);
    write(&mut tar)?;
    tar.into_inner()?.finish()?.flush()?;
    Ok(())
}

pub(crate) fn append(
    tar: &mut Tar,
    name: &str,
    epoch: u32,
    mode: u32,
    size: u64,
    data: impl Read,
) -> Result<()> {
    check_name(name)?;
    let mut header = tar::Header::new_gnu();
    header.set_mode(mode);
    header.set_size(size);
    header.set_mtime(epoch.into());
    header.set_uid(0);
    header.set_gid(0);
    tar.append_data(&mut header, name, data)
        .with_context(|| format!("writing archive member {name}"))?;
    Ok(())
}

pub(crate) fn append_bytes(
    tar: &mut Tar,
    name: &str,
    epoch: u32,
    mode: u32,
    data: &[u8],
) -> Result<()> {
    append(tar, name, epoch, mode, data.len() as u64, data)
}

/// Read every regular file, including the gzip trailer. A tar reader alone stops
/// at the first zero header and can miss a second archive or a truncated gzip.
pub(crate) fn read_tar(
    path: &Path,
    mut visit: impl FnMut(&str, &tar::Header, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut tar = tar::Archive::new(MultiGzDecoder::new(BufReader::new(file)));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let name = String::from_utf8(entry.path_bytes().into_owned())?;
        check_name(&name)?;
        ensure!(
            entry.header().entry_type().is_file(),
            "not a regular file: {name}"
        );
        visit(&name, &entry.header().clone(), &mut entry)
            .with_context(|| format!("reading {name} from {}", path.display()))?;
    }
    let mut trailer = tar.into_inner();
    let mut bytes = [0; 8192];
    loop {
        let n = trailer.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        ensure!(
            bytes[..n].iter().all(|&b| b == 0),
            "unexpected data after tar archive"
        );
    }
    Ok(())
}

fn zip_time(epoch: u32) -> Result<DateTime> {
    let when = OffsetDateTime::from_unix_timestamp(epoch.max(315_532_800).into())?;
    DateTime::from_date_and_time(
        when.year().try_into()?,
        when.month() as u8,
        when.day(),
        when.hour(),
        when.minute(),
        when.second(),
    )
    .map_err(|_| anyhow::anyhow!("invalid ZIP timestamp {epoch}"))
}

pub(crate) fn zip_options(stamp: DateTime, mode: u32) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(9))
        .last_modified_time(stamp)
        // The default on Windows identifies entries as DOS, which makes
        // readers infer 0664 even for a 0755 executable. The recipe owns
        // every entry's Unix mode, including in corresponding source.
        .system(zip::System::Unix)
        .unix_permissions(mode)
}

pub(crate) fn write_zip(stage: &Path, out: &Path, epoch: u32) -> Result<()> {
    let stamp = zip_time(epoch)?;
    let mut zip = ZipWriter::new(BufWriter::new(File::create_new(out)?));
    for (name, path) in regular_files(stage)? {
        let mode = if name.ends_with(".so") { 0o755 } else { 0o644 };
        zip.start_file(name, zip_options(stamp, mode))?;
        io::copy(&mut File::open(path)?, &mut zip)?;
    }
    zip.finish()?.flush()?;
    Ok(())
}

pub(crate) fn read_zip(path: &Path) -> Result<ZipArchive<BufReader<File>>> {
    let archive = ZipArchive::new(BufReader::new(File::open(path)?))?;
    // ZipArchive internally indexes by name. Check the raw central directory count.
    ensure!(
        !archive.has_duplicate_names(),
        "duplicate name in {}",
        path.display()
    );
    for index in 0..archive.len() {
        let entry = archive.by_index_data(index)?;
        let name = std::str::from_utf8(entry.name_raw())?;
        check_name(name)?;
        ensure!(
            entry.is_file() && matches!(entry.unix_mode().unwrap_or(0) & 0o170000, 0 | 0o100000),
            "expected a regular file: {name}"
        );
    }
    Ok(archive)
}

pub(crate) fn unpack(stage: &Path, name: &str, mode: u32, mut contents: impl Read) -> Result<()> {
    check_name(name)?;
    let path = stage.join(name);
    fs::create_dir_all(path.parent().context("expected a parent directory")?)?;
    let mut out = File::create_new(&path)?;
    io::copy(&mut contents, &mut out)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

/// Used for the complete package checks, never for arbitrary source archives.
pub(crate) fn extract(package: &Path, dest: &Path) -> Result<BTreeMap<String, u32>> {
    let mut modes = BTreeMap::new();
    fs::create_dir(dest)?;
    let mut seen = BTreeSet::new();
    let mut install = |name: &str, mode: u32, data: &mut dyn Read| -> Result<()> {
        ensure!(
            seen.insert(name.to_lowercase()),
            "duplicate package path {name}"
        );
        modes.insert(name.to_owned(), mode);
        unpack(dest, name, mode, data)
    };
    if package.extension().is_some_and(|s| s == "zip") {
        let mut zip = read_zip(package)?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let name = std::str::from_utf8(entry.name_raw())?.to_owned();
            install(&name, entry.unix_mode().unwrap_or(0o644), &mut entry)?;
        }
    } else {
        read_tar(package, |name, header, data| {
            install(name, header.mode()?, data)
        })?;
    }
    Ok(modes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inputs::sha256;

    const EPOCH: u32 = 1_700_000_000;

    #[test]
    fn zip_bytes_and_permissions_come_from_the_recipe() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut hashes = BTreeSet::new();
        for (i, names) in [["a.so", "b"], ["b", "a.so"]].iter().enumerate() {
            let stage = tmp.path().join(i.to_string());
            fs::create_dir_all(stage.join("licenses"))?;
            for name in names {
                fs::write(stage.join(name), name.repeat(100))?;
            }
            fs::write(stage.join("licenses/x.txt"), "text")?;
            let out = tmp.path().join(format!("{i}.zip"));
            write_zip(&stage, &out, EPOCH)?;
            hashes.insert(sha256(&out)?);
            let zip = read_zip(&out)?;
            assert_eq!(
                zip.file_names_raw().collect::<Vec<_>>(),
                [b"a.so".as_slice(), b"b", b"licenses/x.txt"]
            );
            let so = zip.by_index_data(0)?;
            assert_eq!(so.system(), zip::System::Unix);
            assert_eq!(so.unix_mode(), Some(0o100755));
            assert_eq!(zip.by_index_data(1)?.unix_mode(), Some(0o100644));
            assert_eq!(
                so.last_modified(),
                Some(DateTime::from_date_and_time(2023, 11, 14, 22, 13, 20).unwrap())
            );
        }
        assert_eq!(hashes.len(), 1);
        Ok(())
    }

    #[test]
    fn tar_keeps_long_names_and_rejects_bad_trailers_and_duplicate_entries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let out = tmp.path().join("payload.tar.gz");
        let path = format!("prefix/{}/file.txt", "long-name".repeat(26));
        write_tar(&out, EPOCH, 5, |tar| {
            append_bytes(tar, &path, EPOCH, 0o644, b"payload")?;
            append_bytes(tar, "item", EPOCH, 0o755, b"1")?;
            append_bytes(tar, "ITEM", EPOCH, 0o755, b"2")
        })?;
        let mut seen = Vec::new();
        read_tar(&out, |name, header, _| {
            assert_eq!(header.mtime()?, EPOCH as u64);
            assert_eq!((header.uid()?, header.gid()?), (0, 0));
            seen.push(name.to_owned());
            Ok(())
        })?;
        assert_eq!(seen, [&path, "item", "ITEM"]);
        assert!(extract(&out, &tmp.path().join("stage")).is_err());
        File::options()
            .write(true)
            .open(&out)?
            .set_len(fs::metadata(&out)?.len() - 2)?;
        assert!(read_tar(&out, |_, _, _| Ok(())).is_err());
        Ok(())
    }

    #[test]
    fn names_are_checked_before_joining_a_path() {
        for bad in [
            "", ".", "..", "here/", "../x", "/x", "C:/x", "d\\x", "x//y", "a/./b", "x\0",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }
}
