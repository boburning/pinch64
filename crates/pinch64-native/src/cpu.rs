// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles whole CPU functions. The code works directly on the registers that
//! a [`Host`] lends it, and calls the host for memory accesses, CACHE
//! operations, floating point and divisions. Loads and stores that are among
//! the host's [`Hits`] need no such call. Code leaves a word that needs more
//! to the host's interpreter, before that word has any effect.

mod access;
mod emit;
mod function;
#[cfg(test)]
mod tests;

pub use access::Hits;
pub use function::{Function, most_float_clocks, reach};

use crate::{Allocation, CompileError, definition_error, host_module};
use cranelift_codegen::ir::UserFuncName;
use cranelift_frontend::FunctionBuilderContext;
use cranelift_module::{Linkage, Module};
use std::ffi::c_void;

/// Byte offsets of the parts of a [`State`] in its host.
#[derive(Debug, Eq, PartialEq)]
pub struct Layout {
    /// References.
    pub gpr: usize,
    pub hi: usize,
    pub lo: usize,
    pub fcsr: usize,
    pub fetched: usize,
    pub fpr: usize,
    pub hits: usize,
    pub ram: usize,
    pub hidden: usize,
    pub written: usize,
    /// Values.
    pub pc: usize,
    pub left: usize,
    pub stalls: usize,
    pub code_page: usize,
    pub cop1: usize,
    pub full_fpr: usize,
    pub changed: usize,
}

/// The fields of a host that compiled code uses.
pub struct State<'r, 'a> {
    pub gpr: &'r mut &'a mut [u64; 32],
    pub hi: &'r mut &'a mut u64,
    pub lo: &'r mut &'a mut u64,
    pub fcsr: &'r mut &'a mut u32,
    /// For each line of the instruction cache, the physical line that it
    /// holds, plus one.
    pub fetched: &'r mut &'a mut [u32; 512],
    pub fpr: &'r mut &'a mut [u64; 32],
    /// Where loads and stores need no call.
    pub hits: &'r mut &'a mut Hits,
    /// What such an access uses: RDRAM, its hidden bits with a byte for each
    /// halfword, and a bit for each page that was written.
    pub ram: &'r mut &'a mut [u8],
    pub hidden: &'r mut &'a mut [u8],
    pub written: &'r mut &'a mut [u64],
    /// Where to begin, and where the host goes on.
    pub pc: &'r mut u64,
    /// Time left. A function takes the time of a block before it runs it, and
    /// leaves if there is less.
    pub left: &'r mut i64,
    /// Time taken beyond one clock for each instruction.
    pub stalls: &'r mut u64,
    /// The physical page of a mapped function.
    pub code_page: &'r mut u32,
    /// Whether COP1 is usable.
    pub cop1: &'r mut bool,
    /// Whether the odd floating-point registers are registers of their own.
    pub full_fpr: &'r mut bool,
    /// Whether the host need not hear of a store that changes RDRAM.
    pub changed: &'r mut bool,
}

/// What runs compiled code. The calls return `false`, before any effect, if
/// the interpreter has to run the word. Time that a block took in advance is
/// already gone from `left`, so an access that would take more must refuse.
pub trait Host<'a>: Sized {
    /// Where the fields that [`Self::state`] returns are. Code made for one
    /// layout runs only on hosts that name the same static.
    const LAYOUT: &'static Layout;

    fn state(&mut self) -> State<'_, 'a>;

    /// The load or store with a primary opcode, at a guest address. `value`:
    /// what SB, SH, SW and SD store, the word for LWL, LWR, SWL and SWR, and
    /// for others the number of the register. The host does not hear of most
    /// accesses to lines that are among its [`Hits`].
    fn access<const OPCODE: u32>(&mut self, address: u64, value: u64) -> bool;

    /// The instruction at an address completed, and its cache line was absent.
    /// Returns whether time is left after the fill.
    fn line(&mut self, pc: u32) -> bool;

    /// A COP1 word other than a branch or an access. Its waits were taken from
    /// `left` at the most that [`most_float_clocks`] says, but not counted in
    /// `stalls`. Each frequent operation has a call of its own: `FORMAT` is
    /// then bits 25 to 21 of the word, and `FUNCTION` its low 6 bits, but 0x30
    /// for every comparison and 0 for a move, whose low bits are not checked.
    /// Any other word comes with [`ANY_FLOAT`] and 0. `pc`: its address, and one
    /// more in a delay slot.
    fn float<const FORMAT: u32, const FUNCTION: u32>(&mut self, word: u32, pc: u32) -> bool;

    /// DIV, DIVU, DDIV or DDIVU. Its waits are already taken and counted.
    fn divide(&mut self, word: u32) -> bool;

    /// MFC0 or MTC0 of Status at an address, in the same way.
    fn status(&mut self, word: u32, pc: u32) -> bool;

    /// A CACHE operation at a guest address, which takes its own waits.
    fn cache(&mut self, address: u64, operation: u32) -> bool;
}

/// Panics unless the state lies where the host's layout says. Compiled code
/// relies on it after every call into the host. With plain fields, the
/// compiler can tell that the places hold, and leaves only the lengths.
#[inline(always)]
fn check<'a, H: Host<'a>>(host: &mut H) {
    let start = std::ptr::from_ref(host).addr();
    let state = host.state();
    fn at<T>(field: &mut T, start: usize) -> usize {
        std::ptr::from_ref(field).addr().wrapping_sub(start)
    }
    let found = Layout {
        gpr: at(state.gpr, start),
        hi: at(state.hi, start),
        lo: at(state.lo, start),
        fcsr: at(state.fcsr, start),
        fetched: at(state.fetched, start),
        fpr: at(state.fpr, start),
        hits: at(state.hits, start),
        ram: at(state.ram, start),
        hidden: at(state.hidden, start),
        written: at(state.written, start),
        pc: at(state.pc, start),
        left: at(state.left, start),
        stalls: at(state.stalls, start),
        code_page: at(state.code_page, start),
        cop1: at(state.cop1, start),
        full_fpr: at(state.full_fpr, start),
        changed: at(state.changed, start),
    };
    let (ram, hidden) = (state.ram.len(), state.hidden.len());
    assert!(state.hits.fit(ram, hidden, state.written.len()));
    // Every field is then in the host, whose size bounds the offsets.
    const { assert!(size_of::<H>() < i32::MAX as usize) };
    assert!(found == *H::LAYOUT && H::LAYOUT.fits(size_of::<H>()));
}

impl Layout {
    /// Inline, as it then is a constant.
    #[inline(always)]
    const fn fits(&self, size: usize) -> bool {
        #[inline(always)]
        const fn within(offset: usize, bytes: usize, size: usize) -> bool {
            bytes <= size && offset <= size - bytes
        }
        let pointer = size_of::<usize>();
        within(self.gpr, pointer, size)
            && within(self.hi, pointer, size)
            && within(self.lo, pointer, size)
            && within(self.fcsr, pointer, size)
            && within(self.fetched, pointer, size)
            && within(self.fpr, pointer, size)
            && within(self.hits, pointer, size)
            && within(self.ram, 2 * pointer, size)
            && within(self.hidden, 2 * pointer, size)
            && within(self.written, 2 * pointer, size)
            && within(self.pc, 8, size)
            && within(self.left, 8, size)
            && within(self.stalls, 8, size)
            && within(self.code_page, 4, size)
            && within(self.cop1, 1, size)
            && within(self.full_fpr, 1, size)
            && within(self.changed, 1, size)
    }
}

type Helper = unsafe extern "C" fn(*mut c_void, u64, u64) -> u32;

/// What compiled code calls: accesses by the primary opcode from 0x20, then
/// the other calls of a [`Host`], and then [`FLOATS`].
type Helpers = [Helper; helper::FLOATS + FLOATS.len()];

/// A load or store that functions share: the host, the address and value of
/// [`Host::access`], and the table with the host's own.
type Access = unsafe extern "C" fn(*mut c_void, u64, u64, *const Helpers) -> u32;

/// The format of a COP1 word that has no call of its own.
pub const ANY_FLOAT: u32 = 32;

/// Gives a macro the formats and functions of the COP1 words that games use
/// often. Each has its own call, which then need not look at the word.
macro_rules! floats {
    ($with:ident) => {
        $with! {
            (0, 0) (1, 0) (4, 0) (5, 0)
            (16, 0) (16, 1) (16, 2) (16, 3) (16, 4) (16, 5) (16, 6) (16, 7)
            (16, 0x0d) (16, 0x21) (16, 0x24) (16, 0x30)
            (17, 0) (17, 1) (17, 2) (17, 3) (17, 4) (17, 5) (17, 6) (17, 7)
            (17, 0x0d) (17, 0x20) (17, 0x24) (17, 0x30)
            (20, 0x20) (20, 0x21)
        }
    };
}

macro_rules! names {
    ($($name:tt)*) => { [$($name),*] };
}
const FLOATS: [(u32, u32); 30] = floats!(names);

/// Places in [`Helpers`].
mod helper {
    pub const LINE: usize = 32;
    pub const FLOAT: usize = 33;
    pub const DIVIDE: usize = 34;
    pub const STATUS: usize = 35;
    pub const CACHE: usize = 36;
    pub const FLOATS: usize = 37;

    pub fn access(opcode: u32) -> usize {
        opcode as usize - 0x20
    }

    pub fn float(word: u32) -> usize {
        let function = match (word >> 21 & 31, word & 63) {
            (..16, _) => 0,
            (_, 0x30..) => 0x30,
            (_, function) => function,
        };
        let name = (word >> 21 & 31, function);
        let place = super::FLOATS.iter().position(|&float| float == name);
        place.map_or(FLOAT, |place| FLOATS + place)
    }
}

/// The host behind the pointer that compiled code passes on.
///
/// # Safety
///
/// [`Code::run`] must have given this pointer to its host to the compiled code
/// that makes the call.
#[inline(always)]
unsafe fn call<'a, H: Host<'a>>(host: *mut c_void, run: impl FnOnce(&mut H) -> bool) -> u32 {
    // SAFETY: That code uses nothing of the host until this call returns.
    let host = unsafe { &mut *host.cast::<H>() };
    let done = run(host);
    check(host);
    done.into()
}

/// [`Helpers`] for one kind of host. A panic in any of them ends the process.
struct Calls<H>(std::marker::PhantomData<H>);

impl<'a, H: Host<'a>> Calls<H> {
    const ALL: Helpers = {
        let mut all = [Self::refuse as Helper; helper::FLOATS + FLOATS.len()];
        all[0x00] = Self::access::<0x20>;
        all[0x01] = Self::access::<0x21>;
        all[0x02] = Self::access::<0x22>;
        all[0x03] = Self::access::<0x23>;
        all[0x04] = Self::access::<0x24>;
        all[0x05] = Self::access::<0x25>;
        all[0x06] = Self::access::<0x26>;
        all[0x07] = Self::access::<0x27>;
        all[0x08] = Self::access::<0x28>;
        all[0x09] = Self::access::<0x29>;
        all[0x0a] = Self::access::<0x2a>;
        all[0x0b] = Self::access::<0x2b>;
        all[0x0e] = Self::access::<0x2e>;
        all[0x11] = Self::access::<0x31>;
        all[0x15] = Self::access::<0x35>;
        all[0x17] = Self::access::<0x37>;
        all[0x19] = Self::access::<0x39>;
        all[0x1d] = Self::access::<0x3d>;
        all[0x1f] = Self::access::<0x3f>;
        all[helper::LINE] = Self::line;
        all[helper::FLOAT] = Self::float::<ANY_FLOAT, 0>;
        all[helper::DIVIDE] = Self::divide;
        all[helper::STATUS] = Self::status;
        all[helper::CACHE] = Self::cache;
        macro_rules! calls {
            ($(($format:literal, $function:literal))*) => {
                [$(Self::float::<$format, $function> as Helper),*]
            };
        }
        let floats = floats!(calls);
        let mut place = 0;
        while place < floats.len() {
            all[helper::FLOATS + place] = floats[place];
            place += 1;
        }
        all
    };

    unsafe extern "C" fn refuse(_: *mut c_void, _: u64, _: u64) -> u32 {
        0
    }

    unsafe extern "C" fn access<const OPCODE: u32>(
        host: *mut c_void,
        address: u64,
        value: u64,
    ) -> u32 {
        // SAFETY: Only compiled code calls this, with the pointer of its run.
        unsafe { call(host, |host: &mut H| host.access::<OPCODE>(address, value)) }
    }

    unsafe extern "C" fn line(host: *mut c_void, pc: u64, _: u64) -> u32 {
        // SAFETY: As above.
        unsafe { call(host, |host: &mut H| host.line(pc as u32)) }
    }

    unsafe extern "C" fn float<const FORMAT: u32, const FUNCTION: u32>(
        host: *mut c_void,
        word: u64,
        pc: u64,
    ) -> u32 {
        let run = |host: &mut H| host.float::<FORMAT, FUNCTION>(word as u32, pc as u32);
        // SAFETY: As above.
        unsafe { call(host, run) }
    }

    unsafe extern "C" fn divide(host: *mut c_void, word: u64, _: u64) -> u32 {
        // SAFETY: As above.
        unsafe { call(host, |host: &mut H| host.divide(word as u32)) }
    }

    unsafe extern "C" fn status(host: *mut c_void, word: u64, pc: u64) -> u32 {
        // SAFETY: As above.
        unsafe { call(host, |host: &mut H| host.status(word as u32, pc as u32)) }
    }

    unsafe extern "C" fn cache(host: *mut c_void, address: u64, operation: u64) -> u32 {
        // SAFETY: As above.
        unsafe { call(host, |host: &mut H| host.cache(address, operation as u32)) }
    }
}

/// `entry(host, helpers, accesses)`: run from the PC in the host's state. Returns 1 to go
/// on at the PC then in it, or 0 if the interpreter has to run the word there,
/// as it does at once if control may not enter this function at that PC.
type Entry = unsafe extern "C" fn(*mut c_void, *const Helpers, *const access::Accesses) -> u32;

/// A function whose machine code a [`Batch`] or [`Code`] holds.
pub struct Compiled {
    pub function: Function,
    /// Indices of the words where control may enter.
    pub entries: Vec<usize>,
}

/// Functions compiled together. Dropping them frees their machine code.
pub struct Batch {
    functions: Vec<Compiled>,
    bytes: usize,
    layout: &'static Layout,
    /// In the order of the functions, and owned by the allocation. Never give
    /// one out: safe code could keep it for longer.
    entries: Vec<Entry>,
    allocation: Allocation,
}

impl Batch {
    /// Bytes of machine code.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Compiled functions that can run.
pub struct Code {
    layout: &'static Layout,
    entries: Vec<Entry>,
    /// These own the entries.
    allocations: Vec<Allocation>,
    bytes: usize,
    /// What the functions call for loads and stores, and what owns it.
    accesses: access::Accesses,
    _shared: Option<Allocation>,
}

impl Code {
    pub fn new(layout: &'static Layout) -> Self {
        // The code finds the memory of a slice by the slice's first word.
        let slice = [0_u8; 3].as_slice();
        // SAFETY: It consists of a pointer and a length, in an order that is
        // checked here. Both are words without padding.
        let words = unsafe { std::mem::transmute::<&[u8], [usize; 2]>(slice) };
        assert_eq!(words, [slice.as_ptr().addr(), slice.len()]);
        // A host that refuses this code will refuse the functions too.
        let mut accesses = [access::refuse as Access; 32];
        let shared = access::compile(layout, &mut accesses).ok();
        Self {
            accesses,
            _shared: shared,
            layout,
            entries: Vec::new(),
            allocations: Vec::new(),
            bytes: 0,
        }
    }

    /// Add functions, which take the next numbers from 0. Returns what else is
    /// known of them.
    pub fn add(&mut self, batch: Batch) -> Vec<Compiled> {
        assert!(std::ptr::eq(self.layout, batch.layout));
        self.entries.extend(batch.entries);
        self.allocations.push(batch.allocation);
        self.bytes += batch.bytes;
        batch.functions
    }

    /// Free all functions.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.allocations.clear();
        self.bytes = 0;
    }

    /// Bytes of machine code.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Run a function from the PC of the host's state. Returns whether to go on
    /// at the PC then in it. If not, the interpreter has to run the word there.
    #[inline(always)]
    pub fn run<'a, H: Host<'a>>(&self, function: usize, host: &mut H) -> bool {
        let entry = self.entries[function];
        assert!(std::ptr::eq(self.layout, H::LAYOUT));
        check(host);
        let helpers = const { &Calls::<H>::ALL };
        // SAFETY: The code was made for this layout, and `check` has shown that
        // the state's fields lie there, also after each call into the host. It
        // reads the references among them again after such a call, and stays
        // within what they refer to: `check` has compared the lengths with what
        // the hits allow. `self` is borrowed, so the code stays.
        unsafe {
            entry(
                std::ptr::from_mut(host).cast(),
                helpers,
                &raw const self.accesses,
            ) != 0
        }
    }
}

/// Where control may enter such a function, as indices of its words. Empty if
/// compiled code can't run any of it.
pub fn entries(function: &Function) -> Vec<usize> {
    emit::entries(function)
}

/// Compile functions into executable memory of their own. No function may be
/// longer than 2,047 words.
pub fn compile(functions: Vec<Function>, layout: &'static Layout) -> Result<Batch, CompileError> {
    let mut allocation = host_module()?;
    let module = allocation.0.as_mut().expect("new module");
    let mut context = module.make_context();
    let mut builder = FunctionBuilderContext::new();
    let (convention, target) = (module.isa().default_call_conv(), module.target_config());
    let mut made = Vec::with_capacity(functions.len());
    let mut bytes = 0;
    for (index, function) in functions.into_iter().enumerate() {
        if function.words.is_empty() || function.words.len() > emit::MOST_WORDS {
            return Err("a function of this length".into());
        }
        context.func.name = UserFuncName::user(0, index as u32);
        emit::build(
            &function,
            layout,
            &mut context.func,
            &mut builder,
            convention,
            target,
        );
        let id = module
            .declare_function(
                &format!("cpu_{index}"),
                Linkage::Local,
                &context.func.signature,
            )
            .map_err(definition_error)?;
        module
            .define_function(id, &mut context)
            .map_err(definition_error)?;
        bytes += context
            .compiled_code()
            .expect("defined function")
            .code_buffer()
            .len();
        module.clear_context(&mut context);
        made.push((function, id));
    }
    module
        .finalize_definitions()
        .map_err(|error| CompileError::Publication(error.to_string()))?;
    let entry = |id| {
        // SAFETY: This finalized function has exactly the Entry signature in
        // the host's ABI. The batch keeps it with its allocation.
        unsafe { std::mem::transmute::<*const u8, Entry>(module.get_finalized_function(id)) }
    };
    let entries = made.iter().map(|&(_, id)| entry(id)).collect();
    let functions = made
        .into_iter()
        .map(|(function, _)| Compiled {
            entries: emit::entries(&function),
            function,
        })
        .collect();
    Ok(Batch {
        functions,
        bytes,
        layout,
        entries,
        allocation,
    })
}
