// SPDX-License-Identifier: GPL-3.0-or-later

//! Calls into the NativeActivity for one worker attachment. No global
//! session pointer and no callbacks into Rust from provider or audio threads.

use super::worker::Worker;
use jni::errors::{Result, ThrowRuntimeExAndDefault};
use jni::objects::{JByteArray, JObject, JString};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JValue, JavaVM, jni_sig, jni_str};
use slint::android::AndroidApp;

pub(super) struct Platform(Global<JObject<'static>>);

// A private CartridgeActivity.Replacement. NativeActivity waits for the
// previous android_main before starting the new one and for the new one
// before final cleanup. The three accesses never overlap.
fn take_worker(env: &mut Env, slot: JObject) -> Result<Option<Worker>> {
    if slot.is_null()
        || env
            .get_field(&slot, jni_str!("worker"), jni_sig!("J"))?
            .j()?
            == 0
    {
        return Ok(None);
    }
    // SAFETY: Only retain_player sets this private long. A successful
    // take clears the field, so cleanup cannot take a claimed worker.
    unsafe { env.take_rust_field(slot, jni_str!("worker")) }.map(Some)
}

// A failure even before creating a Platform must not strand the worker.
// Kotlin passes only the incoming slot, after super.onDestroy returns.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_boburning_pinch64_CartridgeActivity_retireUnclaimed<'a>(
    mut env: EnvUnowned<'a>,
    _activity: JObject<'a>,
    slot: JObject<'a>,
) {
    env.with_env(|env| -> Result<()> {
        if let Some(worker) = take_worker(env, slot)? {
            eprintln!("Pinch64: retiring unclaimed cartridge worker");
            if let Err(error) = worker.join() {
                eprintln!("Pinch64: {error}");
            }
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

impl Platform {
    pub(super) fn new(app: &AndroidApp) -> Result<Self> {
        // SAFETY: android-activity supplies the process VM and a borrowed
        // global Activity reference valid for this call. Own a separate
        // reference until this window detaches, before android_main returns.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
        vm.attach_current_thread(|env| {
            let ptr = app.activity_as_ptr().cast();
            // SAFETY: see above. Never take ownership of the borrowed global.
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&ptr)? };
            Ok(Self(env.new_global_ref(activity)?))
        })
    }

    pub(super) fn previous_player(&self) -> Result<Option<Worker>> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            let slot = env
                .call_method(
                    &self.0,
                    jni_str!("previousPlayer"),
                    jni_sig!("()Ljava/lang/Object;"),
                    &[],
                )?
                .l()?;
            take_worker(env, slot)
        })
    }

    // Return ownership to the caller for final shutdown unless Android
    // has retained a fresh slot for the immediate replacement Activity.
    pub(super) fn retain_player(&self, worker: Worker) -> Result<Option<Worker>> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            let slot = env
                .call_method(
                    &self.0,
                    jni_str!("nextPlayer"),
                    jni_sig!("()Ljava/lang/Object;"),
                    &[],
                )?
                .l()?;
            if slot.is_null() {
                return Ok(Some(worker));
            }
            // SAFETY: A newly constructed Replacement has a zero long field
            // with no Kotlin accessors or serialization. Transfer just the
            // channel and join handle. The game never leaves its own thread.
            unsafe { env.set_rust_field(slot, jni_str!("worker"), worker)? };
            Ok(None)
        })
    }

    pub(super) fn focused_on_resume(&self) -> Result<bool> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            env.call_method(&self.0, jni_str!("focusedOnResume"), jni_sig!("()Z"), &[])?
                .z()
        })
    }

    pub(super) fn choose(&self, shortcut: bool) -> Result<bool> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            env.call_method(
                &self.0,
                jni_str!("chooseCartridge"),
                jni_sig!("(Z)Z"),
                &[JValue::Bool(shortcut)],
            )?
            .z()
        })
    }

    pub(super) fn game_closed(&self, eligible: bool) -> Result<()> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            env.call_method(
                &self.0,
                jni_str!("gameClosed"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(eligible)],
            )?
            .v()
        })
    }

    pub(super) fn selection(&self) -> Result<Option<std::result::Result<Vec<u8>, String>>> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            let selection = env
                .call_method(
                    &self.0,
                    jni_str!("takeSelection"),
                    jni_sig!("()Lio/github/boburning/pinch64/Selection;"),
                    &[],
                )?
                .l()?;
            if selection.is_null() {
                return Ok(None);
            }
            let bytes = env
                .call_method(&selection, jni_str!("getBytes"), jni_sig!("()[B"), &[])?
                .l()?;
            if bytes.is_null() {
                let text = env
                    .call_method(
                        selection,
                        jni_str!("getMessage"),
                        jni_sig!("()Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                let message = JString::cast_local(env, text)?.try_to_string(env)?;
                return Ok(Some(Err(message)));
            }
            let bytes = JByteArray::cast_local(env, bytes)?;
            Ok(Some(Ok(env.convert_byte_array(bytes)?)))
        })
    }

    pub(super) fn confirm_end(&self, unfinished: bool) -> Result<()> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            env.call_method(
                &self.0,
                jni_str!("confirmEnd"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(unfinished)],
            )?
            .v()
        })
    }

    pub(super) fn end_decision(&self) -> Result<i32> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            env.call_method(&self.0, jni_str!("endDecision"), jni_sig!("()I"), &[])?
                .i()
        })
    }

    pub(super) fn start_sound(&self) -> Result<bool> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            env.call_method(&self.0, jni_str!("startSound"), jni_sig!("()Z"), &[])?
                .z()
        })
    }

    pub(super) fn play(&self, samples: &[[i16; 2]]) -> Result<i32> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            let pcm = samples.as_flattened();
            let buffer = env.new_short_array(pcm.len())?;
            buffer.set_region(env, 0, pcm)?;
            env.call_method(
                &self.0,
                jni_str!("playSound"),
                jni_sig!("([S)I"),
                &[JValue::Object(&buffer)],
            )?
            .i()
        })
    }

    pub(super) fn stop_sound(&self) -> Result<()> {
        JavaVM::singleton()?.attach_current_thread(|env| {
            env.call_method(&self.0, jni_str!("stopSound"), jni_sig!("()V"), &[])?
                .v()
        })
    }
}
