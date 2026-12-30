// SPDX-License-Identifier: GPL-3.0-or-later

//! HTTPS is delegated to the platform curl. No redirects, no curlrc, no
//! credentials in child arguments or environment. Keep the configured
//! network proxy and trust store used by authorized Linux sessions.

use crate::process;
use anyhow::{Context, Result, anyhow, ensure};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use std::{env, fmt::Write, process::Command, time::Duration};

const HOST: &str = "PINCH64_LIBRARY_HOST";
const CLIENT: &str = "PINCH64_CF_CLIENT_ID";
const SECRET: &str = "PINCH64_CF_CLIENT_SECRET";
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn setting(name: &str) -> Result<String> {
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(env::VarError::NotPresent) => Ok(String::new()),
        Err(_) => Err(anyhow!("invalid library configuration")),
    }
}

fn request(host: &str, name: &str, id: &str, secret: &str) -> Result<String> {
    ensure!(
        host.contains('.')
            && host.split('.').all(|part| !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "set PINCH64_LIBRARY_HOST to your approved HTTPS hostname"
    );
    ensure!(
        id.is_empty() == secret.is_empty(),
        "incomplete library credential pair"
    );
    let path = utf8_percent_encode(name, ESCAPED);
    let mut text = format!("url = \"https://{host}/{path}\"\n");
    if !id.is_empty() {
        for (key, value) in [
            ("CF-Access-Client-Id", id),
            ("CF-Access-Client-Secret", secret),
        ] {
            ensure!(
                value.trim() == value && value.bytes().all(|b| (0x20..=0x7e).contains(&b)),
                "invalid library credential format"
            );
            // curl config double-quoted parameters recognize backslash
            // escapes. The printable ASCII restriction rules out newlines.
            let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
            writeln!(text, "header = \"{key}: {escaped}\"")?;
        }
    }
    Ok(text)
}

pub(super) fn download(name: &str, limit: usize) -> Result<Vec<u8>> {
    let payload = request(&setting(HOST)?, name, &setting(CLIENT)?, &setting(SECRET)?)?;
    let mut command = Command::new("curl");
    command
        .args([
            "--disable",
            "--silent",
            "--globoff",
            "--proto",
            "=https",
            "--max-redirs",
            "0",
            "--max-time",
            "60",
            "--user-agent",
            "pinch64-private-library/1",
            "--max-filesize",
        ])
        .arg(limit.to_string())
        .args(["--write-out", "\n%{http_code}", "--config", "-"])
        .env_remove(CLIENT)
        .env_remove(SECRET)
        .env_remove(HOST);
    // Check the streamed bound ourselves, even on curl versions where
    // --max-filesize checks only a known Content-Length. The last four
    // bytes of successful curl output are its separate status line.
    let mut body = process::pipe(
        &mut command,
        Some(payload.as_bytes()),
        limit + 4,
        Duration::from_secs(60),
    )
    .context("library connection failed")?;
    ensure!(
        body.ends_with(b"\n200"),
        "expected a complete HTTP 200 response"
    );
    body.truncate(body.len() - 4);
    ensure!(
        !body.is_empty() && body.len() <= limit,
        "empty or oversized input"
    );
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_single_escaped_https_target_and_optional_credential_pair() {
        let host = "example.invalid";
        let name = "roms/gb/Test #1 + 2.gb";
        assert_eq!(
            request(host, name, "", "").unwrap(),
            "url = \"https://example.invalid/roms/gb/Test%20%231%20%2B%202.gb\"\n"
        );
        let text = request(host, "roms/ü + ?%", "id", "a\"b\\c").unwrap();
        assert_eq!(
            text,
            "url = \"https://example.invalid/roms/%C3%BC%20%2B%20%3F%25\"\nheader = \"CF-Access-Client-Id: id\"\nheader = \"CF-Access-Client-Secret: a\\\"b\\\\c\"\n"
        );
        for bad in [
            "",
            "bad",
            "a..b",
            "https://example.invalid",
            "user@example.invalid",
            "a.b:1",
            "a.b/",
            "a.b\n",
        ] {
            assert!(request(bad, name, "", "").is_err());
        }
        for (id, password) in [
            ("id", ""),
            ("", "x"),
            ("id", "bad\n"),
            (" é", "x"),
            ("id", "x "),
        ] {
            assert!(request(host, name, id, password).is_err());
        }
    }
}
