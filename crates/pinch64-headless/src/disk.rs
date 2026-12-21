// SPDX-License-Identifier: GPL-3.0-or-later

//! 64DD disk changes between requests and what the guest wrote to the disk
//! in the drive, for cartridge diagnostics. Disk files are only read.

use pinch64_core::{DiskImage, DiskWrites, Machine};
use pinch64_host::{CartridgeSession, sha256_hex};
use std::path::{Path, PathBuf};

/// A `--disk-change`: before request `before`, take the disk out (`None`)
/// or insert the disk in this file.
#[derive(Clone)]
pub(crate) struct PlannedChange {
    before: u32,
    file: Option<PathBuf>,
}

pub(crate) fn planned_change(text: &str) -> Result<PlannedChange, String> {
    let (before, target) = text
        .split_once(':')
        .filter(|(_, target)| !target.is_empty())
        .ok_or("expected N:none|FILE")?;
    let before = before
        .parse()
        .map_err(|_| "expected a request number N from 0")?;
    Ok(PlannedChange {
        before,
        file: (target != "none").then(|| target.into()),
    })
}

/// The files `--disk-change` reads.
pub(crate) fn files(planned: &[PlannedChange]) -> impl Iterator<Item = (&'static str, &Path)> {
    planned
        .iter()
        .filter_map(|change| Some(("--disk-change", change.file.as_deref()?)))
}

/// The latest request a change names, to check against --fields.
pub(crate) fn last_change(planned: &[PlannedChange]) -> Option<u32> {
    planned.iter().map(|change| change.before).max()
}

/// One change with its disk read, ready to apply.
struct Change {
    before: u32,
    disk: Option<DiskImage>,
}

/// What one change did, for the report.
#[derive(serde::Serialize)]
pub(crate) struct ChangeReport {
    request: u32,
    change: &'static str,
    /// The inserted disk, or the ejected one with the guest's writes.
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    /// Blocks the guest wrote to an ejected disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    written_blocks: Option<usize>,
    outcome: &'static str,
}

impl ChangeReport {
    pub(crate) fn print(&self) {
        print!(
            "Disk change before request {} {}: {}",
            self.request, self.change, self.outcome
        );
        if let Some(sha256) = &self.sha256 {
            print!(", SHA-256 {sha256}");
        }
        if let Some(blocks) = self.written_blocks {
            print!(", written blocks {blocks}");
        }
        println!();
    }

    /// Why the run fails because of this change, if it was refused.
    pub(crate) fn problem(&self) -> Option<String> {
        (self.outcome != "done").then(|| {
            format!(
                "--disk-change before request {}: {} {}",
                self.request, self.change, self.outcome
            )
        })
    }
}

/// The planned changes and the disks taken out so far. A disk of an image
/// taken out earlier in the run, from whichever file, goes back in as the
/// guest left it, so a movie's `disk` lines, which name images, decide it.
pub(crate) struct Changes {
    pending: Vec<Change>,
    /// Ejected disks with the guest's writes; each image's latest.
    ejected: Vec<(DiskImage, DiskWrites)>,
}

/// A file's key: its canonical path when it has one, so that two spellings
/// of one file are read once.
fn key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.into())
}

impl Changes {
    /// Read every disk the changes insert, in request order with the given
    /// order kept within a request.
    pub(crate) fn load(planned: &[PlannedChange], format: crate::Format) -> Result<Self, String> {
        // Each file is read once; its changes share the image.
        let mut read: Vec<(PathBuf, DiskImage)> = Vec::new();
        let mut pending = Vec::with_capacity(planned.len());
        for change in planned {
            let disk = match change.file.as_deref() {
                None => None,
                Some(path) => {
                    let file = key(path);
                    let disk = match read.iter().find(|(other, _)| *other == file) {
                        Some((_, disk)) => disk.clone(),
                        None => {
                            let disk = crate::read_disk_image(path, format)?;
                            read.push((file.clone(), disk.clone()));
                            disk
                        }
                    };
                    Some(disk)
                }
            };
            pending.push(Change {
                before: change.before,
                disk,
            });
        }
        pending.sort_by_key(|change| change.before);
        pending.reverse();
        Ok(Self {
            pending,
            ejected: Vec::new(),
        })
    }

    /// Apply the changes due before request `index`, in order.
    pub(crate) fn apply(
        &mut self,
        session: &mut CartridgeSession,
        index: u32,
    ) -> Vec<ChangeReport> {
        let mut reports = Vec::new();
        while self
            .pending
            .last()
            .is_some_and(|change| change.before <= index)
        {
            let change = self.pending.pop().expect("a due change");
            reports.push(match change.disk {
                None => self.eject(session, index),
                Some(disk) => self.insert(session, index, disk),
            });
        }
        reports
    }

    fn eject(&mut self, session: &mut CartridgeSession, index: u32) -> ChangeReport {
        let mut report = ChangeReport {
            request: index,
            change: "eject",
            sha256: None,
            written_blocks: None,
            outcome: if session.halted().is_some() {
                "unavailable"
            } else {
                "empty"
            },
        };
        let written = session
            .machine()
            .disk_image()
            .and_then(|_| session.machine().written_disk_image())
            .filter(|_| session.halted().is_none());
        if let Some((disk, writes)) = session.take_disk() {
            let (bytes, blocks) = written.expect("a disk in the drive has an image");
            report.sha256 = Some(sha256_hex(&bytes));
            report.written_blocks = Some(blocks);
            report.outcome = "done";
            self.ejected
                .retain(|(other, _)| other.sha256() != disk.sha256());
            self.ejected.push((disk, writes));
        }
        report
    }

    fn insert(
        &mut self,
        session: &mut CartridgeSession,
        index: u32,
        disk: DiskImage,
    ) -> ChangeReport {
        let mut report = ChangeReport {
            request: index,
            change: "insert",
            sha256: None,
            written_blocks: None,
            outcome: "done",
        };
        let returning = self
            .ejected
            .iter()
            .position(|(other, _)| other.sha256() == disk.sha256());
        let fresh = crate::result::lower_hex(&disk.sha256());
        let inserted = match returning {
            // The same disk, under its identity, with what the guest wrote.
            Some(position) => {
                let (disk, writes) = self.ejected[position].clone();
                let inserted = session.insert_disk_with_writes(disk, writes);
                if inserted {
                    self.ejected.remove(position);
                }
                inserted
            }
            None => session.insert_disk(disk),
        };
        if inserted {
            report.sha256 = Some(match returning {
                Some(_) => {
                    let (bytes, _) = session
                        .machine()
                        .written_disk_image()
                        .expect("the inserted disk has an image");
                    sha256_hex(&bytes)
                }
                None => fresh,
            });
        } else {
            report.outcome = if session.halted().is_some() {
                "unavailable"
            } else {
                "occupied"
            };
        }
        report
    }

    /// The changes as movie lines, in the order they are made, each disk
    /// named by its image's SHA-256.
    pub(crate) fn events(&self) -> Vec<pinch64_host::movie::DiskEvent> {
        self.pending
            .iter()
            .rev()
            .map(|change| pinch64_host::movie::DiskEvent {
                request: change.before,
                disk: change
                    .disk
                    .as_ref()
                    .map(|disk| crate::result::lower_hex(&disk.sha256())),
            })
            .collect()
    }

    /// Changes still pending after `requests`, which never ran.
    pub(crate) fn pending(&self) -> impl Iterator<Item = String> + '_ {
        self.pending.iter().rev().map(|change| {
            format!(
                "--disk-change {}: not made, the run ended first",
                change.before
            )
        })
    }
}

pub(crate) struct Report {
    /// Blocks the guest wrote to the disk in the drive at the end, and the
    /// SHA-256 of the NDD image with those writes applied, or `None` for an
    /// empty drive.
    disk: Option<(usize, String)>,
    // Export errors can contain local paths. Only the outcome goes into JSON.
    export: Option<Result<(), String>>,
}

impl Report {
    pub(crate) fn json(&self) -> serde_json::Value {
        let mut disk = match &self.disk {
            Some((written_blocks, sha256)) => serde_json::json!({
                "inserted": true,
                "written_blocks": written_blocks,
                "sha256": sha256,
            }),
            None => serde_json::json!({ "inserted": false }),
        };
        if let Some(result) = &self.export {
            disk["written"] = result.is_ok().into();
        }
        disk
    }

    pub(crate) fn print(&self) {
        match &self.disk {
            Some((written_blocks, sha256)) => {
                println!("Disk written blocks {written_blocks}");
                println!("Disk SHA-256 {sha256}");
            }
            None => println!("Disk none"),
        }
        if let Some(result) = &self.export {
            println!("Disk image written: {}", result.is_ok());
        }
    }

    pub(crate) fn export_error(self) -> Option<String> {
        self.export?.err()
    }
}

/// Summarize the disk in the drive at the end and, with `out`, write it as
/// an NDD image with the guest's writes applied to a file that must not
/// exist yet. An empty drive writes nothing, which is an export error.
pub(crate) fn report(machine: &Machine, out: Option<&Path>) -> Report {
    let written = machine.written_disk_image();
    let export = out.map(|path| match &written {
        Some((bytes, _)) => crate::sd_card::write_image(path, bytes, "disk output"),
        None => Err(format!(
            "disk output {}: the drive held no disk at the end",
            path.display()
        )),
    });
    Report {
        disk: written.map(|(bytes, blocks)| (blocks, sha256_hex(&bytes))),
        export,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_core::{CartridgeImage, DiskDriveIpl};
    use pinch64_host::LaunchHardware;

    const BLOCK: usize = 232 * 85;

    /// A retail disk of type 0 with only its system blocks.
    fn disk_bytes() -> Vec<u8> {
        let mut record = [0u8; 0xe8];
        record[..4].copy_from_slice(&0xe848_d316u32.to_be_bytes());
        record[4] = 0x10;
        record[5] = 0x10;
        record[0x18..0x1c].fill(0xff);
        record[0x1c] = 0x80;
        let mut bytes = vec![0; 0x3dec800];
        for lba in [0, 1, 8, 9] {
            for sector in bytes[lba * BLOCK..(lba + 1) * BLOCK]
                .as_chunks_mut::<0xe8>()
                .0
            {
                *sector = record;
            }
        }
        bytes
    }

    #[test]
    fn a_disk_taken_out_goes_back_in_from_any_file_of_its_image() {
        let dir = std::env::temp_dir().join(format!("pinch64-disk-return-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = disk_bytes();
        let copy = dir.join("copy.ndd");
        std::fs::write(&copy, &bytes).unwrap();
        let disk = DiskImage::from_dump(&bytes).unwrap();

        let mut ipl = vec![0; 4 << 20];
        ipl[..4].copy_from_slice(&[0x80, 0x27, 0x07, 0x40]);
        let cartridge = CartridgeImage::from_bytes(
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec(),
        )
        .unwrap();
        let mut session = CartridgeSession::boot_image_with_disk_drive(
            cartridge,
            None,
            LaunchHardware::default(),
            None,
            DiskDriveIpl::new(ipl.into()).unwrap(),
            Some(disk.clone()),
        )
        .unwrap();
        // Stand in for a guest write: one block in the user area.
        let mut file = b"P64DDW\x00\x01".to_vec();
        file.extend(disk.sha256());
        file.extend(1u32.to_be_bytes());
        file.extend(24u16.to_be_bytes());
        file.extend(vec![0x5a; BLOCK]);
        let writes = DiskWrites::from_file(&disk, &file).unwrap();
        assert!(session.resume_disk_writes(writes.clone()));
        let (written, _) = session.machine().written_disk_image().unwrap();

        // The disk was loaded from another file than the one put back.
        let planned = ["0:none", &format!("0:{}", copy.display()), "1:none"]
            .map(|text| planned_change(text).unwrap());
        let mut changes = Changes::load(&planned, crate::Format::Text).unwrap();
        // The copy has been read; nothing is left behind if a check fails.
        std::fs::remove_dir_all(&dir).unwrap();
        let reports = changes.apply(&mut session, 0);
        assert!(reports.iter().all(|report| report.outcome == "done"));
        assert_eq!(reports[0].written_blocks, Some(1));
        assert_eq!(reports[1].sha256, Some(sha256_hex(&written)));
        // The same disk, under its identity, with the write.
        assert_eq!(
            session.machine().disk_image().map(DiskImage::sha256),
            Some(disk.sha256())
        );
        assert_eq!(session.machine().disk_writes(), Some(&writes));
        // Taken out again, it still counts the write.
        let reports = changes.apply(&mut session, 1);
        assert_eq!(reports[0].written_blocks, Some(1));
    }
}
