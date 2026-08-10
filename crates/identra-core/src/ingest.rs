//! Read past sessions into the memory store, a slice at a time.
//!
//! # Why a slice, and why no daemon
//!
//! One repository here has 202 sessions on disk. Extracting all of them is minutes of work and a
//! visible dent in the user's own agent quota, and the process doing the extracting does not own
//! its own lifetime: when Identra is spoken to over stdio, the agent CLI spawns the binary and
//! kills it when the terminal closes. A background task started there dies mid-archive with
//! nothing to show for it, and nothing anywhere looks broken.
//!
//! So sessions are the scheduler. Each run reads a bounded slice, newest first, and records what
//! it read. A developer opens agents many times a day, so the archive drains on its own within the
//! first day of use, and a closed laptop or a rate limit costs time rather than correctness. The
//! alternative — a daemon — buys speed and owes lifecycle: start-up races, orphan cleanup,
//! double-start guards, and a process quietly spending someone's quota while they are not looking.

use std::path::Path;

use identra_memory::{ExtractError, Extractor, Scope, Store};

use crate::transcripts::{self, ScanError, SessionRef};

/// The CLI whose transcripts this reads. Also the vendor gate: an extractor built for anything
/// else is refused rather than handed transcripts it should never see.
pub const SOURCE: &str = "claude";

/// What one run of [`ingest`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    /// Sessions read this time.
    pub read: usize,
    /// Facts stored this time, after dedup against everything already known.
    pub facts: usize,
    /// Sessions still waiting, after this run.
    pub remaining: usize,
    /// Sessions that failed, and how. Reported, never swallowed: an empty memory and a broken
    /// extractor look identical to a person, and only one of them means this works.
    pub failures: Vec<(String, ExtractError)>,
}

/// Read up to `budget` sessions that have not been read yet, newest first.
///
/// Newest first because the recent window is the part someone is waiting on: the sessions from
/// this week are the ones whose decisions are still live, and they are what makes the very first
/// handshake worth reading. The archive follows behind on later runs.
///
/// A failure that will not fix itself stops the run. Retrying a missing CLI or an expired login
/// once per session for two hundred sessions produces two hundred identical failures and no facts;
/// stopping at the first leaves the checkpoint clean, so the next run picks up where this one
/// stood rather than skipping what it never actually read.
pub fn ingest(
    project: &Path,
    store: &Store,
    extractor: &dyn Extractor,
    vendor: &str,
    user_id: &str,
    agent_id: &str,
    budget: usize,
) -> Result<Run, ScanError> {
    let home = std::env::var_os("HOME").ok_or(ScanError::NoHome)?;
    ingest_from(
        Path::new(&home),
        project,
        store,
        extractor,
        vendor,
        user_id,
        agent_id,
        budget,
    )
}

/// [`ingest`], against an explicit home directory.
///
/// The seam the tests use. `HOME` is process-wide, so a test that set it would race every other
/// test in the binary that reads it — and this crate has several.
#[allow(clippy::too_many_arguments)]
pub fn ingest_from(
    home: &Path,
    project: &Path,
    store: &Store,
    extractor: &dyn Extractor,
    vendor: &str,
    user_id: &str,
    agent_id: &str,
    budget: usize,
) -> Result<Run, ScanError> {
    // The vendor rule, enforced rather than documented. Handing one vendor's session content to another
    // vendor's model is a disclosure the user never agreed to and has no way to notice.
    assert_eq!(
        vendor, SOURCE,
        "refusing to extract {SOURCE} transcripts with a {vendor} extractor"
    );

    let scan = transcripts::scan_dir(&transcripts::dir_for(home, project))?;
    let done: std::collections::HashSet<String> = store
        .ingested(SOURCE)
        .map(|ids| ids.into_iter().collect())
        .unwrap_or_default();
    let pending: Vec<&SessionRef> = scan
        .sessions
        .iter()
        .filter(|s| !done.contains(&s.id))
        .collect();

    let mut run = Run {
        remaining: pending.len(),
        ..Default::default()
    };

    for session in pending.into_iter().take(budget) {
        let session = match transcripts::read(session) {
            Ok(s) => s,
            Err(e) => {
                run.failures
                    .push((session.id.clone(), ExtractError::Io(e.to_string())));
                continue;
            }
        };
        match extractor.extract(&session.text) {
            Ok(facts) => {
                let scope = Scope {
                    user_id: user_id.to_string(),
                    agent_id: agent_id.to_string(),
                    // Provenance: the session this came out of. The dedup key leaves run_id out,
                    // so a fact learned twice does not become two rows, but the first session to
                    // say it is the one on record.
                    run_id: format!("{SOURCE}/{}", session.id),
                };
                let mut stored = 0;
                for fact in &facts {
                    // Stamped with when the session happened, not when it was read. Everything
                    // downstream takes this store as newest first.
                    match store.add_at(&scope, fact, session.at) {
                        Ok(new) => stored += new.len(),
                        Err(e) => {
                            run.failures
                                .push((session.id.clone(), ExtractError::Io(e.to_string())));
                        }
                    }
                }
                let _ = store.mark_ingested(SOURCE, &session.id, facts.len(), None);
                run.read += 1;
                run.facts += stored;
                run.remaining -= 1;
            }
            Err(e) => {
                // A session whose text the model will never accept is done with, and marking it
                // keeps the run moving. A machine-level failure is not the session's fault, so it
                // is left unmarked and stops the run for someone to act on.
                match e {
                    ExtractError::BadOutput(_) | ExtractError::Refused => {
                        let _ = store.mark_ingested(SOURCE, &session.id, 0, Some(&e.to_string()));
                        run.read += 1;
                        run.remaining -= 1;
                        run.failures.push((session.id.clone(), e));
                    }
                    _ => {
                        run.failures.push((session.id.clone(), e));
                        break;
                    }
                }
            }
        }
    }
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Fixed(Vec<String>);
    impl Extractor for Fixed {
        fn extract(&self, _text: &str) -> Result<Vec<String>, ExtractError> {
            Ok(self.0.clone())
        }
    }

    struct Failing(ExtractError);
    impl Extractor for Failing {
        fn extract(&self, _text: &str) -> Result<Vec<String>, ExtractError> {
            Err(self.0.clone())
        }
    }

    /// A project directory whose transcripts live where the reader will look for them, by pointing
    /// HOME at a scratch dir. Serialised by the caller: HOME is process-wide.
    fn fixture(name: &str, sessions: &[(&str, &str)]) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("identra-ingest-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let dir = transcripts::dir_for(&root, &project);
        std::fs::create_dir_all(&dir).unwrap();
        for (id, said) in sessions {
            let line = serde_json::json!({"type": "user", "message": {"content": said}});
            std::fs::write(dir.join(format!("{id}.jsonl")), line.to_string()).unwrap();
        }
        (root, project)
    }

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    fn run(root: &Path, project: &Path, store: &Store, ex: &dyn Extractor, budget: usize) -> Run {
        ingest_from(root, project, store, ex, SOURCE, "proj", "identra", budget).unwrap()
    }

    /// The whole point of the checkpoint: an archive drains across runs and is never re-read.
    #[test]
    fn a_bounded_slice_drains_across_runs_and_never_repeats_a_session() {
        let (root, project) = fixture("drain", &[("a", "one"), ("b", "two"), ("c", "three")]);
        let store = store();
        let ex = Fixed(vec!["the build uses debug symbols".into()]);

        let first = run(&root, &project, &store, &ex, 2);
        assert_eq!(first.read, 2);
        assert_eq!(first.remaining, 1);
        // Same fact from both sessions: deduped, so one row.
        assert_eq!(first.facts, 1);

        let second = run(&root, &project, &store, &ex, 2);
        assert_eq!(second.read, 1, "only the unread session is read again");
        assert_eq!(second.remaining, 0);

        let third = run(&root, &project, &store, &ex, 2);
        assert_eq!(third.read, 0, "a drained archive costs nothing to revisit");
    }

    /// A session that yields nothing is still recorded. Otherwise every launch pays a model call
    /// to be told the same nothing.
    #[test]
    fn a_session_with_no_durable_facts_is_not_read_twice() {
        let (root, project) = fixture("empty", &[("a", "hello")]);
        let store = store();
        let ex = Fixed(vec![]);
        assert_eq!(run(&root, &project, &store, &ex, 5).read, 1);
        assert_eq!(run(&root, &project, &store, &ex, 5).read, 0);
    }

    /// A failure the machine owns stops the run and says so, rather than marking sessions read
    /// and leaving a memory that is empty for no stated reason.
    #[test]
    fn a_missing_cli_stops_the_run_without_marking_anything_read() {
        let (root, project) = fixture("absent", &[("a", "one"), ("b", "two")]);
        let store = store();
        let ex = Failing(ExtractError::Unavailable("claude".into()));

        let r = run(&root, &project, &store, &ex, 5);
        assert_eq!(r.read, 0);
        assert_eq!(r.remaining, 2, "nothing was read, so nothing is done");
        assert_eq!(r.failures.len(), 1, "one failure, not one per session");
        assert!(store.ingested(SOURCE).unwrap().is_empty());
    }

    /// A session the model will not produce facts from is the session's problem, not the machine's:
    /// mark it, count it, keep going.
    #[test]
    fn a_session_the_model_answers_badly_is_recorded_and_the_run_continues() {
        let (root, project) = fixture("badout", &[("a", "one"), ("b", "two")]);
        let store = store();
        let ex = Failing(ExtractError::BadOutput("here is a summary".into()));

        let r = run(&root, &project, &store, &ex, 5);
        assert_eq!(r.read, 2);
        assert_eq!(r.failures.len(), 2);
        let (read, facts, failed) = store.ingest_progress(SOURCE).unwrap();
        assert_eq!((read, facts, failed), (2, 0, 2));
    }

    /// End to end: the fact carries the session's date, not today's.
    #[test]
    fn facts_are_stamped_with_the_session_that_taught_them() {
        let root = std::env::temp_dir().join("identra-ingest-stamp");
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let dir = transcripts::dir_for(&root, &project);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("old.jsonl"),
            serde_json::json!({
                "type": "user",
                "timestamp": "2026-03-01T00:00:00.000Z",
                "message": {"content": "why"}
            })
            .to_string(),
        )
        .unwrap();

        let store = store();
        let ex = Fixed(vec!["retries are capped at three".into()]);
        run(&root, &project, &store, &ex, 5);

        let held = store
            .recent(&identra_memory::Filter::default(), 10)
            .unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].created_at, 1_772_323_200, "2026-03-01T00:00:00Z");
        assert_eq!(held[0].run_id, "claude/old", "provenance is the session");
    }
}
