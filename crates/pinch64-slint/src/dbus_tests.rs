// SPDX-License-Identifier: GPL-3.0-or-later

//! D-Bus header field compatibility for the Linux desktop clients.
//! Exercise the linked decoder in memory without a session bus.

use zbus::{
    message::{Header, PrimaryHeader, Type},
    zvariant::{Value, serialized::Context, to_bytes},
};

#[test]
fn desktop_replies_keep_their_serial_across_extension_fields() {
    // The D-Bus header field table assigns 1 through 9. An unfamiliar
    // field still has a complete variant, including any alignment padding.
    let primary = PrimaryHeader::new(Type::MethodReturn, 0);
    let context = Context::new_dbus(primary.endian_sig().into(), 0);
    let fields = vec![
        (10_u8, Value::from("extension")),
        (5, Value::from(42_u32)),
        (255, Value::from(1_u64)),
        (6, Value::from(":1.7")),
    ];
    let data = to_bytes(context, &(primary, fields)).unwrap();
    let (header, consumed): (Header<'_>, _) = data.deserialize().unwrap();
    assert_eq!(consumed, data.len());
    assert_eq!(header.reply_serial().unwrap().get(), 42);
    assert_eq!(header.destination().unwrap().as_str(), ":1.7");
}

#[test]
fn reserved_and_mistyped_fields_still_fail_validation() {
    // Zero is invalid. Reply serial is a nonzero UINT32.
    for (code, value) in [
        (0_u8, Value::from(42_u32)),
        (5, Value::from("42")),
        (5, Value::from(0_u32)),
    ] {
        let primary = PrimaryHeader::new(Type::MethodReturn, 0);
        let context = Context::new_dbus(primary.endian_sig().into(), 0);
        let data = to_bytes(context, &(primary, vec![(code, value)])).unwrap();
        assert!(data.deserialize::<Header<'_>>().is_err());
    }
}
