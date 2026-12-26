// SPDX-License-Identifier: GPL-3.0-or-later

//! Plans compiled on another thread, for a machine that takes a running game
//! back. The interpreter runs a block's words until its plan arrives, at the
//! same guest time, so only host time depends on when that is.

use super::{Exit, MAX_ENTRIES, MIN_WORDS, Plan, Span, links, sequential, span};
use pinch64_native::CompileError;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// What a plan is made from: its PC, the words, and whether it is the larger
/// vector plan. One that serves every PC has zero. A larger one is asked for
/// only once at each PC, so it keeps its own.
type Key = (u16, Box<[u32]>, bool);

/// IMEM words that direct control flow reaches, and where its blocks start.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RspProgram {
    pub words: BTreeMap<u16, u32>,
    pub starts: BTreeSet<u16>,
}

impl RspProgram {
    /// The words from `start` to where a block would end.
    fn span(&self, start: u16) -> Span {
        // BREAK stops a block where the program has no word.
        span(|pc| self.words.get(&pc).copied().unwrap_or(0x0d), start)
    }

    /// Where blocks can start and their words: those that control flow
    /// reaches, then the others. A clock window can end at any word of a
    /// block, and the next one then starts there.
    pub(super) fn spans(&self) -> [Vec<(u16, Vec<u32>)>; 2] {
        let mut seen = self.starts.clone();
        let mut open: Vec<u16> = self.starts.iter().rev().copied().collect();
        let mut spans = Vec::new();
        while let Some(start) = open.pop() {
            let Span {
                mut words,
                stop_words,
                exit,
                after,
            } = self.span(start);
            words.truncate(words.len() - stop_words);
            // A call returns to the word after its slot.
            let returns = words.iter().any(|&word| links(word)).then_some(after);
            let next = match exit {
                // Past the word that stopped it, and from that word if only
                // the length did.
                Exit::Sequential => [Some(after), Some(sequential(after))],
                Exit::Branch(target) => [Some(after), Some(target)],
                Exit::Jump(target) => [Some(target), returns],
                Exit::Register => [returns, None],
            };
            for next in next.into_iter().flatten() {
                if self.words.contains_key(&next) && seen.insert(next) {
                    open.push(next);
                }
            }
            push(&mut spans, start, words, exit);
        }
        let mut inside = Vec::new();
        for &start in self.words.keys().filter(|pc| !seen.contains(pc)) {
            let mut found = self.span(start);
            found.words.truncate(found.words.len() - found.stop_words);
            push(&mut inside, start, found.words, found.exit);
        }
        [spans, inside]
    }
}

fn push(spans: &mut Vec<(u16, Vec<u32>)>, start: u16, words: Vec<u32>, exit: Exit) {
    if matches!(exit, Exit::Sequential) && words.len() > MIN_WORDS {
        // The last word may pair with the one that stopped the block.
        spans.push((start, words[..words.len() - 1].to_vec()));
    }
    if words.len() >= MIN_WORDS {
        spans.push((start, words));
    }
}

struct Request {
    /// Where the words run.
    pc: u16,
    key: Key,
}

struct Answer {
    request: Request,
    ahead: bool,
    plan: Result<Plan, CompileError>,
}

#[derive(Default)]
struct Queue {
    /// Wanted by a block that has been reached, before any other.
    wanted: VecDeque<Request>,
    programs: VecDeque<RspProgram>,
    answers: Vec<Answer>,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    asked: Condvar,
    /// Answers sent so far.
    sent: AtomicUsize,
}

enum State {
    Wanted,
    Ready(Box<Plan>),
    Refused,
}

pub(super) enum Taken {
    Plan(Box<Plan>),
    /// It does not compile.
    Refused,
    /// It has been asked for.
    Waiting,
}

pub(super) struct Background {
    shared: Arc<Shared>,
    plans: HashMap<Key, State>,
    received: usize,
    failure: Option<String>,
}

fn work(shared: &Shared) {
    // Plans made or asked for, so that none is made ahead twice. Once it is
    // full, no more are made ahead. The last quarter is for blocks that
    // control flow reaches, which later programs have as well.
    let mut made = HashSet::new();
    let limits = [MAX_ENTRIES, MAX_ENTRIES / 4 * 3];
    let mut ahead = [VecDeque::new(), VecDeque::new()];
    let mut queue = shared.queue.lock().expect("no panic under the lock");
    loop {
        if queue.closed {
            return;
        }
        let (request, is_ahead) = if let Some(request) = queue.wanted.pop_front() {
            if made.len() < MAX_ENTRIES {
                made.insert(request.key.clone());
            }
            (request, false)
        } else if let Some(program) = queue.programs.pop_front() {
            drop(queue);
            let spans = catch_unwind(AssertUnwindSafe(|| program.spans()));
            for (at, spans) in spans.unwrap_or_default().into_iter().enumerate() {
                for (pc, words) in spans {
                    let key = key(pc, &words, false);
                    if made.len() < limits[at] && made.insert(key.clone()) {
                        ahead[at].push_back(Request { pc, key });
                    }
                }
            }
            queue = shared.queue.lock().expect("no panic under the lock");
            continue;
        } else if let Some(request) = ahead.iter_mut().find_map(VecDeque::pop_front) {
            (request, true)
        } else {
            queue = shared.asked.wait(queue).expect("no panic under the lock");
            continue;
        };
        drop(queue);
        let (_, words, promote) = &request.key;
        let compile = || match Plan::compile(request.pc, words, *promote || is_ahead) {
            // There was time for the larger plan, but this block has none.
            Err(CompileError::Code(_)) if is_ahead => Plan::compile(request.pc, words, false),
            plan => plan,
        };
        // Without this plan the interpreter goes on.
        let plan = catch_unwind(AssertUnwindSafe(compile))
            .unwrap_or_else(|_| Err(CompileError::Code("the compiler panicked".into())));
        queue = shared.queue.lock().expect("no panic under the lock");
        queue.answers.push(Answer {
            request,
            ahead: is_ahead,
            plan,
        });
        shared.sent.fetch_add(1, Ordering::Release);
    }
}

fn key(pc: u16, words: &[u32], promote: bool) -> Key {
    let linked = words.iter().any(|&word| links(word));
    (
        if linked || promote { pc } else { 0 },
        words.into(),
        promote,
    )
}

impl Background {
    pub(super) fn start() -> std::io::Result<Self> {
        let shared = Arc::<Shared>::default();
        let theirs = shared.clone();
        std::thread::Builder::new()
            .name("rsp-blocks".into())
            .spawn(move || work(&theirs))?;
        Ok(Self {
            shared,
            plans: HashMap::new(),
            received: 0,
            failure: None,
        })
    }

    pub(super) fn ask(&mut self, pc: u16, words: &[u32], promote: bool) {
        let key = key(pc, words, promote);
        if let Entry::Vacant(entry) = self.plans.entry(key) {
            let key = entry.key().clone();
            entry.insert(State::Wanted);
            let mut queue = self.shared.queue.lock().expect("no panic under the lock");
            queue.wanted.push_back(Request { pc, key });
            drop(queue);
            self.shared.asked.notify_one();
        }
    }

    /// Compile what `program` holds when no block waits.
    pub(super) fn expect(&self, program: RspProgram) {
        let mut queue = self.shared.queue.lock().expect("no panic under the lock");
        queue.programs.push_back(program);
        drop(queue);
        self.shared.asked.notify_one();
    }

    /// Take the plan for `words`, or ask for it.
    pub(super) fn take(&mut self, pc: u16, words: &[u32]) -> Taken {
        let key = key(pc, words, false);
        match self.plans.get(&key) {
            Some(State::Refused) => return Taken::Refused,
            Some(State::Ready(_)) => {
                if let Some(State::Ready(plan)) = self.plans.remove(&key) {
                    return Taken::Plan(plan);
                }
            }
            None => self.ask(pc, words, false),
            Some(State::Wanted) => {}
        }
        Taken::Waiting
    }

    #[inline]
    pub(super) fn has_answers(&self) -> bool {
        self.shared.sent.load(Ordering::Acquire) != self.received
    }

    pub(super) fn received(&self) -> usize {
        self.received
    }

    #[cfg(test)]
    pub(super) fn waits(&self) -> bool {
        self.plans
            .values()
            .any(|state| matches!(state, State::Wanted))
    }

    pub(super) fn failure(&self) -> Option<String> {
        self.failure.clone()
    }

    /// Keep the plans that have arrived. Returns the larger vector plans,
    /// with the PC and words that each is for.
    pub(super) fn receive(&mut self) -> Vec<(u16, Box<[u32]>, Plan)> {
        let mut queue = self.shared.queue.lock().expect("no panic under the lock");
        let answers = std::mem::take(&mut queue.answers);
        self.received = self.shared.sent.load(Ordering::Relaxed);
        drop(queue);
        let mut promoted = Vec::new();
        for Answer {
            request,
            ahead,
            plan,
        } in answers
        {
            // Forgotten, or answered before.
            if self.plans.remove(&request.key).is_none() && !ahead {
                continue;
            }
            let state = match plan {
                Ok(plan) if request.key.2 => {
                    promoted.push((request.pc, request.key.1, plan));
                    continue;
                }
                Ok(plan) => State::Ready(Box::new(plan)),
                Err(CompileError::Code(_)) => State::Refused,
                Err(CompileError::Publication(reason)) => {
                    self.failure.get_or_insert(reason);
                    State::Refused
                }
            };
            self.plans.insert(request.key, state);
        }
        promoted
    }

    /// Drop every plan and request.
    pub(super) fn forget(&mut self) {
        self.plans.clear();
        let mut queue = self.shared.queue.lock().expect("no panic under the lock");
        queue.wanted.clear();
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.closed = true;
        }
        self.shared.asked.notify_one();
    }
}
