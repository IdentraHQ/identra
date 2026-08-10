//! Write what the project has learned to a file a person can open.
//!
//! # Why a file, when the facts are already in a database
//!
//! The thing this product actually competes with is not another memory server. It is a hand-kept
//! `CLAUDE.md` — free, no install, and readable. That last property is the one that wins: a
//! developer can open it, disagree with a line, fix it, and commit it. A SQLite file with an
//! embedding column in it does none of that, and "trust me, I extracted good facts from your
//! sessions" is not a claim anybody should accept on faith about software that just read a year of
//! their terminal history.
//!
//! So the store renders itself out. What it writes is a mirror rather than a source: the database
//! stays the record, and this file is regenerated over any hand edit. That direction is deliberate
//! and it is stated in the file itself, because the alternative — treating edits as authoritative —
//! means two writers, a merge, and a memory whose contents depend on which one ran last.
//!
//! Every fact carries where it came from. That is what makes a bad one actionable: a line that is
//! wrong, or that came out of a session whose contents were not what its author thought, can be
//! traced to the session that taught it and deleted.

use std::path::{Path, PathBuf};

use identra_memory as memory;

/// Where the mirror lives. Beside the store, inside the project, so deleting the workspace takes
/// both with it.
pub fn mirror_path(project_dir: &Path) -> PathBuf {
    project_dir.join(".identra").join("MEMORY.md")
}

/// Regenerate the mirror from the store.
///
/// Best effort by design. This runs after a fact is written, and a fact that was stored is stored
/// whether or not a markdown file could be updated afterwards — a read-only checkout or a full disk
/// must not turn a successful `add_memory` into a failure.
pub fn write(project_dir: &Path) {
    let Ok(store) = memory::Store::open(crate::server::memory_path(project_dir)) else {
        return;
    };
    let user_id = project_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "workspace".into());
    let filter = memory::Filter {
        user_id: Some(user_id),
        ..Default::default()
    };
    // No cap. The connect block has one because it is spending an agent's context; a document has
    // a scrollbar. A cap here would be a quiet claim that this is everything, which is the one
    // thing a file meant for auditing must never do.
    let Ok(held) = store.recent(&filter, usize::MAX) else {
        return;
    };
    let path = mirror_path(project_dir);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, render(&held));
}

/// The document.
fn render(held: &[memory::Memory]) -> String {
    let mut out = String::from("# What this project has learned\n\n");
    out.push_str(
        "Written by Identra from `.identra/memory.db`, which is the record. Edits here are \
         overwritten the next time a fact is learned — correct a fact by deleting it through \
         Identra, not by editing this file.\n\n",
    );
    if held.is_empty() {
        out.push_str("Nothing yet.\n");
        return out;
    }
    out.push_str(&format!(
        "{} fact{}, newest first.\n\n",
        held.len(),
        if held.len() == 1 { "" } else { "s" }
    ));

    // The same collapse and the same supersession marking the connect block applies, so the file
    // and the agents are looking at one memory rather than two that disagree. A fact the agents
    // are told is out of date must not read as current here.
    let contents: Vec<String> = held.iter().map(|m| m.content.clone()).collect();
    let superseded = memory::superseded_mask(&contents);

    for (i, m) in held.iter().enumerate() {
        out.push_str(&format!("- {}\n", m.content));
        if let Some(newer) = superseded[i] {
            out.push_str(&format!(
                "  - Superseded by a later note: {}\n",
                contents[newer]
            ));
        }
        out.push_str(&format!(
            "  - <sub>{} · {}</sub>\n",
            provenance(&m.run_id),
            ymd(m.created_at)
        ));
    }
    out
}

/// Say where a fact came from in words, rather than printing an internal id at somebody.
///
/// Two shapes reach here. A fact learned from a past session carries `claude/<session id>`, which
/// is a uuid nobody can do anything with, so it is described rather than shown. A fact an agent
/// wrote deliberately carries the name that agent connected under.
fn provenance(run_id: &str) -> String {
    match run_id.split_once('/') {
        Some((source, _session)) => format!("read from a past {source} session"),
        None => format!("recorded by {run_id}"),
    }
}

/// Unix seconds as `YYYY-MM-DD`, UTC. Inverse of the civil-date arithmetic the transcript reader
/// uses, and here for the same reason: one date format, read and written in one place, is not
/// worth a dependency.
fn ymd(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", y + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(content: &str, run_id: &str, at: i64) -> memory::Memory {
        memory::Memory {
            id: 1,
            user_id: "proj".into(),
            agent_id: "workspace".into(),
            run_id: run_id.into(),
            content: content.into(),
            created_at: at,
            updated_at: at,
        }
    }

    #[test]
    fn dates_round_trip_against_known_values() {
        assert_eq!(ymd(0), "1970-01-01");
        assert_eq!(ymd(1_785_058_327), "2026-07-26");
        assert_eq!(ymd(1_772_323_200), "2026-03-01");
        // A leap day, because the arithmetic is the whole reason this function is not a one-liner.
        assert_eq!(ymd(1_709_208_000), "2024-02-29");
    }

    #[test]
    fn every_fact_says_where_it_came_from() {
        let doc = render(&[
            fact(
                "retries are capped at three",
                "claude/abc-123",
                1_785_058_327,
            ),
            fact("the API uses JWT", "orchestrator", 1_772_323_200),
        ]);
        assert!(doc.contains("- retries are capped at three"), "{doc}");
        assert!(
            doc.contains("read from a past claude session · 2026-07-26"),
            "{doc}"
        );
        assert!(
            doc.contains("recorded by orchestrator · 2026-03-01"),
            "{doc}"
        );
        // The uuid is useless to a reader and is not shown.
        assert!(!doc.contains("abc-123"), "{doc}");
    }

    /// The file and the agents must not disagree. A fact the connect block marks as out of date
    /// cannot read as current here, or the document someone opens to check the memory is the one
    /// thing that tells them it is fine.
    #[test]
    fn a_superseded_fact_is_marked_here_too() {
        let doc = render(&[
            fact("The request timeout is 60s", "a", 200),
            fact("The request timeout is 30s", "a", 100),
        ]);
        assert!(
            doc.contains("Superseded by a later note: The request timeout is 60s"),
            "{doc}"
        );
    }

    /// It says it is generated, in the file, above the facts. Somebody who edits it anyway has
    /// been told; somebody who never opens it is not misled about which file is the record.
    #[test]
    fn the_document_says_it_is_generated_before_it_says_anything_else() {
        let doc = render(&[fact("x", "a", 0)]);
        let header = doc.split("- x").next().unwrap();
        assert!(header.contains("overwritten"), "{doc}");
    }

    #[test]
    fn an_empty_store_renders_a_document_rather_than_nothing() {
        let doc = render(&[]);
        assert!(doc.contains("Nothing yet."), "{doc}");
    }
}
