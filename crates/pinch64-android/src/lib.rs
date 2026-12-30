// SPDX-License-Identifier: GPL-3.0-or-later

//! Thin Android adapter for the M1 direct-load diagnostic.
//!
//! The guest machine, its time and its state live in `pinch64-core`, and the
//! session in `pinch64-host`. This crate holds the adapter's own logic,
//! [`Instance`]: one guest field per request with the controller input held for
//! it, the field's new scanout as Android `ARGB_8888` pixels, its PCM, and the
//! shared state envelope. [`jni`](mod@jni) exposes it to the Kotlin app, which
//! owns the activity, the surface, pacing, program documents and where state
//! is stored. Audio output is not provided yet: each field's PCM is drained
//! and only reported in the trace.

#[cfg(all(feature = "game", any(target_os = "android", test)))]
mod game;
pub mod jni;
// Host JVM tests use the same storage path without a GPU build. The
// diagnostic APK has no game launcher or shortcut JNI entry points.
#[cfg(any(feature = "game", not(target_os = "android")))]
mod shortcut;

#[cfg(feature = "game")]
mod window {
    slint::slint! {
        #[edition = "1.19"]
        export { GameWindow } from "ui/game.slint";
    }
}

use pinch64_core::{ControllerState, ExecutionExit, VideoError};
use pinch64_host::{self as host, FieldOutcome, LoadError, Session, StateError};

/// How a field request ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    /// The field ended with a new scanout of this size, available from
    /// [`Instance::frame`].
    Frame { width: u16, height: u16 },
    /// The field ended without a usable new scanout: none, one outside the
    /// diagnostic subset, or one without a whole frame of pixels. The app keeps
    /// showing its previous frame.
    NoFrame,
    /// The guest stopped for another reason; it stays stopped until a reset or
    /// a restored state.
    Halted(ExecutionExit),
}

/// One loaded diagnostic program, owned by the app's single lifecycle owner.
pub struct Instance {
    session: Session,
    /// XRGB8888 pixels of the last field's new scanout, as `pinch64-host`
    /// converts them for every adapter.
    pixels: Vec<u32>,
    /// The last field's observations, for [`Instance::trace_line`].
    frame: Option<(u16, u16)>,
    pcm: Vec<[i16; 2]>,
    /// The last field's scanout was outside the diagnostic subset.
    video_error: Option<VideoError>,
    /// Why the guest stopped, until a reset or restored state resumes it.
    halted: Option<ExecutionExit>,
}

impl Instance {
    pub fn load(program: &[u8]) -> Result<Self, LoadError> {
        Ok(Self {
            session: Session::load(program)?,
            pixels: Vec::new(),
            frame: None,
            pcm: Vec::new(),
            video_error: None,
            halted: None,
        })
    }

    /// Hold `input` on controller port 1 and run to the next field boundary.
    pub fn run_field(&mut self, input: ControllerState) -> Field {
        let outcome = self.session.run_field(input);
        self.pcm.clear();
        if let Some(batch) = self.session.take_audio() {
            self.pcm.extend_from_slice(&batch.samples);
        }
        self.frame = None;
        self.video_error = None;
        match self.session.video() {
            Ok(Some(frame)) => {
                host::to_xrgb8888(frame, &mut self.pixels);
                if self.pixels.len() == usize::from(frame.width) * usize::from(frame.height) {
                    self.frame = Some((frame.width, frame.height));
                }
            }
            Ok(None) => {}
            Err(error) => self.video_error = Some(error),
        }
        match (outcome, self.frame) {
            (FieldOutcome::Halted(exit), _) => {
                self.halted = Some(exit);
                Field::Halted(exit)
            }
            (FieldOutcome::Field, Some((width, height))) => Field::Frame { width, height },
            (FieldOutcome::Field, None) => Field::NoFrame,
        }
    }

    /// The last field's new scanout, if it had one.
    pub fn frame(&self) -> Option<(u16, u16, &[u32])> {
        self.frame
            .map(|(width, height)| (width, height, self.pixels.as_slice()))
    }

    /// Copy the last field's new scanout into `out` as Android `ARGB_8888`
    /// colour values (opaque). Returns `false`, leaving `out` unchanged, when
    /// there is none or `out` does not hold exactly its pixels.
    pub fn copy_argb(&self, out: &mut [i32]) -> bool {
        let Some((_, _, pixels)) = self.frame() else {
            return false;
        };
        if out.len() != pixels.len() {
            return false;
        }
        for (argb, xrgb) in out.iter_mut().zip(pixels) {
            *argb = (0xFF00_0000 | xrgb) as i32;
        }
        true
    }

    /// Why the last field's scanout was not usable, if it was outside the
    /// diagnostic subset.
    pub fn video_error(&self) -> Option<VideoError> {
        self.video_error
    }

    /// The last field's observations in the shared trace format, as guest
    /// field `field`.
    pub fn trace_line(&self, field: u64) -> String {
        host::trace_line(
            field,
            &self.session.machine().state_digest(),
            self.frame(),
            &self.pcm,
        )
    }

    /// Why the guest stopped, if it has.
    pub fn halted(&self) -> Option<ExecutionExit> {
        self.halted
    }

    pub fn reset(&mut self) {
        self.session.reset();
        self.clear_observations();
    }

    /// The current state in the shared envelope, bound to the loaded program.
    pub fn save_state(&self) -> Vec<u8> {
        self.session.save_state()
    }

    /// Restore state saved by any adapter for the same program. A rejected
    /// state leaves the instance unchanged.
    pub fn restore_state(&mut self, data: &[u8]) -> Result<(), StateError> {
        self.session.restore_state(data)?;
        self.clear_observations();
        Ok(())
    }

    /// Forget the last field's observations and any stop: after a reset or a
    /// restored state, no field has run yet.
    fn clear_observations(&mut self) {
        self.frame = None;
        self.pcm.clear();
        self.video_error = None;
        self.halted = None;
    }
}

/// Nominal guest fields per second, for the app's pacing.
pub fn field_rate() -> f64 {
    host::field_rate()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../../../cases/m1-input-video-audio/program.bin");
    /// Samples 1 and 2 of cases/m1-input-video-audio/README.md.
    const SAMPLE_1: ControllerState = ControllerState {
        buttons: 0x8800,
        x: 32,
        y: -16,
    };
    const SAMPLE_2: ControllerState = ControllerState {
        buttons: 0x4021,
        x: 0,
        y: 127,
    };

    /// The README framebuffer's quadrants as opaque ARGB_8888: the given
    /// top-left colour, red, green and blue, each RGBA5551 channel expanded to
    /// eight bits by bit replication.
    fn readme_argb(top_left: u32) -> Vec<i32> {
        (0..240)
            .flat_map(|y| (0..320).map(move |x| (y, x)))
            .map(|(y, x)| match (y < 120, x < 160) {
                (true, true) => top_left,
                (true, false) => 0xFFFF_0000,
                (false, true) => 0xFF00_FF00,
                (false, false) => 0xFF00_00FF,
            } as i32)
            .collect()
    }

    #[test]
    fn the_fixture_presents_its_readme_pictures_as_opaque_argb() {
        let mut instance = Instance::load(FIXTURE).unwrap();
        let mut argb = vec![0; 320 * 240];
        assert_eq!(
            instance.run_field(SAMPLE_1),
            Field::Frame {
                width: 320,
                height: 240
            }
        );
        assert!(instance.copy_argb(&mut argb));
        // Frame 0's top-left colour: RGBA5551 (17, 0, 0) → (140, 0, 0).
        assert_eq!(argb, readme_argb(0xFF8C_0000));
        assert_eq!(
            instance.run_field(SAMPLE_2),
            Field::Frame {
                width: 320,
                height: 240
            }
        );
        assert!(instance.copy_argb(&mut argb));
        // Frame 1's: RGBA5551 (8, 0, 16) → (66, 0, 132).
        assert_eq!(argb, readme_argb(0xFF42_0084));
    }

    #[test]
    fn a_wrong_size_buffer_is_left_unchanged() {
        let mut instance = Instance::load(FIXTURE).unwrap();
        let mut short = vec![7; 320 * 240 - 1];
        assert!(!instance.copy_argb(&mut short), "no field run yet");
        instance.run_field(SAMPLE_1);
        assert!(!instance.copy_argb(&mut short));
        assert!(short.iter().all(|&pixel| pixel == 7));
    }

    #[test]
    fn restored_state_continues_with_the_same_trace() {
        let mut instance = Instance::load(FIXTURE).unwrap();
        instance.run_field(SAMPLE_1);
        let saved = instance.save_state();
        let first: Vec<String> = (1..6)
            .map(|field| {
                instance.run_field(SAMPLE_2);
                instance.trace_line(field)
            })
            .collect();
        instance.restore_state(&saved).unwrap();
        let again: Vec<String> = (1..6)
            .map(|field| {
                instance.run_field(SAMPLE_2);
                instance.trace_line(field)
            })
            .collect();
        assert_eq!(first, again);
    }

    #[test]
    fn reset_and_restore_forget_the_last_fields_observations() {
        let mut instance = Instance::load(FIXTURE).unwrap();
        let fresh = instance.trace_line(0);
        let saved = instance.save_state();
        let mut argb = vec![0; 320 * 240];
        for restore in [false, true] {
            instance.run_field(SAMPLE_1);
            assert!(instance.copy_argb(&mut argb));
            if restore {
                instance.restore_state(&saved).unwrap();
            } else {
                instance.reset();
            }
            // No field has run since: no frame to copy, and the trace shows
            // the restored machine with no frame and no PCM.
            assert_eq!(instance.frame(), None);
            assert!(!instance.copy_argb(&mut argb));
            assert_eq!(instance.trace_line(0), fresh);
        }
    }

    #[test]
    fn reset_and_restore_resume_a_stopped_guest() {
        // addiu $8, $0, 1; break: the M1 subset does not execute BREAK, so the
        // guest stops there, after the ADDIU changed a register. (BREAK itself
        // stops before any effect.)
        let program = [0x2408_0001_u32, 0x0000_000D]
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .collect::<Vec<u8>>();
        let mut instance = Instance::load(&program).unwrap();
        let fresh = instance.trace_line(0);
        let saved = instance.save_state();
        assert!(matches!(
            instance.run_field(ControllerState::default()),
            Field::Halted(_)
        ));
        // Running to the stop changed the machine.
        let stopped = instance.trace_line(0);
        assert_ne!(stopped, fresh);
        for restore in [false, true] {
            if restore {
                instance.restore_state(&saved).unwrap();
            } else {
                instance.reset();
            }
            assert_eq!(instance.halted(), None);
            assert_eq!(instance.trace_line(0), fresh);
            // The guest runs again from the start and stops in the same place.
            assert!(matches!(
                instance.run_field(ControllerState::default()),
                Field::Halted(_)
            ));
            assert_eq!(instance.trace_line(0), stopped);
        }
    }

    #[test]
    fn a_rejected_state_leaves_the_instance_running_where_it_was() {
        let mut instance = Instance::load(FIXTURE).unwrap();
        instance.run_field(SAMPLE_1);
        let before = instance.save_state();
        assert_eq!(
            instance.restore_state(b"not a state"),
            Err(StateError::Format)
        );
        assert_eq!(instance.save_state(), before);
    }
}
