// SPDX-License-Identifier: GPL-3.0-or-later

//! Native methods of `io.github.boburning.pinch64.Native` (android/app).
//!
//! The Kotlin lifecycle owner holds one handle from [`load`] per loaded
//! program, calls the other methods with it from one thread at a time, and
//! passes it to `release` exactly once, after which it is not used again. A
//! handle is therefore the only reference to its [`Instance`] while a call runs.
//! Invalid arguments throw `IllegalArgumentException`; a JNI failure or a panic
//! throws `RuntimeException`. Neither crosses the boundary as a Rust panic.
//! After a `RuntimeException` the handle's instance may be part-way through a
//! call, so the owner must only `release` it.

use crate::{Field, Instance};
use jni::errors::{Error, ThrowRuntimeExAndDefault};
use jni::objects::{JByteArray, JClass, JIntArray, JString};
use jni::strings::JNIString;
use jni::sys::{jboolean, jdouble, jint, jlong};
use jni::{Env, EnvUnowned, jni_str};
use pinch64_core::ControllerState;
use pinch64_host::{WriteStateError, write_owned_state};
use std::path::Path;

/// Throw `IllegalArgumentException` with `message`; the native method then
/// returns its default value. `throw_new` never returns `Ok` (a successful
/// throw is `Err(Error::JavaException)`), so `reject(...)?` always leaves the
/// method; any value after it only satisfies the type.
fn reject(env: &mut Env, message: impl AsRef<str>) -> Result<(), Error> {
    env.throw_new(
        jni_str!("java/lang/IllegalArgumentException"),
        JNIString::new(message),
    )
}

/// The instance behind a handle. The null handle (what `load` returns after
/// throwing, and what the app's session holds once released) throws
/// `IllegalArgumentException` instead.
///
/// # Safety
/// A non-zero `handle` came from [`load`], has not been released, and no other
/// call is using it (the lifecycle owner's contract above).
unsafe fn instance<'a>(env: &mut Env, handle: jlong) -> Result<&'a mut Instance, Error> {
    if handle == 0 {
        reject(env, "no loaded program: the handle is 0")?;
        return Err(Error::JavaException);
    }
    // SAFETY: the caller's contract makes this the only live reference to a
    // live boxed Instance.
    Ok(unsafe { &mut *(handle as *mut Instance) })
}

/// Load a program; returns its handle, or 0 after throwing when it does not load.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_load<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    program: JByteArray<'caller>,
) -> jlong {
    env.with_env(|env| -> Result<jlong, Error> {
        let program = env.convert_byte_array(&program)?;
        match Instance::load(&program) {
            Ok(instance) => Ok(Box::into_raw(Box::new(instance)) as jlong),
            Err(error) => {
                reject(env, format!("the program does not load: {error}"))?;
                Ok(0)
            }
        }
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Run one field holding this controller input. Returns `width << 16 | height`
/// when the field has a new scanout, 0 when it has none, and -1 when the guest
/// has stopped (see `haltReason`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_runField<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    buttons: jint,
    x: jint,
    y: jint,
) -> jint {
    env.with_env(|env| -> Result<jint, Error> {
        let (Ok(buttons), Ok(x), Ok(y)) =
            (u16::try_from(buttons), i8::try_from(x), i8::try_from(y))
        else {
            reject(env, format!("not a controller state: {buttons:#x} {x} {y}"))?;
            return Ok(0);
        };
        // SAFETY: the lifecycle owner's handle contract.
        let instance = unsafe { instance(env, handle) }?;
        Ok(
            match instance.run_field(ControllerState { buttons, x, y }) {
                Field::Frame { width, height } => (jint::from(width) << 16) | jint::from(height),
                Field::NoFrame => 0,
                Field::Halted(_) => -1,
            },
        )
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Copy the last field's new scanout into `pixels` as `ARGB_8888` colours.
/// Returns false, leaving `pixels` unchanged, when there is none or `pixels`
/// does not hold exactly its pixels.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_copyFrame<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    pixels: JIntArray<'caller>,
) -> jboolean {
    env.with_env(|env| -> Result<jboolean, Error> {
        // SAFETY: the lifecycle owner's handle contract.
        let instance = unsafe { instance(env, handle) }?;
        let Some((_, _, frame)) = instance.frame() else {
            return Ok(false);
        };
        if pixels.len(env)? != frame.len() {
            return Ok(false);
        }
        let mut argb = vec![0; frame.len()];
        instance.copy_argb(&mut argb);
        pixels.set_region(env, 0, &argb)?;
        Ok(true)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Why the guest stopped, after `runField` returned -1; empty otherwise.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_haltReason<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) -> JString<'caller> {
    env.with_env(|env| -> Result<JString<'caller>, Error> {
        // SAFETY: the lifecycle owner's handle contract.
        let instance = unsafe { instance(env, handle) }?;
        let reason = instance.halted().map(|exit| format!("{exit:?}"));
        JString::from_str(env, reason.unwrap_or_default())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Why the last field's scanout was not shown, when it was outside the
/// diagnostic subset; empty otherwise.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_videoError<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) -> JString<'caller> {
    env.with_env(|env| -> Result<JString<'caller>, Error> {
        // SAFETY: the lifecycle owner's handle contract.
        let instance = unsafe { instance(env, handle) }?;
        let error = instance.video_error().map(|error| format!("{error:?}"));
        JString::from_str(env, error.unwrap_or_default())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// The last field's observations in the shared trace format, as field `field`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_traceLine<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    field: jlong,
) -> JString<'caller> {
    env.with_env(|env| -> Result<JString<'caller>, Error> {
        let Ok(field) = u64::try_from(field) else {
            reject(env, format!("not a field number: {field}"))?;
            return JString::from_str(env, "");
        };
        // SAFETY: the lifecycle owner's handle contract.
        let instance = unsafe { instance(env, handle) }?;
        JString::from_str(env, instance.trace_line(field))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_reset<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) {
    env.with_env(|env| -> Result<(), Error> {
        // SAFETY: the lifecycle owner's handle contract.
        unsafe { instance(env, handle) }?.reset();
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// The current state in the shared envelope.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_saveState<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) -> JByteArray<'caller> {
    env.with_env(|env| -> Result<JByteArray<'caller>, Error> {
        // SAFETY: the lifecycle owner's handle contract.
        let state = unsafe { instance(env, handle) }?.save_state();
        env.byte_array_from_slice(&state)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Publish an app-private file. Only a directory sync
/// failure can make the new bytes visible without confirming the write.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_writePrivateFile<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    path: JString<'caller>,
    state: JByteArray<'caller>,
) -> jboolean {
    env.with_env(|env| -> Result<jboolean, Error> {
        let path = path.try_to_string(env)?;
        let bytes = env.convert_byte_array(&state)?;
        publish(env, Path::new(&path), &bytes)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Both state and shortcut publication must distinguish a refused write
/// from an unconfirmed directory sync after replacement.
pub(super) fn publish(env: &mut Env, path: &Path, bytes: &[u8]) -> Result<bool, Error> {
    match write_owned_state(path, bytes) {
        Ok(()) => Ok(true),
        Err(WriteStateError::DirectorySync(_)) => Ok(false),
        Err(WriteStateError::BeforeReplacement(error)) => {
            env.throw_new(
                jni_str!("java/io/IOException"),
                JNIString::new(error.to_string()),
            )?;
            Ok(false)
        }
    }
}

/// Restore saved state; throws, leaving the instance unchanged, when it is
/// rejected.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_restoreState<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
    state: JByteArray<'caller>,
) {
    env.with_env(|env| -> Result<(), Error> {
        let state = env.convert_byte_array(&state)?;
        // SAFETY: the lifecycle owner's handle contract.
        if let Err(error) = unsafe { instance(env, handle) }?.restore_state(&state) {
            reject(env, format!("the state was not restored: {error}"))?;
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Free the instance. The handle is not used again.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_release<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    handle: jlong,
) {
    env.with_env(|_| -> Result<(), Error> {
        if handle != 0 {
            // SAFETY: the handle came from `load` and is released once.
            drop(unsafe { Box::from_raw(handle as *mut Instance) });
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Nominal guest fields per second, for pacing.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_Native_fieldRate<'caller>(
    _env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> jdouble {
    crate::field_rate()
}
