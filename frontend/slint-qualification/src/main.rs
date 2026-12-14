// SPDX-License-Identifier: GPL-3.0-or-later
#![deny(unsafe_op_in_unsafe_fn)]

// Link the production session implementation. Its public boundary is currently
// a C ABI; this experiment does not pretend that service extraction is done.
use i_slint_backend_testing::ElementHandle;
use pinch64_qt as _;
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};
use std::{
    cell::RefCell,
    ffi::c_void,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

slint::include_modules!();

#[repr(C)]
struct Text {
    data: *const u8,
    size: usize,
}
impl Text {
    fn from(value: &str) -> Self {
        Self {
            data: value.as_ptr(),
            size: value.len(),
        }
    }
}
#[repr(C)]
struct Keys {
    codes: [u8; 18],
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct View {
    phase: u32,
    pending: u32,
    problem: u32,
    conflicts: u32,
    fields: u64,
    guest_ticks: u64,
    audio_batches: u64,
    short_pulls: u64,
    work_ns: u64,
    pacing_requests: u64,
    width: u32,
    height: u32,
    device_type: u32,
    vendor_id: u32,
    driver_version: u32,
    gamepad_revision: u32,
    missing_gamepads: u32,
    save_device: u32,
    frame_changed: bool,
    save_blocked: bool,
    audio_unavailable: bool,
    rgba: *const u8,
}
unsafe extern "C" {
    fn pinch_player_create(context: *mut c_void, notify: extern "C" fn(*mut c_void))
    -> *mut c_void;
    fn pinch_player_destroy(player: *mut c_void);
    fn pinch_player_open(
        player: *mut c_void,
        path: Text,
        profile: Text,
        recovery: Text,
        paused: bool,
        buffered: bool,
        card_serial: u64,
    ) -> bool;
    fn pinch_player_pause(player: *mut c_void) -> bool;
    fn pinch_player_resume(player: *mut c_void) -> bool;
    fn pinch_player_cancel_open(player: *mut c_void) -> bool;
    fn pinch_player_return(player: *mut c_void, discard: bool) -> bool;
    fn pinch_player_copy_saves(player: *mut c_void, directory: Text, end_after_copy: bool) -> bool;
    fn pinch_player_keys(player: *mut c_void, keys: u32, active: bool, focused: bool);
    fn pinch_player_memory_mib(player: *mut c_void, mib: u32);
    fn pinch_setup_load(player: *mut c_void, profile: Text) -> bool;
    fn pinch_pad_load(player: *mut c_void, profile: Text) -> bool;
    fn pinch_stick_load(player: *mut c_void, profile: Text) -> bool;
    fn pinch_keyboard_load(profile: Text, keys: *mut Keys) -> bool;
    fn qualification_poll(
        player: *mut c_void,
        service: bool,
        context: *mut c_void,
        receive: extern "C" fn(*mut c_void, *const View),
    );
}

struct Wake {
    ui: slint::Weak<QualificationWindow>,
    queued: Arc<AtomicBool>,
}
extern "C" fn notify(context: *mut c_void) {
    // SAFETY: Engine holds the Arc through destroy, which joins the worker.
    // Only shared access is permitted. Queued work owns its own clones.
    let wake = unsafe { &*(context.cast::<Wake>()) };
    if wake.queued.swap(true, Ordering::AcqRel) {
        return;
    }
    let queued = wake.queued.clone();
    let ui = wake.ui.clone();
    if slint::invoke_from_event_loop(move || {
        queued.store(false, Ordering::Release);
        if let Some(ui) = ui.upgrade() {
            ui.invoke_poll_frame();
        }
    })
    .is_err()
    {
        wake.queued.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct Observation {
    view: View,
    pixels: Option<SharedPixelBuffer<Rgba8Pixel>>,
}
extern "C" fn receive(context: *mut c_void, view: *const View) {
    // Both pointers are borrowed only during this synchronous callback. This
    // function copies pixels before the production View's lifetime ends.
    let out = unsafe { &mut *context.cast::<Observation>() };
    let view = unsafe { *view };
    out.view = view;
    if !view.rgba.is_null() && view.width > 0 && view.height > 0 {
        let bytes = (view.width as usize)
            .checked_mul(view.height as usize)
            .and_then(|n| n.checked_mul(4))
            .expect("validated renderer dimensions");
        let pixels = unsafe { std::slice::from_raw_parts(view.rgba, bytes) };
        out.pixels = Some(SharedPixelBuffer::clone_from_slice(
            pixels,
            view.width,
            view.height,
        ));
    }
    out.view.rgba = std::ptr::null();
}

#[derive(Default, PartialEq, Eq)]
enum CloseIntent {
    #[default]
    None,
    Requested,
    Returning,
}

struct Engine {
    player: *mut c_void,
    _wake: Arc<Wake>,
    profile: String,
    keys: u32,
    bindings: [u8; 18],
    focused: bool,
    view: View,
    center: [u8; 4],
    delivered: u64,
    copied_bytes: u64,
    first_frame: Option<Duration>,
    opened: Instant,
    accepted_opens: u64,
    close_refusals: u32,
    close_completed: bool,
    close_intent: CloseIntent,
}
impl Engine {
    fn new(ui: &QualificationWindow, profile: String) -> Result<Self, String> {
        let wake = Arc::new(Wake {
            ui: ui.as_weak(),
            queued: Arc::new(AtomicBool::new(false)),
        });
        let player = unsafe { pinch_player_create(Arc::as_ptr(&wake).cast_mut().cast(), notify) };
        if player.is_null() {
            return Err("Production session worker creation failed".into());
        }
        let mut bindings = Keys { codes: [0; 18] };
        unsafe {
            pinch_setup_load(player, Text::from(&profile));
            pinch_pad_load(player, Text::from(&profile));
            pinch_stick_load(player, Text::from(&profile));
            pinch_player_memory_mib(player, 4);
            pinch_keyboard_load(Text::from(&profile), &mut bindings);
        }
        Ok(Self {
            player,
            _wake: wake,
            profile,
            keys: 0,
            bindings: bindings.codes,
            focused: true,
            view: View::default(),
            center: [0; 4],
            delivered: 0,
            copied_bytes: 0,
            first_frame: None,
            opened: Instant::now(),
            accepted_opens: 0,
            close_refusals: 0,
            close_completed: false,
            close_intent: CloseIntent::None,
        })
    }
    fn open(&mut self, path: &str) -> bool {
        self.opened = Instant::now();
        self.first_frame = None;
        // Supply the same fresh card identity input as the Qt player.
        let Ok(serial) = getrandom::u64() else {
            return false;
        };
        let accepted = unsafe {
            pinch_player_open(
                self.player,
                Text::from(path),
                Text::from(&self.profile),
                Text::from(""),
                false,
                false,
                serial,
            )
        };
        self.accepted_opens += u64::from(accepted);
        accepted
    }
    fn input(&mut self) {
        unsafe {
            pinch_player_keys(
                self.player,
                self.keys,
                self.focused
                    && self.view.phase == 1
                    && self.view.pending == 0
                    && self.close_intent == CloseIntent::None,
                self.focused,
            )
        }
    }
    fn request_close(&mut self) {
        if self.close_intent == CloseIntent::None {
            self.close_intent = CloseIntent::Requested;
            self.close_completed = false;
        }
        self.keys = 0;
        self.input();
    }
    fn progress_close(&mut self) -> bool {
        // Called only after a fresh production poll. A cached Home view from
        // before an accepted Open is never permission to destroy the worker.
        if self.close_intent == CloseIntent::None {
            return false;
        }
        if self.view.pending != 0 {
            // Opening / Choosing: use the worker's existing cancellation.
            if matches!(self.view.pending, 1 | 7) {
                unsafe { pinch_player_cancel_open(self.player) };
            }
            return false;
        }
        if self.view.phase == 0 {
            self.close_intent = CloseIntent::None;
            return true;
        }
        if self.close_intent == CloseIntent::Returning {
            // The requested Return completed without Home: saving or an
            // in-flight save-device operation refused it. Preserve the live
            // session and let the user choose recovery; do not retry forever.
            self.close_intent = CloseIntent::None;
            self.close_refusals += 1;
        } else if unsafe { pinch_player_return(self.player, false) } {
            self.close_intent = CloseIntent::Returning;
        }
        false
    }
    fn poll(&mut self, ui: &QualificationWindow, service: bool) -> bool {
        let mut result = Observation::default();
        unsafe {
            qualification_poll(
                self.player,
                service,
                (&mut result as *mut Observation).cast(),
                receive,
            )
        }
        self.view = result.view;
        if let Some(pixels) = result.pixels {
            let n = ((self.view.height / 2 * self.view.width + self.view.width / 2) * 4) as usize;
            self.center.copy_from_slice(&pixels.as_bytes()[n..n + 4]);
            self.copied_bytes += pixels.as_bytes().len() as u64;
            ui.set_frame(Image::from_rgba8(pixels));
            self.delivered += 1;
            self.first_frame
                .get_or_insert_with(|| self.opened.elapsed());
        } else if self.view.phase == 0 {
            ui.set_frame(Image::default());
        }
        ui.set_phase(self.view.phase as i32);
        ui.set_busy(self.view.pending != 0);
        ui.set_save_blocked(self.view.save_blocked);
        ui.set_status(
            format!(
                "Phase {} · fields {} · pending {} · problem {} · save blocked {}",
                self.view.phase,
                self.view.fields,
                self.view.pending,
                self.view.problem,
                self.view.save_blocked
            )
            .into(),
        );
        self.input();
        self.progress_close()
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { pinch_player_destroy(self.player) };
    }
}

fn poll_window(engine: &Rc<RefCell<Engine>>, ui: &QualificationWindow, service: bool) {
    let close_ready = engine.borrow_mut().poll(ui, service);
    if close_ready {
        // Hiding can deliver focus callbacks, so release the Engine borrow
        // first. Worker destruction remains after observed Home + no pending.
        match ui.hide() {
            Ok(()) => {
                engine.borrow_mut().close_completed = true;
                let _ = slint::quit_event_loop();
            }
            Err(error) => ui.set_status(format!("Window close failed: {error}").into()),
        }
    }
}

fn semantic(ui: &QualificationWindow, label: &str) -> Result<(), String> {
    let controls = ElementHandle::find_by_accessible_label(ui, label);
    let control = controls
        .into_iter()
        .find(|c| c.accessible_enabled().unwrap_or(true))
        .ok_or_else(|| format!("missing enabled semantic action: {label}"))?;
    control.invoke_accessible_default_action();
    Ok(())
}
fn key(ui: &QualificationWindow, text: &str, down: bool) {
    use slint::platform::WindowEvent;
    ui.window().dispatch_event(if down {
        WindowEvent::KeyPressed { text: text.into() }
    } else {
        WindowEvent::KeyReleased { text: text.into() }
    });
}

struct Journey {
    stage: u8,
    started: Instant,
    stage_started: Instant,
    paused_fields: u64,
    result: Result<(), String>,
    events: Vec<serde_json::Value>,
    done: bool,
    captures: Option<PathBuf>,
    conflict: bool,
    save_path: PathBuf,
    live_save: Vec<u8>,
    foreign_save: Vec<u8>,
    initial_counter: u32,
    close_opening: bool,
    keyboard_check: Option<serde_json::Value>,
    close_opening_check: Option<serde_json::Value>,
    blocked_close_requested: bool,
    blocked_close_check: Option<serde_json::Value>,
}
impl Journey {
    fn new(captures: Option<PathBuf>, conflict: bool, close_opening: bool) -> Self {
        Self {
            stage: 0,
            started: Instant::now(),
            stage_started: Instant::now(),
            paused_fields: 0,
            result: Ok(()),
            events: vec![],
            done: false,
            captures,
            conflict,
            save_path: PathBuf::new(),
            live_save: vec![],
            foreign_save: vec![],
            initial_counter: 0,
            close_opening,
            keyboard_check: None,
            close_opening_check: None,
            blocked_close_requested: false,
            blocked_close_check: None,
        }
    }
    fn counter(profile: &str) -> Result<Option<u32>, String> {
        let directory = PathBuf::from(profile).join("saves");
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let mut paths = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "sav"));
        let Some(path) = paths.next() else {
            return Ok(None);
        };
        if paths.next().is_some() {
            return Err("journey requires a single-fixture profile".into());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if bytes.len() != 32768 {
            return Err("expected the authored 32 KiB SRAM fixture".into());
        }
        Ok(Some(u32::from_be_bytes(bytes[..4].try_into().unwrap())))
    }
    fn passed(&self) -> bool {
        self.result.is_ok()
            && self.stage
                == if self.close_opening {
                    2
                } else if self.conflict {
                    12
                } else {
                    11
                }
    }
    fn check_keyboard(
        &mut self,
        ui: &QualificationWindow,
        engine: &Rc<RefCell<Engine>>,
    ) -> Result<(), String> {
        // The expected bridge bit is fixed by production KEY_ORDER and
        // keyboard::Bindings::default(), not by this adapter's translation.
        let enter = char::from(slint::platform::Key::Return).to_string();
        key(ui, &enter, true);
        let pressed = engine.borrow().keys;
        key(ui, &enter, false);
        let released = engine.borrow().keys;
        // Portable '<' is an arrow encoding, not a bindable punctuation key.
        key(ui, "<", true);
        let punctuation = engine.borrow().keys;
        key(ui, "<", false);
        let punctuation_released = engine.borrow().keys;
        self.keyboard_check = Some(serde_json::json!({
            "route": "Slint WindowEvent through focused gameplay control",
            "expected_start_bit": 17,
            "return_pressed_mask": pressed,
            "return_released_mask": released,
            "literal_less_than_pressed_mask": punctuation,
            "literal_less_than_released_mask": punctuation_released
        }));
        if (pressed, released, punctuation, punctuation_released) != (1 << 17, 0, 0, 0) {
            return Err(format!(
                "routed keyboard boundary failed: Return press/release {pressed}/{released}, literal '<' press/release {punctuation}/{punctuation_released}; expected 131072/0 and 0/0"
            ));
        }
        Ok(())
    }
    fn capture(&self, ui: &QualificationWindow, name: &str) -> Result<(), String> {
        let Some(dir) = &self.captures else {
            return Ok(());
        };
        let pixels = ui.window().take_snapshot().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let file =
            std::fs::File::create(dir.join(format!("{name}.png"))).map_err(|e| e.to_string())?;
        let mut encoder = png::Encoder::new(file, pixels.width(), pixels.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(pixels.as_bytes())
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    fn advance(&mut self, name: &str, e: &Engine) {
        self.events.push(serde_json::json!({"operation":name,"elapsed_ms":self.started.elapsed().as_millis(),"fields":e.view.fields,"phase":e.view.phase,"pending":e.view.pending,"problem":e.view.problem,"center_rgba":e.center,"delivered_frames":e.delivered,"copied_frame_bytes":e.copied_bytes,"audio_batches":e.view.audio_batches,"audio_short_pulls":e.view.short_pulls,"guest_device_type":e.view.device_type,"guest_vendor_id":e.view.vendor_id,"guest_driver_version":e.view.driver_version,"worker_work_ns":e.view.work_ns,"worker_requests":e.view.pacing_requests,"held_key_bits":e.keys,"input_focused":e.focused,"fixture_sram_counter":Self::counter(&e.profile).ok()}));
        self.stage += 1;
        self.stage_started = Instant::now();
    }
    fn tick(
        &mut self,
        ui: &QualificationWindow,
        engine: &Rc<RefCell<Engine>>,
    ) -> Result<(), String> {
        if self.started.elapsed() > Duration::from_secs(120) {
            return Err(format!("journey timed out at stage {}", self.stage));
        }
        let (phase, pending, fields, center, problem) = {
            let e = engine.borrow();
            (
                e.view.phase,
                e.view.pending,
                e.view.fields,
                e.center,
                e.view.problem,
            )
        };
        if problem != 0 && !(self.conflict && self.stage >= 10 && problem == 6) {
            return Err(format!(
                "production session reports problem {problem} at stage {}",
                self.stage
            ));
        }
        match self.stage {
            0 => {
                // Fresh SRAM is erased (0xff), and the authored MIPS ADDIU
                // wraps the big-endian word modulo 2^32 at each increment.
                // See core diagnostic.rs mount policy and support::count_sram.
                self.initial_counter = Self::counter(&engine.borrow().profile)?.unwrap_or(u32::MAX);
                semantic(ui, "Open game")?;
                self.advance("semantic_open", &engine.borrow());
                if self.close_opening {
                    let accepted_opens = engine.borrow().accepted_opens;
                    if accepted_opens != 1 {
                        return Err("close-during-open probe needs one accepted Open".into());
                    }
                    ui.window()
                        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
                    self.close_opening_check = Some(serde_json::json!({
                        "accepted_opens": accepted_opens,
                        "visible_immediately_after_close": ui.window().is_visible(),
                        "cached_phase_before_first_poll": engine.borrow().view.phase,
                        "cached_pending_before_first_poll": engine.borrow().view.pending
                    }));
                    if !ui.window().is_visible() {
                        return Err(
                            "close hid an accepted Open before a current production observation"
                                .into(),
                        );
                    }
                }
            }
            1 if self.close_opening => (),
            1 if phase == 1 && pending == 0 && center[0] > 200 && center[1] < 50 => {
                if Self::counter(&engine.borrow().profile)?
                    != Some(self.initial_counter.wrapping_add(1))
                {
                    // A rendered field can precede publication of its ordinary
                    // save. Observe the writer's result before proceeding.
                    return Ok(());
                }
                self.check_keyboard(ui, engine)?;
                self.capture(ui, "playing")?;
                self.advance("actual_rdp_red_frame", &engine.borrow());
                key(ui, "x", true);
            }
            2 if center[1] > 200 && center[0] < 50 => {
                self.advance("ui_key_changes_guest_to_green", &engine.borrow());
                ui.window()
                    .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(false));
            }
            3 if center[0] > 200 && center[1] < 50 => {
                self.advance(
                    "window_inactive_event_releases_held_input",
                    &engine.borrow(),
                );
                ui.window()
                    .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(true));
                key(ui, "x", false);
                semantic(ui, "Pause")?;
            }
            4 if phase == 2 && pending == 0 => {
                self.paused_fields = fields;
                self.advance("semantic_pause_and_overlay", &engine.borrow());
            }
            5 if self.stage_started.elapsed() > Duration::from_millis(150) => {
                if fields != self.paused_fields {
                    return Err("guest fields advanced while paused".into());
                }
                if ElementHandle::find_by_accessible_label(ui, "Resume game")
                    .next()
                    .is_none()
                {
                    return Err("paused overlay semantic action missing".into());
                }
                self.capture(ui, "paused")?;
                ui.window().set_size(slint::PhysicalSize::new(800, 600));
                semantic(ui, "Fullscreen")?;
                self.advance("paused_stable_resize_fullscreen_request", &engine.borrow());
            }
            6 if self.stage_started.elapsed() > Duration::from_millis(100) => {
                semantic(ui, "Fullscreen")?;
                semantic(ui, "Resume game")?;
                self.advance("semantic_resume", &engine.borrow());
            }
            7 if phase == 1 && pending == 0 && fields > self.paused_fields + 2 => {
                key(ui, "c", true);
                self.advance("ui_b_button_save_increment", &engine.borrow());
            }
            8 => {
                if Self::counter(&engine.borrow().profile)?
                    != Some(self.initial_counter.wrapping_add(2))
                {
                    return Ok(());
                }
                key(ui, "c", false);
                semantic(ui, "Pause")?;
                self.advance("release_b_and_pause", &engine.borrow());
            }
            9 if phase == 2 && pending == 0 => {
                if self.conflict {
                    let profile = PathBuf::from(&engine.borrow().profile);
                    let mut saves = std::fs::read_dir(profile.join("saves"))
                        .map_err(|e| e.to_string())?
                        .filter_map(Result::ok)
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|x| x == "sav"));
                    self.save_path = saves.next().ok_or("fixture save not found")?;
                    if saves.next().is_some() {
                        return Err(
                            "conflict probe requires an isolated single-game profile".into()
                        );
                    }
                    self.live_save = std::fs::read(&self.save_path).map_err(|e| e.to_string())?;
                    if self.live_save.len() != 32768 {
                        return Err("expected the authored 32 KiB SRAM fixture".into());
                    }
                    self.foreign_save = self.live_save.clone();
                    self.foreign_save[..4].copy_from_slice(&0x42u32.to_be_bytes());
                    std::fs::write(&self.save_path, &self.foreign_save)
                        .map_err(|e| e.to_string())?;
                }
                semantic(ui, "End session")?;
                self.advance("semantic_end_session", &engine.borrow());
            }
            10 if !self.conflict && phase == 0 && pending == 0 => {
                if Self::counter(&engine.borrow().profile)?
                    != Some(self.initial_counter.wrapping_add(2))
                {
                    return Err("normal End lost the confirmed fixture SRAM counter".into());
                }
                self.advance("save_committed_home", &engine.borrow());
                self.done = true;
                slint::quit_event_loop().map_err(|e| e.to_string())?;
            }
            10 if self.conflict
                && phase == 2
                && pending == 0
                && problem == 6
                && engine.borrow().view.save_blocked =>
            {
                if std::fs::read(&self.save_path).map_err(|e| e.to_string())? != self.foreign_save {
                    return Err("failed end overwrote external save".into());
                }
                if !self.blocked_close_requested {
                    self.blocked_close_requested = true;
                    ui.window()
                        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
                    return Ok(());
                }
                if engine.borrow().close_refusals != 1 {
                    return Ok(());
                }
                if !ui.window().is_visible() {
                    return Err("blocked close hid the live session".into());
                }
                self.blocked_close_check = Some(serde_json::json!({
                    "completed_return_refusals": engine.borrow().close_refusals,
                    "window_visible": ui.window().is_visible(),
                    "phase": phase,
                    "pending": pending,
                    "save_blocked": engine.borrow().view.save_blocked
                }));
                self.capture(ui, "save-conflict")?;
                self.advance(
                    "conflicting_end_refused_and_external_preserved",
                    &engine.borrow(),
                );
                semantic(ui, "Copy saves and end")?;
            }
            11 if self.conflict && phase == 0 && pending == 0 => {
                if std::fs::read(&self.save_path).map_err(|e| e.to_string())? != self.foreign_save {
                    return Err("recovery overwrote external save".into());
                }
                let profile = PathBuf::from(&engine.borrow().profile);
                let copied = profile.join("recovered/Pinch64-copy-1");
                let recovered = std::fs::read(copied.join(self.save_path.file_name().unwrap()))
                    .map_err(|e| e.to_string())?;
                if recovered != self.live_save || !copied.join("complete.sha256").is_file() {
                    return Err(
                        "recovery copy does not contain the confirmed live progress and receipt"
                            .into(),
                    );
                }
                self.advance(
                    "live_progress_copied_and_session_ended_external_preserved",
                    &engine.borrow(),
                );
                self.done = true;
                slint::quit_event_loop().map_err(|e| e.to_string())?;
            }
            _ => (),
        }
        Ok(())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let cartridge = arg("--cartridge").ok_or("--cartridge is required")?;
    let profile = PathBuf::from(arg("--profile").ok_or("--profile is required")?);
    let report = arg("--report").map(PathBuf::from);
    let headless = args.iter().any(|a| a == "--headless");
    let conflict = args.iter().any(|a| a == "--exercise-conflict");
    let close_opening = args.iter().any(|a| a == "--exercise-close-opening");
    if close_opening && (conflict || report.is_none()) {
        return Err(
            "--exercise-close-opening requires --report and a separate non-conflict run".into(),
        );
    }
    if profile.exists() && !profile.join("qualification.profile").is_file() {
        return Err(
            "Refusing a preexisting ordinary profile; use a new experiment directory".into(),
        );
    }
    std::fs::create_dir_all(&profile)?;
    std::fs::write(
        profile.join("qualification.profile"),
        b"Pinch64 Slint qualification only\n",
    )?;
    if headless {
        slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
            i_slint_backend_testing::TestingBackendOptions {
                mock_time: false,
                threading: true,
                renderer_name: Some("software".into()),
            },
        )))?;
    }
    let ui = QualificationWindow::new()?;
    #[cfg(feature = "native-gpu")]
    if !headless {
        let result = ui.window().set_rendering_notifier(|state, api| {
            if let (
                slint::RenderingState::RenderingSetup,
                slint::GraphicsAPI::WGPU30 { device, .. },
            ) = (state, api)
            {
                eprintln!("Slint UI WGPU30: {:?}", device.adapter_info());
            }
        });
        if result.is_err() {
            eprintln!("No rendering notifier available. GPU selection unverified.");
        }
    }
    ui.set_cartridge(cartridge.into());
    let engine = Rc::new(RefCell::new(Engine::new(
        &ui,
        profile.to_string_lossy().into(),
    )?));
    {
        let engine = engine.clone();
        let weak = ui.as_weak();
        ui.on_open_game(move || {
            if let Some(ui) = weak.upgrade()
                && !engine.borrow_mut().open(&ui.get_cartridge())
            {
                ui.set_status("Open request refused".into());
            }
        });
    }
    {
        let e = engine.clone();
        ui.on_pause_game(move || {
            unsafe { pinch_player_pause(e.borrow().player) };
        });
    }
    {
        let e = engine.clone();
        ui.on_resume_game(move || {
            unsafe { pinch_player_resume(e.borrow().player) };
        });
    }
    {
        let e = engine.clone();
        ui.on_end_game(move || {
            unsafe { pinch_player_return(e.borrow().player, false) };
        });
    }
    {
        let e = engine.clone();
        ui.on_recover_game(move || {
            let e = e.borrow();
            let directory = PathBuf::from(&e.profile).join("recovered");
            if std::fs::create_dir_all(&directory).is_ok() {
                unsafe {
                    pinch_player_copy_saves(
                        e.player,
                        Text::from(&directory.to_string_lossy()),
                        true,
                    )
                };
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_fullscreen_game(move || {
            if let Some(ui) = weak.upgrade() {
                ui.window().set_fullscreen(!ui.window().is_fullscreen());
            }
        });
    }
    {
        let e = engine.clone();
        ui.on_focus_game(move |focused| {
            let mut e = e.borrow_mut();
            e.focused = focused;
            if !focused {
                e.keys = 0;
            }
            e.input();
        });
    }
    {
        let e = engine.clone();
        ui.on_game_key(move |text, down| {
            let character = text.chars().next().filter(|_| text.chars().count() == 1);
            let code = character.and_then(|c| {
                use slint::platform::Key;
                if c == char::from(Key::LeftArrow) {
                    Some(b'<')
                } else if c == char::from(Key::RightArrow) {
                    Some(b'>')
                } else if c == char::from(Key::DownArrow) {
                    Some(b'v')
                } else if c == char::from(Key::UpArrow) {
                    Some(b'^')
                } else if c == char::from(Key::Return) {
                    Some(b'\r')
                } else if c.is_ascii_alphanumeric() || c == ' ' {
                    Some(c.to_ascii_uppercase() as u8)
                } else {
                    None
                }
            });
            let mut e = e.borrow_mut();
            if let Some(i) = e.bindings.iter().position(|c| Some(*c) == code) {
                if down {
                    e.keys |= 1 << i;
                } else {
                    e.keys &= !(1 << i);
                }
                e.input();
                true
            } else {
                false
            }
        });
    }
    {
        let e = engine.clone();
        let weak = ui.as_weak();
        ui.on_poll_frame(move || {
            if let Some(ui) = weak.upgrade() {
                poll_window(&e, &ui, false);
            }
        });
    }
    let timer = Timer::default();
    {
        let e = engine.clone();
        let weak = ui.as_weak();
        timer.start(TimerMode::Repeated, Duration::from_millis(8), move || {
            if let Some(ui) = weak.upgrade() {
                poll_window(&e, &ui, true);
            }
        });
    }
    let journey = Rc::new(RefCell::new(Journey::new(
        arg("--captures").map(PathBuf::from),
        conflict,
        close_opening,
    )));
    let journey_timer = Timer::default();
    if report.is_some() {
        let e = engine.clone();
        let weak = ui.as_weak();
        let j = journey.clone();
        journey_timer.start(TimerMode::Repeated, Duration::from_millis(10), move || {
            if let Some(ui) = weak.upgrade() {
                let mut j = j.borrow_mut();
                if !j.done
                    && let Err(error) = j.tick(&ui, &e)
                {
                    j.result = Err(error);
                    j.done = true;
                    let _ = slint::quit_event_loop();
                }
            }
        });
    }
    ui.window().on_close_requested({
        let e = engine.clone();
        move || {
            e.borrow_mut().request_close();
            slint::CloseRequestResponse::KeepWindowShown
        }
    });
    ui.run()?;
    timer.stop();
    journey_timer.stop();
    if close_opening && !journey.borrow().done {
        let e = engine.borrow();
        let mut j = journey.borrow_mut();
        if e.close_completed
            && e.view.phase == 0
            && e.view.pending == 0
            && !ui.window().is_visible()
        {
            j.advance("close_opening_settled_home_before_hide", &e);
        } else {
            j.result = Err("close did not finish at observed Home with no pending work".into());
        }
        j.done = true;
    }
    if let Some(report) = report {
        let mut j = journey.borrow_mut();
        if !j.passed() && j.result.is_ok() {
            j.result = Err(format!(
                "window closed before journey completed at stage {}",
                j.stage
            ));
        }
        let summary = serde_json::json!({"format":1,"probe":"Pinch64 Slint CPU-frame qualification","slint":"1.19.1","headless":headless,"conflict_probe":conflict,"close_opening_probe":close_opening,"result":if j.passed() {"passed"} else {"failed"},"error":j.result.as_ref().err(),"events":j.events,"keyboard_boundary_check":j.keyboard_check,"close_opening_check":j.close_opening_check,"blocked_close_check":j.blocked_close_check,"ui_backend":if headless {"testing/software"} else {"native; requested renderer must be observed separately"},"scope":"actual production Rust worker and paraLLEl-RDP; synthetic UI/semantic input; no physical display or audio endpoint claim"});
        std::fs::write(report, serde_json::to_vec_pretty(&summary)?)?;
        if !j.passed() {
            return Err(format!("journey failed: {:?}", j.result).into());
        }
    }
    Ok(())
}
