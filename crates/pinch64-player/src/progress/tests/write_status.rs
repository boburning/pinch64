// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn failed_media_report_each_cause_and_keep_the_first_write_error() {
    use io::ErrorKind::{PermissionDenied, StorageFull};

    let mut failure = SyncFailure::default();
    failure.record(0, io::Error::from(PermissionDenied).into());
    failure.record(1, io::Error::from(StorageFull).into());
    failure.record(2, io::Error::from(StorageFull).into());
    failure.record(3, FileFailure::Conflict);
    failure.record(
        4,
        FileFailure::Write(WriteStateError::DirectorySync(StorageFull.into())),
    );

    assert_eq!(failure.conflicts, 0b01000);
    assert_eq!(
        failure.status,
        WriteStatus {
            full: 0b00110,
            unconfirmed: 0b10000,
            other: 0b00001,
        }
    );
    assert!(matches!(
        failure.write,
        Some(WriteStateError::BeforeReplacement(error)) if error.kind() == PermissionDenied
    ));
}
