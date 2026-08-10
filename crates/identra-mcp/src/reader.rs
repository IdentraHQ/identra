//! Read a project's past agent sessions into its memory, in the background, a slice at a time.
//!
//! Both ways into Identra need this and neither owns it. The CLI is spawned per session and dies
//! with it; the app runs for as long as its window is open and switches between workspaces. What
//! they share is the shape of the work: extraction is slow, it costs the user's own agent quota,
//! and it must never be the thing standing between someone and their first reply.
//!
//! So it is a rate rather than a job. Each caller starts a reader, the reader takes a bounded slice
//! newest-first, and every session it finishes is checkpointed in the store. Stopping early costs
//! nothing — the next start picks up exactly where this one left off — which is what lets both
//! callers stop it whenever their own lifetime says to, without either of them having to know how
//! much is left.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How many past sessions one live session reads in the background.
///
/// A slice, not the archive. Extraction is a real call to the user's own agent and costs tens of
/// seconds each, so this is a rate rather than a target: a developer opens agents many times a day
/// and the backlog drains within the first day of use. Nothing is lost by stopping early — the
/// checkpoint means the next session picks up exactly where this one stopped.
pub const DRAIN_PER_SESSION: usize = 8;

/// How long a caller that is exiting waits for the extraction already under way.
///
/// One extraction's worth, and that is the whole calculation. A read costs about thirty-five
/// seconds; sessions are only the scheduler here because each one is expected to contribute one.
/// Set this below the cost of a read and short sessions contribute nothing — somebody who asks
/// their agent a quick question and closes the tab aborts the same extraction every time, and a
/// two-hundred-session backlog never moves while looking, from the outside, exactly like one that
/// is draining. That was measured, not imagined: at twenty seconds the store stayed empty across
/// repeated runs.
///
/// Bounded rather than an open `join`, because the extraction timeout is three minutes and a CLI
/// that outlives its terminal by that much is its own bug. Past the grace the process exits and
/// leaves the child, which does not stay orphaned for long: it writes its answer to a pipe with no
/// reader and takes SIGPIPE for it. One read is lost, the checkpoint never claimed it, and the
/// next session picks that session up again.
const EXIT_GRACE: Duration = Duration::from_secs(60);

/// The background reader, and the handle that stops it.
pub struct Reader {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
    /// Closed by the reader thread as it ends, so a caller can wait for it with a deadline.
    /// `JoinHandle::join` has no timeout, and busy-polling `is_finished` to fake one burns a core
    /// during the exact seconds someone is waiting to get their terminal back.
    done: std::sync::mpsc::Receiver<()>,
}

impl Reader {
    pub fn start(project: PathBuf) -> Reader {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (signal, done) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            // Dropped as the thread unwinds however it leaves, so the receiver wakes on every exit
            // path rather than only on the tidy one.
            let _signal = signal;
            // Named rather than swallowed. A reader that quietly does nothing leaves a memory
            // that is empty for no stated reason, which is the one failure this whole release is
            // about telling apart from a project that is simply new.
            let store = match crate::server::open_memory(&project) {
                Ok(s) => s,
                Err(e) => return eprintln!("identra: cannot open memory: {e}"),
            };
            // One session per pass, so the stop flag is checked between extractions rather than
            // once for the whole slice.
            for _ in 0..DRAIN_PER_SESSION {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                match read_sessions(&project, &store, 1) {
                    Some(run) if run.read > 0 && run.remaining > 0 => continue,
                    // Nothing read, or nothing left: either way there is no more work to do here.
                    _ => break,
                }
            }
        });
        Reader { stop, thread, done }
    }

    /// Stop taking new sessions, without waiting.
    ///
    /// For a caller that outlives the reader and cannot block — a window switching workspaces has
    /// a person watching it, and eighteen seconds of frozen UI to tidy up a background task is a
    /// worse bug than the one it tidies. The thread ends after the extraction it is inside of.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Stop, and wait for the extraction already in flight to finish writing.
    ///
    /// For a caller that is exiting. An extraction under way is a call the user has been billed
    /// for; killing the process would throw the answer away and ask for it again next session,
    /// and detaching would leave the child running with nowhere to put its result.
    pub fn finish(self) {
        self.stop.store(true, Ordering::Relaxed);
        // `RecvTimeoutError` either way: the thread finished and dropped its sender, or the grace
        // ran out. Nothing to tell apart — both mean stop waiting.
        let _ = self.done.recv_timeout(EXIT_GRACE);
        // Only joined once it has actually signalled, so this cannot reintroduce the unbounded
        // wait it was added to remove.
        if self.thread.is_finished() {
            let _ = self.thread.join();
        }
    }
}

pub fn read_sessions(
    project: &std::path::Path,
    store: &identra_memory::Store,
    budget: usize,
) -> Option<identra_core::ingest::Run> {
    let extractor =
        match identra_core::extract::AgentExtractor::for_vendor(identra_core::ingest::SOURCE) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("identra: {e}");
                return None;
            }
        };
    let user_id = project
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "workspace".into());
    match identra_core::ingest::ingest(
        project,
        store,
        &extractor,
        identra_core::ingest::SOURCE,
        &user_id,
        crate::server::MEMORY_AGENT,
        budget,
    ) {
        Ok(run) => {
            eprintln!(
                "identra: read {} past session(s), {} new fact(s), {} still to read",
                run.read, run.facts, run.remaining
            );
            for (id, e) in &run.failures {
                eprintln!("identra: session {id}: {e}");
            }
            if run.facts > 0 {
                crate::mirror::write(project);
            }
            Some(run)
        }
        Err(e) => {
            eprintln!("identra: {e}");
            None
        }
    }
}
