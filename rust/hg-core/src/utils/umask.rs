use std::sync::OnceLock;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering;

/// Store the umask for the whole process since it's expensive to get.
static UMASK: OnceLock<AtomicU32> = OnceLock::new();

/// Cache the process umask.
///
/// Call this during process initialization, before spawning threads or
/// performing concurrent filesystem operations.
pub fn initialize() {
    let _ = UMASK.get_or_init(|| {
        if let Some(mask) = umask_from_proc() {
            return AtomicU32::new(mask & 0o777);
        }
        // Safety: `umask` cannot fail. Files created by other threads while
        // the umask is 0 get too permissive a mode, hence `umask_from_proc`.
        let mask = unsafe { libc::umask(0) };
        unsafe { libc::umask(mask) };
        #[allow(clippy::useless_conversion)]
        AtomicU32::new(u32::from(mask) & 0o777)
    });
}

/// Reads the umask without changing it, which only Linux (4.7 and later)
/// allows.
fn umask_from_proc() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let mask = status.lines().find_map(|line| line.strip_prefix("Umask:"))?;
    u32::from_str_radix(mask.trim(), 8).ok()
}

/// Update the cached umask. Used by the chg server, whose clients each have
/// their own umask (see `mercurial.util.setumask`).
///
/// Panics if called before `initialize`.
pub fn set_umask(mask: u32) {
    UMASK.get().unwrap().store(mask & 0o777, Ordering::Relaxed);
}

pub fn get_umask() -> u32 {
    // The original plan was to drop this `initialize` call, and thus have
    // `get_umask` safely crash if it's used without `initialize`.
    // However, that makes it awkward to write tests, since all tests that
    // exercise this function need to call `initialize` at the beginning.
    // We're sacrificing a little bit of safety for convenience here,
    initialize();
    UMASK.get().unwrap().load(Ordering::Relaxed)
}
