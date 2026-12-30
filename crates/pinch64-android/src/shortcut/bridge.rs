// SPDX-License-Identifier: GPL-3.0-or-later

//! Stateless JNI methods for the game launcher's ShortcutFile. No handles,
//! activity references or calls into permission code under a Rust lock.

use super::{EMPTY, Record, encode, read};
use jni::{
    Env, EnvUnowned,
    errors::{Error, ThrowRuntimeExAndDefault},
    jni_str,
    objects::{JClass, JObjectArray, JString},
    sys::jboolean,
};
use std::{io, path::Path};

fn checked<T>(env: &mut Env, result: io::Result<T>) -> Result<T, Error> {
    match result {
        Ok(value) => Ok(value),
        Err(e) => {
            // A provider URI or private path must not appear in a diagnostic.
            if e.kind() == io::ErrorKind::InvalidData {
                env.throw_new(
                    jni_str!("java/lang/IllegalArgumentException"),
                    jni_str!("Invalid shortcut"),
                )?;
            } else {
                env.throw_new(
                    jni_str!("java/io/IOException"),
                    jni_str!("Cannot access shortcut"),
                )?;
            }
            Err(Error::JavaException)
        }
    }
}

type Fields<'a> = JObjectArray<'a, JString<'a>>;

/// Return `[URI, source digest]` for Android to validate, or null if absent.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_ShortcutFile_read<'a>(
    mut env: EnvUnowned<'a>,
    _class: JClass<'a>,
    path: JString<'a>,
) -> Fields<'a> {
    env.with_env(|env| -> Result<Fields<'a>, Error> {
        let path = path.try_to_string(env)?;
        let Some(record) = checked(env, read(Path::new(&path)))? else {
            return Ok(Fields::default());
        };
        let uri = env.new_string(&record.uri)?;
        let digest = env.new_string(&record.source)?;
        let fields = JObjectArray::<JString>::new(env, 2, &uri)?;
        fields.set_element(env, 1, &digest)?;
        Ok(fields)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Both nulls publish the clear marker. An unconfirmed write must never
/// authorize the next grant, even when the new record is already visible.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_ShortcutFile_write<'a>(
    mut env: EnvUnowned<'a>,
    _class: JClass<'a>,
    path: JString<'a>,
    uri: JString<'a>,
    source: JString<'a>,
) -> jboolean {
    env.with_env(|env| -> Result<jboolean, Error> {
        let path = path.try_to_string(env)?;
        let path = Path::new(&path);
        if uri.is_null() && source.is_null() {
            return crate::jni::publish(env, path, EMPTY);
        }
        let record = Record {
            uri: uri.try_to_string(env)?,
            source: source.try_to_string(env)?,
        };
        let bytes = checked(env, encode(&record))?;
        crate::jni::publish(env, path, &bytes)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}
