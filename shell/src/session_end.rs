//! The process-wide engine handle, used by the last-chance paths: Windows
//! session end (WM_ENDSESSION), macOS terminate (tao's LoopDestroyed from
//! applicationWillTerminate) and the GUI's own Quit. Each one closes the
//! supervisor's stdin and waits; none of them kills the supervisor.

use crate::engine::{Engine, ShutdownCause, SESSION_END_WAIT};
use std::sync::{Arc, Mutex, OnceLock};

pub type Shared = Arc<Mutex<Option<Engine>>>;

static ENGINE: OnceLock<Shared> = OnceLock::new();

/// Register the engine; returns the shared handle the caller keeps using.
pub fn install(engine: Engine) -> Shared {
    let shared = ENGINE.get_or_init(|| Arc::new(Mutex::new(None))).clone();
    *shared.lock().unwrap_or_else(|p| p.into_inner()) = Some(engine);
    shared
}

/// Session end: close the pipe and wait the short budget. Returns the exit
/// code if the supervisor finished in time, `None` if nothing was running or
/// it is still stopping. Safe to call more than once.
#[allow(dead_code)]
pub fn stop_fast(cause: ShutdownCause) -> Option<i32> {
    let shared = ENGINE.get()?;
    let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
    let engine = guard.as_mut()?;
    if let Some(code) = engine.try_exit() {
        return Some(code.unwrap_or(-1));
    }
    engine.shutdown(cause, SESSION_END_WAIT)
}
