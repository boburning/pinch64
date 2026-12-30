// SPDX-License-Identifier: GPL-3.0-or-later

//! Literal shell and patch advice. Never run proposed commands or pass their
//! Git options through to a subprocess. Git only supplies candidate names.

use super::repo::{Repo, digest, git_timed, resolve};
use anyhow::{Context, Result};
use regex::Regex;
use rustix::fs::{Mode, OFlags, openat};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const PRIVATE: &str =
    "Check private inputs and fixture provenance before writing or publishing.";
const OUTSIDE: &str = "Destination outside this checkout. Verify ownership and isolation.";
const AMBIGUOUS: &str =
    "Uncertain shell or Git scope. Check private inputs and destructive operations manually.";
const SHORT: Duration = Duration::from_secs(2);
type Warning = Option<&'static str>;

const FIXTURES: &[(&str, &str)] = &[
    (
        "crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64",
        "f522db2e31a701f82597f399e76d55c9487760d015aff9d90176b463ae39a068",
    ),
    (
        "crates/pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64",
        "7e4a1506edc288823d3cdbf5850a12e3a952b1d8ce0708cdda32e5a53c898c07",
    ),
    (
        "crates/pinch64-headless/tests/fixtures/libdragon-crash/crash.z64",
        "86d25f352a166c2b3a1c2a194668be38888bd7cf48becdaa03399776fef0c8a8",
    ),
    (
        "crates/pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64",
        "bdb794689cbcd3bd1b7767745ddd1195167eab708e82260595f18dde954d87a7",
    ),
    (
        "crates/pinch64-headless/tests/fixtures/libdragon-rdp-coverage/rdpcoverage.z64",
        "d26f51aa3695c75191a74afb63bc2f0074ec42f5d069581eab502cfa125e3c4c",
    ),
    (
        "crates/pinch64-headless/tests/fixtures/libdragon-rdp-scene/rdpscene.z64",
        "9cb25d09176af5b34256cc6ffc3c535cebea62193452bf8abc8350d5146732ba",
    ),
    (
        "crates/pinch64-headless/tests/fixtures/libdragon-sc64-usb/usblog.z64",
        "68c4662fcb9c833daa67acffcd548e1d827bf32c89582591e5a299bafcb08251",
    ),
    (
        "crates/pinch64-headless/tests/fixtures/libdragon-training/training.z64",
        "4feb7b4daf540c0c97aa00c8c156c9ed4a9e79d375d60515340cf4cc74166bb7",
    ),
];

pub fn fixture(path: &Path) -> Option<&'static str> {
    let name = path.to_str()?;
    FIXTURES
        .iter()
        .find_map(|(approved, digest)| (name == *approved).then_some(*digest))
}

#[test]
fn approved_fixtures_still_exist_with_recorded_digest() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (path, expected) in FIXTURES {
        assert_eq!(
            digest(std::fs::read(root.join(path)).unwrap()),
            *expected,
            "{path}"
        );
    }
}

pub fn sensitive(path: &Path) -> bool {
    let lowercase = path.to_string_lossy().to_ascii_lowercase();
    let path = Path::new(&lowercase);
    path.ends_with(".codex/hooks.json")
        || matches!(
            path.extension().and_then(OsStr::to_str),
            Some(
                "n64"
                    | "z64"
                    | "v64"
                    | "ndd"
                    | "d64"
                    | "rom"
                    | "bios"
                    | "pif"
                    | "mpk"
                    | "sra"
                    | "eep"
                    | "fla"
                    | "sav"
                    | "srm"
                    | "state"
                    | "savestate"
                    | "key"
                    | "p12"
                    | "pem"
            )
        )
        || path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| {
                matches!(
                    name,
                    ".env" | "id_rsa" | "id_ed25519" | "credentials.json" | "pifdata.bin"
                ) || name.starts_with(".env.")
            })
        || path.iter().any(|part| {
            matches!(
                part.to_str(),
                Some("private-library" | "private-exports" | "private-diagnostics")
            )
        })
}

fn destination(repo: &Repo, cwd: &Path, name: &str) -> Warning {
    if sensitive(Path::new(name)) {
        return Some(PRIVATE);
    }
    match resolve(&cwd.join(name)) {
        Ok(path) if sensitive(&path) => Some(PRIVATE),
        Ok(path) if !path.starts_with(&repo.root) => Some(OUTSIDE),
        Ok(_) => None,
        Err(_) => Some(AMBIGUOUS),
    }
}

fn approved(repo: &Repo, path: &Path) -> Option<bool> {
    let name = path.strip_prefix(&repo.root).ok()?;
    let expected = fixture(name)?;
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    // Only these exact paths can be opened. Never follow a replaced link,
    // even in a parent directory. Refuse devices, executables and extra data.
    let mut file = File::open(&repo.root).ok()?;
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    for part in name.iter() {
        file = openat(&file, part, flags, Mode::empty()).ok()?.into();
    }
    let info = file.metadata().ok()?;
    if !info.is_file() || info.mode() & 0o111 != 0 || info.len() > 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes).ok()?;
    Some(digest(bytes) == expected)
}

fn staging(repo: &Repo, cwd: &Path, args: &[&str]) -> Result<Warning> {
    if !cwd.starts_with(&repo.root) {
        return Ok(Some(OUTSIDE));
    }
    let mut paths = Vec::new();
    let (mut external, mut dry, mut all, mut update, mut force, mut literal) =
        (false, false, false, false, false, false);
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        if literal || !arg.starts_with('-') {
            paths.push(arg);
            continue;
        }
        match arg {
            "--" => literal = true,
            "--dry-run" => dry = true,
            "--no-dry-run" => dry = false,
            "--all" => all = true,
            "--update" => update = true,
            "--force" => force = true,
            "--pathspec-from-file" => {
                args.next();
                external = true;
            }
            _ if arg.starts_with("--pathspec-from-file=") => external = true,
            _ if arg.len() > 1 && arg[1..].chars().all(|c| "nAufqv".contains(c)) => {
                dry |= arg.contains('n');
                all |= arg.contains('A');
                update |= arg.contains('u');
                force |= arg.contains('f');
            }
            _ => return Ok(Some(AMBIGUOUS)),
        }
    }
    if dry {
        return Ok(None);
    }
    if external {
        return Ok(Some(
            "Check staging paths from the external pathspec for private inputs.",
        ));
    }
    if paths.is_empty() && !all && !update {
        return Ok(None);
    }
    for name in &paths {
        if !name.starts_with(':')
            && !name.contains(['*', '?', '['])
            && let Some(warning) = destination(repo, cwd, name)
            && approved(repo, &cwd.join(name)) != Some(true)
        {
            return Ok(Some(warning));
        }
    }
    let mut flags = vec!["ls-files", "-z", "--full-name", "--modified"];
    if !update {
        flags.push("--others");
        if !force {
            flags.push("--exclude-standard");
        }
    }
    flags.push("--");
    // -A and -u without pathspecs operate on the whole checkout even
    // when called from a subdirectory.
    let base = if paths.is_empty() { &repo.root } else { cwd };
    flags.extend(paths);
    let names = git_timed(base, &flags, SHORT)?;
    for raw in names.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        let name = Path::new(OsStr::from_bytes(raw));
        if sensitive(name) {
            let file = repo.root.join(name);
            if (file.is_symlink() || file.try_exists()?) && approved(repo, &file) != Some(true) {
                return Ok(Some(PRIVATE));
            }
        }
    }
    Ok(None)
}

fn simple(repo: &Repo, mut cwd: PathBuf, mut words: &[&str]) -> Result<Warning> {
    let Some(exe) = words.first().copied() else {
        return Ok(None);
    };
    if exe == "git" {
        words = &words[1..];
        let mut configured = false;
        while let [option @ ("-C" | "-c"), value, rest @ ..] = words {
            if *option == "-C" {
                cwd = resolve(&cwd.join(value))?;
            } else {
                configured = true;
            }
            words = rest;
        }
        match words {
            [flag, ..]
                if flag.starts_with('-')
                    && words
                        .iter()
                        .any(|w| matches!(*w, "add" | "rm" | "mv" | "reset" | "clean")) =>
            {
                return Ok(Some(AMBIGUOUS));
            }
            ["add", ..] if configured => return Ok(Some(AMBIGUOUS)),
            ["add", args @ ..] => return staging(repo, &cwd, args),
            ["worktree", "remove", ..] if words.contains(&"-f") || words.contains(&"--force") => {
                return Ok(Some(
                    "Verify ownership and uncommitted changes before forced worktree removal.",
                ));
            }
            ["reset", ..] if words.contains(&"--hard") => {
                return Ok(Some(
                    "Verify checkout ownership and recoverable edits before hard reset.",
                ));
            }
            ["clean", args @ ..]
                if args
                    .iter()
                    .any(|w| *w == "--force" || w.starts_with('-') && w.contains('f')) =>
            {
                if !cwd.starts_with(&repo.root)
                    || !git_timed(&cwd, &["status", "--porcelain", "--ignored"], SHORT)?.is_empty()
                {
                    return Ok(Some(
                        "Forced cleanup may remove uncommitted or ignored files.",
                    ));
                }
                return Ok(None);
            }
            ["rm" | "mv", ..] => {}
            _ => return Ok(None),
        }
    } else if !matches!(exe, "cp" | "mv" | "rm" | "touch" | "tee") {
        return Ok((words.contains(&"git")
            && words.contains(&"add")
            && !matches!(exe, "echo" | "printf"))
        .then_some(AMBIGUOUS));
    }
    let mut positional = false;
    for (index, target) in words.iter().enumerate().skip(1) {
        if *target == "--" && !positional {
            positional = true;
        } else if (positional || !target.starts_with('-'))
            && let Some(warning) = destination(repo, &cwd, target)
        {
            if warning == OUTSIDE && exe == "cp" && index < words.len() - 1 {
                continue;
            }
            return Ok(Some(warning));
        }
    }
    Ok(None)
}

enum Token {
    Word(String),
    Operator(String),
}

/// Recognize operators *before* shlex removes quoting. An adjacent numeric
/// descriptor is special, a numeric directory separated by a space is not.
fn tokens(mut source: &str) -> Option<Vec<Token>> {
    let pattern = Regex::new(r#"^(?:([ \t]+|#.*)|(&>>|&>|>>|>\||>&|<&|&&|\|\||\|&|[;&|<>])|((?:\\.|'[^']*'|"(?:[^"\\]|\\.)*"|[^ \t;&|<>'"\\])+))"#).ok()?;
    let mut tokens = Vec::new();
    while !source.is_empty() {
        let captures = pattern.captures(source)?;
        let rest = &source[captures[0].len()..];
        if let Some(operator) = captures.get(2) {
            tokens.push(Token::Operator(operator.as_str().into()));
        } else if let Some(word) = captures.get(3) {
            let descriptor =
                rest.starts_with(['<', '>']) && word.as_str().bytes().all(|c| c.is_ascii_digit());
            if !descriptor {
                let mut split = shlex::split(word.as_str())?;
                if split.len() != 1 {
                    return None;
                }
                tokens.push(Token::Word(split.pop()?));
            }
        }
        source = rest;
    }
    Some(tokens)
}

pub fn inspect(repo: &Repo, payload: &Value) -> Result<Warning> {
    let data = &payload["tool_input"];
    let command = data["command"].as_str().context("Missing command")?;
    let cwd = data["cwd"]
        .as_str()
        .or_else(|| payload["cwd"].as_str())
        .unwrap_or(".");
    let mut cwd = resolve(&repo.root.join(cwd))?;
    if payload["tool_name"] == "apply_patch" {
        let paths = Regex::new(r"^\*\*\* (?:Add File|Update File|Delete File|Move to): (.+)$")?;
        return Ok(command
            .lines()
            .filter_map(|line| paths.captures(line))
            .find_map(|caps| destination(repo, &cwd, &caps[1])));
    }
    if command.contains(['\n', '\x60', '$', '(', ')', '{', '}']) {
        let uncertain = Regex::new(r"\b(rm|reset|clean|remove|add|mv|cp|tee|touch)\b|>")?;
        return Ok(uncertain.is_match(command).then_some(AMBIGUOUS));
    }
    let Some(parts) = tokens(command) else {
        return Ok(Some(AMBIGUOUS));
    };
    let mut parts = parts.iter();
    let mut words = Vec::new();
    let mut redirected = None;
    while let Some(part) = parts.next() {
        match part {
            Token::Word(word) => words.push(word.as_str()),
            Token::Operator(op) if op.contains(['<', '>']) => {
                let Some(Token::Word(target)) = parts.next() else {
                    return Ok(Some(AMBIGUOUS));
                };
                if matches!(op.as_str(), ">&" | "<&")
                    && (target == "-" || target.bytes().all(|b| b.is_ascii_digit()))
                {
                    continue;
                }
                if op != "<" && target != "/dev/null" {
                    let warning = destination(repo, &cwd, target);
                    if warning == Some(PRIVATE) {
                        return Ok(warning);
                    }
                    redirected = redirected.or(warning);
                }
            }
            Token::Operator(_) => {
                if let ["cd", path] = words.as_slice() {
                    cwd = resolve(&cwd.join(path))?;
                }
                if let Some(warning) = simple(repo, cwd.clone(), &words)? {
                    return Ok(Some(warning));
                }
                words.clear();
            }
        }
    }
    Ok(simple(repo, cwd, &words)?.or(redirected))
}
