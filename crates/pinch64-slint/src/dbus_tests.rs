// SPDX-License-Identifier: GPL-3.0-or-later

//! D-Bus header field compatibility for the Linux desktop clients.
//! Exercise the linked decoder in memory without a session bus.

use zbus::{
    Message,
    message::{PrimaryHeader, Type},
    zvariant::{
        Value,
        serialized::{Context, Data},
        to_bytes,
    },
};

/// Decode a reply with these header fields and an unknown flag the way a
/// connection decodes what it receives.
fn receive(fields: Vec<(u8, Value<'_>)>) -> zbus::Result<Message> {
    let primary = PrimaryHeader::new(Type::MethodReturn, 0);
    let context = Context::new_dbus(primary.endian_sig().into(), 0);
    let mut bytes = to_bytes(context, &(primary, fields)).unwrap().to_vec();
    // The third byte holds the flags. The table assigns 1, 2 and 4.
    bytes[2] |= 0x80;
    // The header ends on an 8-byte boundary, here before an empty body.
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    // SAFETY: Every string comes from a `str`, so it is valid UTF-8.
    unsafe { Message::from_bytes(Data::new(bytes, context)) }
}

#[test]
fn desktop_replies_keep_their_serial_across_extension_fields() {
    // The D-Bus header field table assigns 1 through 9. An unfamiliar
    // field still has a complete variant, including any alignment padding.
    let reply = receive(vec![
        (10, Value::from("extension")),
        (5, Value::from(42_u32)),
        (255, Value::from(1_u64)),
        (6, Value::from(":1.7")),
    ])
    .unwrap();
    let header = reply.header();
    assert_eq!(header.reply_serial().unwrap().get(), 42);
    assert_eq!(header.destination().unwrap().as_str(), ":1.7");
}

#[test]
fn reserved_and_mistyped_fields_still_fail_validation() {
    assert!(receive(vec![(5, Value::from(42_u32))]).is_ok());
    // Zero is invalid. Reply serial is a nonzero UINT32.
    for (code, value) in [
        (0, Value::from(42_u32)),
        (5, Value::from("42")),
        (5, Value::from(0_u32)),
    ] {
        assert!(receive(vec![(code, value)]).is_err());
    }
}
