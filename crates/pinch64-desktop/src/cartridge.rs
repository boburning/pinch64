// SPDX-License-Identifier: GPL-3.0-or-later

//! `--cartridge`: boot a cartridge image through `pinch64-host`'s cartridge
//! session and own its save file.
//!
//! The session runs the guest's own IPL3 and one VI field per request. This
//! module only supplies input, pacing by guest time, audio, the window and
//! the single writer of the save file. With the `rdp` feature a paraLLEl-RDP
//! renderer draws guest RDP work and each field's scanout; without it, or
//! without a usable Vulkan device, a guest that draws stops with an explicit
//! report.

use crate::{Options, Pacer, Reported, Sound, VIEW, input, write_state};
use pinch64_host::{CartridgeField, CartridgeSession, CartridgeSnapshot, GUEST_TICKS_PER_SECOND};
use sdl3::event::Event;
use sdl3::keyboard::Scancode;
use sdl3::pixels::{Color, PixelFormat};
use sdl3::render::{FRect, ScaleMode};
use sdl3::sys::render::SDL_RendererLogicalPresentation;
use std::path::Path;
use std::time::Duration;

/// The committed save as last written to (or read from) the save file.
struct SaveFile<'a> {
    path: Option<&'a Path>,
    persisted: Option<Vec<u8>>,
    unsaved_reported: bool,
}

impl SaveFile<'_> {
    /// Write the session's committed save if it changed. Without `--save` a
    /// changed save is reported once and kept only in memory.
    fn sync(&mut self, session: &CartridgeSession) -> Result<(), String> {
        let Some(current) = session.save() else {
            return Ok(());
        };
        if self.persisted.as_deref() == Some(current) {
            return Ok(());
        }
        match self.path {
            Some(path) => {
                write_state(path, current)
                    .map_err(|e| format!("cannot write the save to {}: {e}", path.display()))?;
                self.persisted = Some(current.to_vec());
            }
            None if !self.unsaved_reported => {
                self.unsaved_reported = true;
                eprintln!("the guest changed its save; without --save it is not kept");
            }
            None => {}
        }
        Ok(())
    }
}

pub fn run(options: &Options) -> Result<(), String> {
    let image = std::fs::read(&options.program)
        .map_err(|e| format!("cannot read {}: {e}", options.program.display()))?;
    let existing = match &options.save {
        Some(path) => match std::fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        },
        None => None,
    };
    let mut session = CartridgeSession::boot(image, existing.clone().map(Vec::into_boxed_slice))
        .map_err(|e| format!("cannot boot {}: {e}", options.program.display()))?;
    // A new save file is written at the first change, not at boot, so an
    // existing file always holds what the guest last committed.
    let mut save = SaveFile {
        path: options.save.as_deref(),
        persisted: existing.or_else(|| session.save().map(<[u8]>::to_vec)),
        unsaved_reported: false,
    };
    #[cfg(feature = "rdp")]
    match pinch64_host::Renderer::new() {
        Ok(renderer) => {
            assert!(
                session.attach_renderer(renderer),
                "a fresh session has not used the RDP"
            );
        }
        Err(e) => eprintln!("no RDP renderer ({e}); a guest that draws will stop"),
    }
    #[cfg(not(feature = "rdp"))]
    eprintln!("built without the rdp feature: a guest that draws will stop");

    let sdl = sdl3::init().map_err(|e| e.to_string())?;
    let video = sdl.video().map_err(|e| e.to_string())?;
    let audio = sdl
        .audio()
        .inspect_err(|e| eprintln!("no audio output ({e}); continuing without sound"))
        .ok();
    let window = video
        .window(
            "Pinch64 (cartridge)",
            VIEW.0 * options.scale,
            VIEW.1 * options.scale,
        )
        .resizable()
        .build()
        .map_err(|e| e.to_string())?;
    let mut canvas = window.into_canvas();
    canvas
        .set_logical_size(VIEW.0, VIEW.1, SDL_RendererLogicalPresentation::LETTERBOX)
        .map_err(|e| e.to_string())?;
    let creator = canvas.texture_creator();
    let mut texture = None;
    let mut sound = Sound {
        reported: audio.is_none(),
        ..Sound::default()
    };
    if let Some(path) = &options.audio_dump {
        let file = std::fs::File::create(path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        sound.dump = Some(std::io::BufWriter::new(file));
    }
    let mut pump = sdl.event_pump().map_err(|e| e.to_string())?;
    let mut pacer = Pacer::new(60.0);
    let mut slot = None;
    let mut reported = Reported::default();
    let mut run = 0u64;
    let mut screenshot_taken = false;

    'fields: loop {
        for event in pump.poll_iter() {
            match event {
                Event::Quit { .. }
                | Event::KeyDown {
                    scancode: Some(Scancode::Escape),
                    ..
                } => break 'fields,
                Event::KeyDown {
                    scancode: Some(key),
                    repeat: false,
                    ..
                } if command(key, &mut session, &mut slot) => {
                    sound.clear();
                    reported.halt = false;
                }
                _ => {}
            }
        }
        let held = pump.keyboard_state();
        let state = input::controller(|key| held.is_scancode_pressed(key));
        let before = session.machine().observe_cpu().time.retired();
        match session.run_field(state) {
            CartridgeField::Field => {}
            CartridgeField::NoField if !reported.video => {
                reported.video = true;
                eprintln!("the guest VI is blank: no field started this request");
            }
            CartridgeField::NoField => {}
            CartridgeField::Halted(halt) if !reported.halt => {
                reported.halt = true;
                eprintln!("guest stopped: {halt:?} (F1 resets)");
            }
            CartridgeField::Halted(_) => {}
        }
        let elapsed = session.machine().observe_cpu().time.retired() - before;
        save.sync(&session)?;
        if let Some(batch) = session.take_audio() {
            if batch.incomplete && !reported.audio_gap {
                reported.audio_gap = true;
                eprintln!("guest audio capture was incomplete: delivering what was captured");
            }
            sound.play(audio.as_ref(), &batch)?;
        }
        if let Some((size, rgba)) = frame(&session) {
            if texture.as_ref().is_none_or(|(_, current)| *current != size) {
                let mut created = creator
                    .create_texture_streaming(PixelFormat::XRGB8888, size.0, size.1)
                    .map_err(|e| e.to_string())?;
                created.set_scale_mode(ScaleMode::Nearest);
                texture = Some((created, size));
            }
            let (target, _) = texture.as_mut().expect("created above");
            let bytes: Vec<u8> = rgba
                .iter()
                .flat_map(|&[r, g, b, _]| {
                    (u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)).to_ne_bytes()
                })
                .collect();
            target
                .update(None, &bytes, size.0 as usize * 4)
                .map_err(|e| e.to_string())?;
        }
        canvas.set_draw_color(Color::BLACK);
        canvas.clear();
        if let Some((target, _)) = &texture {
            let view = FRect::new(0.0, 0.0, VIEW.0 as f32, VIEW.1 as f32);
            canvas.copy(target, None, view).map_err(|e| e.to_string())?;
        }
        run += 1;
        let last = options.frames.is_some_and(|limit| run >= limit);
        if last && let Some(path) = &options.screenshot {
            let shot = canvas.read_pixels(None).map_err(|e| e.to_string())?;
            shot.save_bmp(path)
                .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
            screenshot_taken = true;
        }
        canvas.present();
        if last {
            break;
        }
        if !options.no_pacing {
            // Guest time, not a nominal rate: each request lasts as long as
            // the nominal ticks it retired, so PAL, NTSC and blank requests
            // all pace correctly.
            pacer.wait_for(Duration::from_secs_f64(
                elapsed as f64 / GUEST_TICKS_PER_SECOND as f64,
            ));
        }
    }
    save.sync(&session)?;
    sound.drain_if(options.frames.is_some())?;
    if options.screenshot.is_some() && !screenshot_taken {
        eprintln!("no screenshot was taken: the run ended before --frames fields");
    }
    Ok(())
}

/// A field image: its size and its RGBA8 pixels, top row first.
type Image<'a> = ((u32, u32), &'a [[u8; 4]]);

/// The renderer's image of the latest field start, if it has one.
#[cfg(feature = "rdp")]
fn frame(session: &CartridgeSession) -> Option<Image<'_>> {
    let frame = session.frame().filter(|frame| frame.width > 0)?;
    Some(((frame.width, frame.height), &frame.rgba))
}

#[cfg(not(feature = "rdp"))]
fn frame(_: &CartridgeSession) -> Option<Image<'_>> {
    None
}

/// F1 resets, keeping the committed save; F5/F7 save and load one in-memory
/// state, which includes the save board, so a load also restores its save.
/// Returns whether the guest timeline changed.
fn command(
    key: Scancode,
    session: &mut CartridgeSession,
    slot: &mut Option<CartridgeSnapshot>,
) -> bool {
    match key {
        Scancode::F1 => {
            session.reset();
            true
        }
        Scancode::F5 => {
            match session.snapshot() {
                Some(snapshot) => *slot = Some(snapshot),
                None => eprintln!("states are unavailable while the RDP renderer is attached"),
            }
            false
        }
        // The slot holds only this session's states, taken without a renderer,
        // which is never attached later.
        Scancode::F7 => match slot {
            Some(snapshot) => {
                session
                    .restore(snapshot)
                    .expect("the slot holds this session's state");
                true
            }
            None => false,
        },
        _ => false,
    }
}
