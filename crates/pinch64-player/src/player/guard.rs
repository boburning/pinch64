// SPDX-License-Identifier: GPL-3.0-or-later

//! Research only, `PINCH64_HYBRID_GUARD=1`: a game that the research runtime
//! runs wrongly goes back a few seconds and on from there on the ordinary
//! machine. A second session checks short stretches on its own thread. The
//! constants are those of the test on #4.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use pinch64_core::ControllerState;
use pinch64_core::SharedRam;
use pinch64_core::flat::{self, Audit};
use pinch64_host::Halt;
use pinch64_sdl::gamepad::PORTS;

use super::*;

/// Fields between two checks, and how many of them one runs again.
const EVERY: u64 = 300;
const CHECKED: u64 = 12;
/// A check ends early after this much CPU time.
const CHECK_US: u64 = 3_000_000;
/// Fields between two kept states, and how many are kept.
const SPACING: u64 = 60;
const KEPT: usize = 31;
/// How far to go back, then further if the game stands still again.
const BACK: [u64; 3] = [300, 900, 1740];
/// A way back never loses more play than this, 35 seconds. A standstill is not
/// play.
const LONGEST: u64 = 35 * 60;
/// A game that draws nothing for this long stands still.
const STILL: u64 = 300;
/// The second session looks into one before that, and again then if it found
/// nothing. For each: the fields without drawing, how many of the last ones
/// count, and in how many of those a graphics task on the ordinary machine
/// shows that the runtime is at fault.
const LOOKS: [(u64, u64, u64); 2] = [(120, 90, 15), (STILL, 120, 20)];
/// How long after a way back the game may go further back. It does if it
/// crashes, or if it stands still where the ordinary machine draws from further
/// back. Otherwise the game pauses there by itself.
const WATCH: u64 = 1200;
/// The most that one field counts for a standstill, so that a single hold-up
/// of the host is not taken for one.
const LONG: Duration = Duration::from_secs(2);

pub(super) type Ports = [Option<ControllerState>; PORTS];

#[derive(Clone)]
pub(super) struct Kept {
    field: u64,
    /// The machine that ran the game there.
    ordinary: bool,
    /// Without its RDRAM, which shares what did not change with the others.
    state: Arc<State>,
    ram: SharedRam,
}

impl Kept {
    fn whole(&self) -> State {
        let mut state = (*self.state).clone();
        state.snapshot.fill(&self.ram);
        state
    }
}

pub(super) enum Job {
    /// Run these fields again on the runtime and check all that it does.
    Check { kept: Kept, ports: Vec<Ports> },
    /// The game has drawn nothing since `drew`. Look whether the ordinary
    /// machine draws there, from one of these states, the latest first.
    Retrace {
        drew: u64,
        look: usize,
        from: Vec<(Kept, Vec<Ports>)>,
    },
}

pub(super) enum Found {
    /// A check from this field on.
    Checked(u64, Audit),
    /// The state from which the ordinary machine did draw.
    Retraced(u64, Option<Kept>),
    /// The second session did not take the state from this field.
    Refused(u64),
}

/// Each with the play that it is about, see [`Guard::play`].
pub(super) type Ask = (u64, Job);
pub(super) type Answer = (u64, Found);

/// The way back that the game is on.
struct Way {
    /// The field that all distances count from, and the latest one tried.
    base: u64,
    tried: usize,
    /// When the game was entered.
    at: u64,
}

pub(super) struct Guard {
    jobs: Sender<Ask>,
    found: Receiver<Answer>,
    waiting: bool,
    /// Counts the times that play went somewhere else, so that a late answer
    /// is not mistaken for one about this play.
    play: u64,
    field: u64,
    kept: VecDeque<Kept>,
    /// The input of the latest fields.
    ports: VecDeque<Ports>,
    ordinary: bool,
    tasks: u64,
    /// The last field with a graphics task.
    drew: u64,
    /// Whether the runtime has run since the ordinary machine last drew, and
    /// so can be what stopped the game.
    ran: bool,
    /// When this field began, and the time that those since `drew` took.
    began: Instant,
    busy: Duration,
    /// The last standstill that was looked into, and how often.
    looked: (u64, usize),
    /// The standstill in which the ordinary machine drew, and from where.
    suspect: Option<(u64, Kept)>,
    /// The runtime was at fault in this session.
    barred: bool,
    way: Option<Way>,
    /// Ends what the second session is at.
    stop: Arc<AtomicBool>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Guard {
    pub(super) fn from_environment(session: &CartridgeSession) -> Option<Self> {
        std::env::var_os("PINCH64_HYBRID_GUARD").filter(|value| value == "1")?;
        let twin = session.twin();
        let (guard, wanted, answer) = Self::new();
        let stop = guard.stop.clone();
        std::thread::Builder::new()
            .name("guard".into())
            .spawn(move || match twin() {
                Ok(twin) => check(twin, &wanted, &answer, &stop),
                Err(error) => report_error!("no second session: {error:?}"),
            })
            .ok()?;
        Some(guard)
    }

    /// With the ends for the thread that checks.
    pub(super) fn new() -> (Self, Receiver<Ask>, Sender<Answer>) {
        let (jobs, wanted) = mpsc::channel();
        let (answer, found) = mpsc::channel();
        let guard = Self {
            jobs,
            found,
            waiting: false,
            play: 0,
            field: 0,
            kept: VecDeque::new(),
            ports: VecDeque::new(),
            ordinary: true,
            tasks: pinch64_hybrid::graphics_tasks(),
            drew: 0,
            ran: false,
            began: Instant::now(),
            busy: Duration::ZERO,
            looked: (0, 0),
            suspect: None,
            barred: false,
            way: None,
            stop: Arc::default(),
        };
        (guard, wanted, answer)
    }

    /// For how many fields the game has drawn nothing. A runtime at fault can
    /// need seconds for one, so then as many as there was time for.
    fn still(&self) -> u64 {
        let fields = self.field - self.drew;
        let time = (self.busy.as_secs_f64() * 60.0) as u64;
        if time > 5 * fields { time } else { fields }
    }

    /// The input from `field` on, `count` fields of it. The latest one stands
    /// for those still to come.
    fn input(&self, field: u64, count: u64) -> Option<Vec<Ports>> {
        let first = self.field - self.ports.len() as u64;
        let from = field.checked_sub(first)? as usize;
        let latest = *self.ports.back()?;
        let known = self.ports.iter().skip(from).copied();
        Some(
            known
                .chain(std::iter::repeat(latest))
                .take(count as usize)
                .collect(),
        )
    }

    fn ask(&mut self, job: Job) {
        self.waiting = self.jobs.send((self.play, job)).is_ok();
    }

    /// The latest kept state at least `back` fields before `base`.
    fn before(&self, base: u64, back: u64) -> Option<usize> {
        let at = base.checked_sub(back)?;
        self.kept.iter().rposition(|kept| kept.field <= at)
    }

    /// Ask for a check of the stretch that has just ended, or look into a
    /// standstill.
    fn next_job(&mut self) {
        if self.waiting || self.barred && self.way.is_none() {
            return;
        }
        let drew = self.drew;
        let still = self.still();
        if self.looked.0 != drew {
            self.looked = (drew, 0);
        }
        let look = LOOKS.iter().rposition(|(fields, ..)| still >= *fields);
        if let Some(look) = look
            && (self.ran || self.way.is_some())
            && self.looked.1 <= look
            && self.suspect.is_none()
        {
            self.looked.1 = look + 1;
            let until = drew + LOOKS[look].0;
            // Too little time for more than the first one before the last look.
            let distances = if look == 0 { 1 } else { BACK.len() };
            // After a way back only what is further back can tell more.
            let (base, tried) = self
                .way
                .as_ref()
                .map_or((drew, 0), |way| (way.base, way.tried + 1));
            let mut from = Vec::new();
            for &back in BACK.iter().skip(tried).take(distances) {
                if let Some(at) = self.before(base, back)
                    && let kept = &self.kept[at]
                    && let Some(ports) = self.input(kept.field, until - kept.field)
                {
                    from.push((kept.clone(), ports));
                }
            }
            if !from.is_empty() {
                self.ask(Job::Retrace { drew, look, from });
            }
        } else if !self.barred
            && still < SPACING
            && self.field % EVERY == CHECKED
            && let Some(kept) = self.kept.back()
            && kept.field == self.field - CHECKED
            && !kept.ordinary
            && let Some(ports) = self.input(kept.field, CHECKED)
        {
            let kept = kept.clone();
            self.ask(Job::Check { kept, ports });
        }
    }
}

#[cfg(test)]
impl Guard {
    /// The next field, and whether the runtime is barred.
    pub(super) fn seen(&self) -> (u64, bool) {
        (self.field, self.barred)
    }

    /// The game last drew at this field, on the ordinary machine. The runtime
    /// has run since or not, and now the ordinary machine is on again.
    pub(super) fn set_drew(&mut self, drew: u64, ran: bool) {
        (self.drew, self.ran, self.ordinary) = (drew, ran, true);
    }

    /// The state from this field, which is then no longer kept.
    pub(super) fn take_kept(&mut self, field: u64) -> Option<Kept> {
        let at = self.kept.iter().position(|kept| kept.field == field)?;
        self.kept.remove(at)
    }
}

impl Active {
    /// Play goes on somewhere else. What the runtime did wrong is not
    /// forgotten.
    pub(super) fn forget_kept(&mut self) {
        if let Some(guard) = &mut self.guard {
            guard.play += 1;
            guard.kept.clear();
            guard.ports.clear();
            guard.way = None;
            guard.looked = (0, 0);
            guard.suspect = None;
            guard.tasks = pinch64_hybrid::graphics_tasks();
            guard.drew = guard.field;
            guard.ran = false;
            guard.busy = Duration::ZERO;
        }
    }

    pub(super) fn before_field(&mut self, ports: Ports) {
        let Some(guard) = &self.guard else { return };
        let ordinary = self.measure.ordinary(&mut self.session, guard.barred);
        // On the ordinary machine for good, only a new way back needs a state.
        let needed = !guard.barred || guard.way.is_some();
        let state = (needed && guard.field.is_multiple_of(SPACING))
            .then(|| {
                let last = guard.kept.back().map(|kept| kept.ram.clone());
                self.session.thin_snapshot(&last.unwrap_or_default())
            })
            .flatten()
            .map(|(snapshot, ram)| (self.point_of(snapshot), ram));
        let guard = self.guard.as_mut().expect("looked at above");
        guard.ordinary = ordinary;
        if !needed {
            guard.kept.clear();
        }
        if let Some((state, ram)) = state {
            if guard.kept.len() == KEPT {
                guard.kept.pop_front();
            }
            guard.kept.push_back(Kept {
                field: guard.field,
                ordinary,
                state: Arc::new(state),
                ram,
            });
        }
        // A standstill is looked into from as far back as the oldest state.
        if guard.ports.len() as u64 == (KEPT as u64 + 1) * SPACING + STILL + WATCH {
            guard.ports.pop_front();
        }
        guard.ports.push_back(ports);
        guard.began = Instant::now();
    }

    pub(super) fn after_field(
        &mut self,
        outcome: CartridgeField,
        exchange: &Exchange,
    ) -> CartridgeField {
        let Some(guard) = &mut self.guard else {
            return outcome;
        };
        let tasks = pinch64_hybrid::graphics_tasks();
        if tasks != guard.tasks {
            guard.tasks = tasks;
            guard.drew = guard.field;
            guard.ran = false;
            guard.busy = Duration::ZERO;
        } else {
            guard.busy += guard.began.elapsed().min(LONG);
        }
        guard.ran |= !guard.ordinary;
        guard.field += 1;
        let still = guard.still() >= STILL;
        if let CartridgeField::Halted(halt) = &outcome {
            if matches!(halt, Halt::Render(_)) {
                return outcome;
            }
            let base = guard.drew;
            let further = guard.way.as_ref().map(|way| (way.base, way.tried + 1));
            let (base, first) = further.unwrap_or((base, 0));
            // The ordinary machine can also stop at what the runtime left it.
            if (!guard.ran && further.is_none()) || !self.go_back(base, first, None, exchange) {
                return outcome;
            }
            return CartridgeField::NoField;
        }
        guard.way.take_if(|way| guard.drew >= way.at + WATCH);
        if let Ok((play, found)) = guard.found.try_recv() {
            guard.waiting = false;
            let now = play == guard.play;
            match found {
                Found::Checked(field, audit) if audit.differences != 0 => {
                    eprintln!("guard: a check at field {field} found {audit:?}");
                    guard.barred = true;
                    if now && self.go_back(field, 0, None, exchange) {
                        return CartridgeField::NoField;
                    }
                }
                Found::Checked(field, audit) => eprintln!(
                    "guard: checked field {field}, {} CPU instructions, {} RSP words",
                    audit.cpu_instructions, audit.rsp_words
                ),
                Found::Retraced(drew, None) => {
                    eprintln!("guard: the ordinary machine also pauses at field {drew}");
                }
                Found::Retraced(drew, Some(kept)) => {
                    guard.suspect = now.then_some((drew, kept));
                }
                Found::Refused(field) => {
                    // The player has fitted something else. Start over with that.
                    eprintln!("guard: field {field} could not be checked");
                    if let Some(mut new) = Guard::from_environment(&self.session) {
                        new.barred = guard.barred;
                        *guard = new;
                    }
                }
            }
        }
        if let Some(guard) = &mut self.guard
            && let Some((drew, kept)) = guard.suspect.take_if(|(drew, _)| {
                guard.drew != *drew || still
            })
            // A game that has drawn since does not stand still.
            && guard.drew == drew
        {
            eprintln!("guard: the runtime stopped the game at field {drew}");
            let base = guard.way.as_ref().map_or(drew, |way| way.base);
            let tried = BACK
                .iter()
                .position(|&back| kept.field + back + SPACING > base)
                .unwrap_or(BACK.len() - 1);
            if self.go_back(base, tried, Some(kept), exchange) {
                return CartridgeField::NoField;
            }
        }
        if let Some(guard) = &mut self.guard {
            guard.next_job();
        }
        outcome
    }

    /// Go back to `found`, or by the first of these distances from `base` that
    /// can be entered, and on from there on the ordinary machine. A state from
    /// before the game last saved is refused, as it is for a rewind. Then the
    /// first one after it has to do. False if there is none.
    fn go_back(
        &mut self,
        base: u64,
        first: usize,
        found: Option<Kept>,
        exchange: &Exchange,
    ) -> bool {
        let Some(guard) = &mut self.guard else {
            return false;
        };
        guard.barred = true;
        let now = guard.field;
        let played = if found.is_some() { guard.drew } else { now };
        // What the game came back to does not draw either.
        let until = if found.is_some() && guard.way.is_some() {
            guard.drew
        } else {
            now
        };
        let wanted = if let Some(found) = &found {
            // It may be too long ago to be among the kept ones still.
            let after = guard.kept.partition_point(|kept| kept.field <= found.field);
            Some((first, after))
        } else {
            BACK.iter()
                .enumerate()
                .skip(first)
                .find_map(|(tried, &back)| Some((tried, guard.before(base, back)?)))
        };
        let Some((tried, wanted)) = wanted else {
            eprintln!("guard: field {now}, no state to go back to");
            return false;
        };
        let after = guard.kept.range(wanted..);
        let after: Vec<Kept> = after.filter(|kept| kept.field < until).cloned().collect();
        let chosen = found.into_iter().chain(after).find(|kept| {
            !self.save_blocked
                && kept.field + LONGEST >= played
                && self.refusal(&kept.state).is_none()
        });
        let Some(kept) = chosen else {
            eprintln!("guard: field {now}, every state is from before a save");
            return false;
        };
        if let Err(refused) = self.go_to(&kept.whole()) {
            eprintln!(
                "guard: field {now}, state {} refused: {refused:?}",
                kept.field
            );
            return false;
        }
        eprintln!("guard: went back from field {now} to {}", kept.field);
        self.rewind.clear();
        self.seen = None;
        self.mixer.clear(&exchange.audio);
        self.pacer = Pacer::new(60.0);
        self.repaying = false;
        let guard = self.guard.as_mut().expect("looked at above");
        guard.play += 1;
        let undone = (now - kept.field) as usize;
        guard
            .ports
            .truncate(guard.ports.len().saturating_sub(undone));
        guard.kept.retain(|other| other.field < kept.field);
        guard.field = kept.field;
        guard.tasks = pinch64_hybrid::graphics_tasks();
        guard.drew = kept.field;
        guard.ran = false;
        guard.busy = Duration::ZERO;
        guard.suspect = None;
        guard.way = Some(Way {
            base,
            tried,
            at: kept.field,
        });
        true
    }
}

fn check(
    mut twin: CartridgeSession,
    jobs: &Receiver<Ask>,
    found: &Sender<Answer>,
    stop: &AtomicBool,
) {
    pinch64_hybrid::stay_behind();
    // The guest sees most of what the renderer draws only when it reads it.
    flat::HIDE_DRAWS.set(true);
    if !twin.draw_nothing() {
        return report_error!("the second session has a renderer");
    }
    while let Ok((play, job)) = jobs.recv() {
        let answer = match job {
            Job::Check { kept, .. } if !enter(&mut twin, &kept, false) => {
                Found::Refused(kept.field)
            }
            Job::Check { kept, ports } => {
                let start = crate::measure::thread_cpu_us();
                flat::start_audit();
                for ports in ports {
                    if !run(&mut twin, ports, stop)
                        || crate::measure::thread_cpu_us() - start >= CHECK_US
                    {
                        break;
                    }
                }
                Found::Checked(kept.field, flat::end_audit())
            }
            Job::Retrace { drew, look, from } => {
                let (fields, ends, enough) = LOOKS[look];
                let mut refused = false;
                let mut draws = |kept: &Kept, ports: &[Ports]| {
                    if !enter(&mut twin, kept, true) {
                        refused = true;
                        return false;
                    }
                    let mut drawn = 0;
                    for (field, &ports) in (kept.field..).zip(ports) {
                        let before = pinch64_hybrid::graphics_tasks();
                        if !run(&mut twin, ports, stop) {
                            return false;
                        }
                        if field >= drew + fields - ends
                            && pinch64_hybrid::graphics_tasks() != before
                        {
                            drawn += 1;
                            if drawn == enough {
                                return true;
                            }
                        }
                    }
                    false
                };
                let state = from.iter().find(|(kept, ports)| draws(kept, ports));
                let state = state.map(|(kept, _)| kept.clone());
                if refused {
                    Found::Refused(drew)
                } else {
                    Found::Retraced(drew, state)
                }
            }
        };
        if found.send((play, answer)).is_err() {
            return;
        }
    }
}

fn enter(twin: &mut CartridgeSession, kept: &Kept, ordinary: bool) -> bool {
    let state = kept.whole();
    twin.set_cheats(state.cheats);
    let entered = twin.restore_owned(state.snapshot);
    if let Err(error) = &entered {
        report_error!("second session: {error}");
    }
    twin.hold_flat(ordinary);
    entered.is_ok()
}

/// Whether the game can go on after this field.
fn run(twin: &mut CartridgeSession, ports: Ports, stop: &AtomicBool) -> bool {
    twin.apply_cheats();
    let outcome = twin.run_field_with_ports(ports);
    drop(twin.take_audio());
    !matches!(outcome, CartridgeField::Halted(_)) && !stop.load(Ordering::Relaxed)
}
