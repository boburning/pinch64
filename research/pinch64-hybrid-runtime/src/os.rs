// SPDX-License-Identifier: GPL-3.0-or-later

//! What the runtime asks of the operating system: how much CPU time its work
//! took, threads that stay behind and compiled libraries.

pub(crate) use imp::*;

#[cfg(unix)]
mod imp {
    use std::ffi::{CStr, CString, c_void};
    use std::path::Path;

    /// CPU time of this thread in ns.
    pub(crate) fn thread_cpu_ns() -> i64 {
        clock_ns(libc::CLOCK_THREAD_CPUTIME_ID)
    }

    /// CPU time of this process in ns.
    pub(crate) fn process_cpu_ns() -> i64 {
        clock_ns(libc::CLOCK_PROCESS_CPUTIME_ID)
    }

    /// The time of a clock that only goes forward, in ns.
    pub(crate) fn elapsed_ns() -> i64 {
        clock_ns(libc::CLOCK_MONOTONIC)
    }

    fn clock_ns(clock: libc::clockid_t) -> i64 {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: the call fills the struct it is given.
        let result = unsafe { libc::clock_gettime(clock, &raw mut time) };
        assert_eq!(result, 0, "the clock can be read");
        time.tv_sec * 1_000_000_000 + time.tv_nsec
    }

    /// CPU time of the finished compiler processes in ns.
    pub(crate) fn children_cpu_ns() -> u64 {
        // SAFETY: `getrusage` fills the zeroed struct it is given.
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            libc::getrusage(libc::RUSAGE_CHILDREN, &raw mut usage);
            usage
        };
        let ns =
            |time: libc::timeval| time.tv_sec as u64 * 1_000_000_000 + time.tv_usec as u64 * 1000;
        ns(usage.ru_utime) + ns(usage.ru_stime)
    }

    /// Let this thread run only when nothing else wants its CPU.
    pub(crate) fn stay_behind() {
        // SAFETY: changes only the calling thread's own scheduling, and a
        // refusal leaves it as it is.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as _, 19) };
    }

    /// A library that stays loaded for the life of the process.
    pub(crate) struct Library(*mut c_void);

    impl Library {
        /// Load a library that this runtime compiled from its own source.
        pub(crate) fn open(path: &Path) -> Option<Self> {
            let path = CString::new(path.to_str()?).ok()?;
            // SAFETY: loading this runtime's own code runs no initializers.
            let library = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            (!library.is_null()).then_some(Self(library))
        }

        pub(crate) fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
            // SAFETY: the library is open and stays so.
            let symbol = unsafe { libc::dlsym(self.0, name.as_ptr()) };
            (!symbol.is_null()).then_some(symbol)
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::{CStr, c_void};
    use std::path::Path;
    use std::sync::LazyLock;
    use std::time::Instant;

    use windows_sys::Win32::Foundation::{FILETIME, HANDLE};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, GetProcessTimes, GetThreadTimes, SetThreadPriority,
        THREAD_PRIORITY_LOWEST,
    };

    type Times = unsafe extern "system" fn(
        HANDLE,
        *mut FILETIME,
        *mut FILETIME,
        *mut FILETIME,
        *mut FILETIME,
    ) -> i32;

    /// CPU time of this thread in ns. Windows adds whole timer ticks, so a
    /// single short reading says little.
    pub(crate) fn thread_cpu_ns() -> i64 {
        // SAFETY: the pseudo handle is always valid.
        cpu_ns(GetThreadTimes, unsafe { GetCurrentThread() })
    }

    /// CPU time of this process in ns.
    pub(crate) fn process_cpu_ns() -> i64 {
        // SAFETY: the pseudo handle is always valid.
        cpu_ns(GetProcessTimes, unsafe { GetCurrentProcess() })
    }

    /// The time of a clock that only goes forward, in ns.
    pub(crate) fn elapsed_ns() -> i64 {
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        START.elapsed().as_nanos() as i64
    }

    fn cpu_ns(times: Times, of: HANDLE) -> i64 {
        let [mut created, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the call fills the four structs it is given.
        let read = unsafe {
            times(
                of,
                &raw mut created,
                &raw mut ended,
                &raw mut kernel,
                &raw mut user,
            )
        };
        assert_ne!(read, 0, "the CPU time can be read");
        // In units of 100 ns.
        let ns = |time: FILETIME| {
            ((i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime)) * 100
        };
        ns(kernel) + ns(user)
    }

    /// Not known here. Only the compiler processes that this platform doesn't
    /// use would add to it.
    pub(crate) fn children_cpu_ns() -> u64 {
        0
    }

    /// Let this thread run mostly when nothing else wants its CPU.
    pub(crate) fn stay_behind() {
        // SAFETY: changes only the calling thread's own scheduling, and a
        // refusal leaves it as it is.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
    }

    /// Never loaded: the generated C source is for Unix, so here only code
    /// from Cranelift runs, and the interpreters where there is none.
    pub(crate) enum Library {}

    impl Library {
        pub(crate) fn open(_: &Path) -> Option<Self> {
            None
        }

        pub(crate) fn symbol(&self, _: &CStr) -> Option<*mut c_void> {
            match *self {}
        }
    }
}
