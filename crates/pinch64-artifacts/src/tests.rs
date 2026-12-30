// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use serde_json::json;
use std::fs;

#[test]
fn reject_competing_json_definitions_and_trailing_data_without_echoing_them() {
    for bytes in [
        r#"{"nested":[{"PRIVATE":1,"PRIVATE":2}]}"#,
        r#"{"PRIVATE":1,"\u0050RIVATE":2}"#,
        r#"{"PRIVATE":0}{}"#,
        r#"{"PRIVATE":NaN}"#,
        r#"{"PRIVATE":1e900}"#,
    ] {
        let error = parse_json(bytes.as_bytes()).unwrap_err();
        assert!(!error.to_string().contains("PRIVATE"));
    }
    let word = parse_json(b"{\"count\":18446744073709551615}").unwrap();
    assert_eq!(word["count"], u64::MAX);
    fields(&word, &["count"], "report").unwrap();
    assert!(fields(&word, &[], "report").is_err());
}

#[test]
fn publish_once_and_read_only_complete_bounded_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("PRIVATE name");
    let bytes = vec![3; 65537];
    write_new(&path, &bytes, "report").unwrap();
    let error = write_new(&path, b"other", "report").unwrap_err();
    assert!(!error.to_string().contains("PRIVATE"));
    assert!(read_input(&path, bytes.len() - 1).is_err());
    assert_eq!(read_input(&path, bytes.len()).unwrap(), bytes);
    let hash = digest_reader(fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(hash, digest(&bytes));
    assert!(is_sha(&json!(hash)));
    assert!(!is_sha(&json!(hash.to_uppercase())));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        let link = root.path().join("link");
        symlink(root.path().join("missing"), &link).unwrap();
        assert!(write_new(&link, b"contents", "copy").is_err());
        assert!(link.is_symlink());
        assert!(!root.path().join("missing").exists());
    }
}

#[test]
fn strict_pages_require_a_clean_end_and_keep_duplicate_diagnostics_private() {
    let pages = br#"[1][2,3]"#;
    assert!(super::parse_json(pages).is_err());
    assert_eq!(
        super::parse_json_stream(pages).unwrap(),
        [serde_json::json!([1]), serde_json::json!([2, 3])]
    );
    assert!(super::parse_json_stream(b"[] [").is_err());
    let err = super::parse_json_stream(br#"[] [{"private":0,"private":1}]"#).unwrap_err();
    assert_eq!(err.to_string(), "a member is given twice");
}

#[cfg(unix)]
#[test]
fn private_replay_directory_does_not_rely_on_a_restrictive_umask() {
    use std::os::unix::fs::PermissionsExt;
    let replay = private_tempdir().unwrap();
    assert_eq!(
        fs::metadata(replay.path()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn only_cache_directories_can_be_reused_and_never_through_a_symlink() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("results");
    create_private_dir(&path).unwrap();
    assert!(create_private_dir(&path).is_err());
    cache_directory(&path).unwrap();
    let file = tmp.path().join("file");
    fs::write(&file, b"fixture").unwrap();
    assert!(cache_directory(&file).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        let link = tmp.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(cache_directory(&link).is_err());
    }
}

#[test]
fn report_numbers_do_not_alias_when_decoded() {
    let a = parse_json(br#"{"future":1.0000000000000007}"#).unwrap();
    let b = parse_json(br#"{"future":1.0000000000000009}"#).unwrap();
    assert_ne!(a["future"], b["future"]);
    assert_eq!(a["future"].as_f64(), Some(1.0000000000000007));
    let valid = br#"[-9223372036854775808,18446744073709551615,"x\"18446744073709551616\\",18446744073709551617.0,-1.25e20]"#;
    let numbers = parse_json(valid).unwrap();
    assert_eq!(numbers[0].as_i64(), Some(i64::MIN));
    assert_eq!(numbers[1].as_u64(), Some(u64::MAX));
    assert!(numbers[2].is_string());
    assert_eq!(numbers[3].as_f64(), Some(18446744073709551617.0));
    assert_eq!(numbers[4].as_f64(), Some(-1.25e20));
}

#[test]
fn integer_overflow_never_becomes_a_rounded_guest_observation() {
    for unsupported in [
        "18446744073709551616",
        "18446744073709551617",
        "-9223372036854775809",
        "123456789012345678901234567890",
    ] {
        let raw = format!(r#"{{"private":[0,{{"future":{unsupported}}}]}}"#);
        let error = parse_json(raw.as_bytes()).unwrap_err().to_string();
        assert!(!error.contains("private") && !error.contains(unsupported));
        assert!(parse_json_stream(format!("[][{raw}]").as_bytes()).is_err());
    }
}

#[test]
fn an_interruption_during_staging_leaves_no_output_or_temporary_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("unpublished");
    let attempt = write_new_checked(&path, b"new bytes", "artifact", || {
        assert!(!path.exists());
        assert_eq!(fs::read_dir(directory.path())?.count(), 1);
        Err(anyhow!("interrupted"))
    });
    assert_eq!(attempt.unwrap_err().to_string(), "interrupted");
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}
