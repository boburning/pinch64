// SPDX-License-Identifier: GPL-3.0-or-later

//! Single connected controller, one held value per request. A refusal is
//! terminal: the guest has already executed the offending request.
use super::{Poll, Script};

pub(super) fn parse(text: &str) -> Result<Script, String> {
    // Keep the sample index out of ordinary per-field script readers.
    let body = text
        .strip_prefix("poll-input-v1\n")
        .filter(|s| s.starts_with("program "))
        .ok_or("expected poll-input-v1 followed by program SHA256")?;
    let script = Script::parse(body)?;
    if script.has_ports()
        || script.disconnects_primary()
        || script.start().is_none()
        || !matches!(script.end(), Some(1..=2048))
    {
        return Err(
            "poll input requires a declared start, only port one connected and end 1..2048".into(),
        );
    }
    Ok(script)
}

pub(super) fn consumed(
    script: &Script,
    cursor: u64,
    polls: Option<&[Option<Poll>; 4]>,
    start: u64,
    end: u64,
) -> Result<u64, String> {
    let [primary, None, None, None] = polls.ok_or("missing controller observations")? else {
        return Err("unexpected extra port".into());
    };
    let Some(p) = primary else { return Ok(0) };
    if !matches!((p.count, p.first.is_some()), (1, false) | (2, true)) {
        return Err(format!("cannot observe all {} reads", p.count));
    }
    let mut previous = None;
    for (offset, reply) in p.first.iter().chain([&p.last]).enumerate() {
        let sample = cursor + offset as u64;
        if Some(sample) == script.end() {
            return Err(format!("exhausted at sample {sample}"));
        }
        let t = reply.guest_ticks;
        if !(start..=end).contains(&t) || previous.is_some_and(|last| t <= last) {
            return Err(format!("invalid read timing at sample {sample}"));
        }
        previous = Some(t);
        let input = script.ports_at(sample)[0].expect("connected port");
        if offset > 0 && Some(input) != script.ports_at(cursor)[0] {
            return Err(format!("distinct input at sample {sample} within request"));
        }
        let [hi, lo] = input.buttons.to_be_bytes();
        if *reply.bytes != [hi, lo, input.x as u8, input.y as u8] {
            return Err(format!("incomplete or different reply at sample {sample}"));
        }
    }
    Ok(p.count)
}
