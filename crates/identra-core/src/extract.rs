//! Turn a session's dialogue into durable facts, using the agent CLI the developer already has.
//!
//! # Why the user's own CLI
//!
//! Extraction is the expensive part of a memory layer, and every other way of paying for it ends
//! badly here. A hosted endpoint costs per user forever, which is the thing that stops the local
//! app from being free. A bundled model costs binary size — enough that an earlier release already
//! dropped a platform over it — and freezes quality at whatever shipped. The CLI is already
//! installed, already signed in, already paid for, and gets better on its own. Nothing is
//! downloaded and nothing leaves the machine that was not already sent there.
//!
//! # Same vendor, always
//!
//! That last clause is the whole of [`Extractor::vendor`]. Claude Code's transcripts were produced
//! by sending that text to its own vendor in the first place, so extracting them with that same
//! CLI discloses nothing new. Extracting them with a different vendor's CLI ships one company's
//! session content to another, which is a disclosure the user never agreed to and would have no
//! way to notice.
//! When the matching CLI is missing, those sessions are skipped and reported. They are never
//! quietly handed to whatever else happens to be installed.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use identra_memory::{ExtractError, Extractor};

/// How long one session gets. Generous, because a long session is a big prompt; bounded, because
/// this runs while someone is waiting for their first agent reply.
const TIMEOUT: Duration = Duration::from_secs(180);

/// What the model is told to do. Rules rather than a description, because the parse below is
/// strict and a chatty answer is rejected as [`ExtractError::BadOutput`] rather than stored.
///
/// The instructions are aimed at the one job these facts have: a future agent opening this project
/// reads them before it has read any code. So they have to be things that stay true, and things a
/// fresh reader could not work out from the repository itself.
const SYSTEM_PROMPT: &str = "\
You read one transcript of a coding session and list the durable facts about the project it \
reveals. A durable fact is a decision, a constraint, a convention, or a piece of hard-won \
knowledge that will still be true next month.

Include: choices made and the reason for them, approaches tried and rejected, conventions the \
team follows, gotchas discovered, and stated preferences about how work should be done here.

Exclude: anything specific to this one session, restatements of what the code plainly says, \
transient state like 'the build is currently failing', praise, and anything you are not confident \
the transcript actually establishes.

Write each fact as one standalone sentence that makes sense with no other context. Name the \
subject explicitly; never write 'it', 'this project', or 'the above'.

Output format, obeyed exactly:
- One fact per line, each line beginning with '- '.
- No preamble, no numbering, no headings, no closing summary.
- If the transcript establishes no durable facts, output the single word NONE.";

/// An extractor backed by a locally installed agent CLI.
pub struct AgentExtractor {
    /// The agent id from [`crate::agents`], e.g. `claude`. Also the vendor gate: an extractor is
    /// only ever handed transcripts written by this same CLI.
    vendor: &'static str,
    /// Resolved absolute path to the binary, so extraction does not depend on the child inheriting
    /// a PATH that contains the install directory.
    cmd: String,
}

impl AgentExtractor {
    /// Build an extractor for `vendor`, or say why not.
    ///
    /// The only vendor wired today is `claude`, because it is the only one whose transcripts this
    /// crate knows how to read. Adding another means adding a reader for its format first; there
    /// is deliberately no generic path that would let a reader and an extractor be mismatched.
    pub fn for_vendor(vendor: &str) -> Result<AgentExtractor, ExtractError> {
        let agent = crate::agents::detect()
            .into_iter()
            .find(|a| a.id == vendor)
            .ok_or_else(|| ExtractError::Unavailable(format!("unknown agent '{vendor}'")))?;
        if !agent.available {
            return Err(ExtractError::Unavailable(format!(
                "{} is not installed, so its sessions cannot be read",
                agent.name
            )));
        }
        if !agent.logged_in {
            return Err(ExtractError::Unauthenticated(format!(
                "run `{}` once and sign in",
                agent.id
            )));
        }
        match vendor {
            "claude" => Ok(AgentExtractor {
                vendor: "claude",
                cmd: agent.cmd,
            }),
            other => Err(ExtractError::Unavailable(format!(
                "no transcript reader for '{other}'"
            ))),
        }
    }

    /// Which CLI's transcripts this extractor is allowed to see.
    pub fn vendor(&self) -> &'static str {
        self.vendor
    }

    /// The argv for a headless, tool-free, MCP-free run.
    ///
    /// `--strict-mcp-config` with an empty config is not a tidiness flag. Without it the child
    /// loads whatever MCP servers the user has configured, which on any machine that has installed
    /// Identra includes Identra — so extraction would start a second server, and every session
    /// would pay the cost of a bus it has no use for. Empty tools for the same reason in the other
    /// direction: this call reads text and writes text, and a model that cannot touch the disk
    /// cannot be talked into touching the disk by something it read in a transcript.
    fn argv(&self) -> Vec<String> {
        [
            "-p",
            "--output-format",
            "text",
            "--strict-mcp-config",
            "--mcp-config",
            "{\"mcpServers\":{}}",
            "--allowed-tools",
            "",
            "--system-prompt",
            SYSTEM_PROMPT,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }
}

impl Extractor for AgentExtractor {
    fn extract(&self, text: &str) -> Result<Vec<String>, ExtractError> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(vec![]);
        }
        let out = run(&self.cmd, &self.argv(), text)?;
        parse(&out)
    }
}

/// Spawn the CLI, feed it `input` on stdin, and return its stdout — or the kind of failure it was.
///
/// The prompt goes over stdin rather than argv because a session's dialogue runs to tens of
/// kilobytes and the argument list has a hard limit that varies by platform. Failing at 100 KB on
/// one machine and 2 MB on another is the worst kind of bug to own.
fn run(cmd: &str, args: &[String], input: &str) -> Result<String, ExtractError> {
    let mut child = Command::new(cmd)
        .args(args)
        // Somewhere that is not the project, and this is not housekeeping.
        //
        // An agent CLI writes a transcript for every run, filed under the directory it was invoked
        // from. Extraction is a run of that CLI. Left in the project, every extraction dropped a
        // fresh session into the very corpus this reads — so the reader found its own calls, spent
        // a real model call distilling a copy of a session it had already distilled, and wrote the
        // result down a second time. The backlog grew as it was drained.
        //
        // Extraction has no tools and reads its whole input from stdin, so it has no use for the
        // project directory at all. Moving it out is the fix, and it makes the bug impossible
        // rather than merely rare.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                ExtractError::Unavailable(format!("{cmd} is not on this machine"))
            }
            _ => ExtractError::Io(e.to_string()),
        })?;

    // Written from another thread: a child that starts printing before it has read everything will
    // fill its stdout pipe and stop, while this side is still blocked writing stdin. Both wait for
    // the other and neither ever finishes.
    let mut stdin = child.stdin.take().expect("stdin was piped");
    let payload = input.to_string();
    std::thread::spawn(move || {
        let _ = stdin.write_all(payload.as_bytes());
        // Dropping closes the pipe, which is how the child knows the prompt has ended.
    });

    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ExtractError::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(ExtractError::Io(e.to_string())),
        }
    }

    let out = child
        .wait_with_output()
        .map_err(|e| ExtractError::Io(e.to_string()))?;
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        return Err(classify(&stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Read a failed run's stderr for the two things the user can actually act on.
///
/// A best effort on someone else's message text, which is why it is only ever used to pick a
/// friendlier wording for a failure that already happened — never to decide whether one did.
fn classify(stderr: &str) -> ExtractError {
    let s = stderr.to_lowercase();
    if s.contains("rate limit")
        || s.contains("429")
        || s.contains("usage limit")
        || s.contains("quota")
    {
        ExtractError::RateLimited
    } else if s.contains("not authenticated")
        || s.contains("invalid api key")
        || s.contains("please log in")
        || s.contains("/login")
    {
        ExtractError::Unauthenticated("run the CLI once and sign in".into())
    } else {
        ExtractError::Io(excerpt(stderr))
    }
}

/// Pull the facts out of a compliant answer, and refuse a non-compliant one.
///
/// Refusing matters more than parsing. A model that answers "Here is a summary of the session:"
/// followed by three paragraphs has produced something that reads fine and is not a fact, and
/// storing it puts a paragraph of narration into the opening context of every future agent. There
/// is no partial credit: either the answer is in the format asked for, or it is reported as bad
/// output and the session is skipped and counted.
fn parse(out: &str) -> Result<Vec<String>, ExtractError> {
    let out = out.trim();
    if out.is_empty() || out == "NONE" {
        return Ok(vec![]);
    }
    let facts: Vec<String> = out
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- "))
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if facts.is_empty() {
        return Err(ExtractError::BadOutput(excerpt(out)));
    }
    // A compliant answer is all bullets. A few stray lines around them is a model adding a
    // preamble it was told not to add, and the bullets themselves are still fine; a majority of
    // stray lines means it ignored the format and wrote prose that happens to contain a dash.
    let bulleted = facts.len();
    let total = out.lines().filter(|l| !l.trim().is_empty()).count();
    if bulleted * 2 < total {
        return Err(ExtractError::BadOutput(excerpt(out)));
    }
    Ok(facts)
}

fn excerpt(s: &str) -> String {
    let s = s.trim();
    let cut = s.char_indices().nth(200).map(|(i, _)| i).unwrap_or(s.len());
    s[..cut].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bullets_become_facts() {
        let out = "- The API uses JWT rather than sessions.\n- Retries are capped at three.";
        assert_eq!(
            parse(out).unwrap(),
            vec![
                "The API uses JWT rather than sessions.",
                "Retries are capped at three."
            ]
        );
    }

    #[test]
    fn none_is_an_answer_not_a_failure() {
        assert_eq!(parse("NONE").unwrap(), Vec::<String>::new());
        assert_eq!(parse("  \n").unwrap(), Vec::<String>::new());
    }

    /// The failure this parse exists to catch. It reads perfectly well and it is not a fact.
    #[test]
    fn prose_is_rejected_rather_than_stored() {
        let out = "Here is a summary of the session:\n\nThe developer worked on the build.";
        assert!(matches!(parse(out), Err(ExtractError::BadOutput(_))));
    }

    #[test]
    fn a_stray_preamble_line_does_not_lose_the_facts() {
        let out = "Facts:\n- The build uses debug symbols in CI.\n- Tests run offline.";
        assert_eq!(parse(out).unwrap().len(), 2);
    }

    /// One dash inside a paragraph is not a fact list.
    #[test]
    fn mostly_prose_with_one_bullet_is_still_prose() {
        let out = "The session covered several topics.\nThe developer was frustrated.\n\
                   - one thing was decided\nOverall it went well.\nMore narration here.";
        assert!(matches!(parse(out), Err(ExtractError::BadOutput(_))));
    }

    /// The vendor rule, as a test: an extractor built for one vendor says so, and the ingest side refuses to
    /// hand it anything else. Skipped when the CLI is absent, because that is the other half of
    /// the same rule and not a failure of it.
    #[test]
    fn an_extractor_knows_which_vendors_transcripts_it_may_read() {
        match AgentExtractor::for_vendor("claude") {
            Ok(e) => assert_eq!(e.vendor(), "claude"),
            Err(ExtractError::Unavailable(_)) | Err(ExtractError::Unauthenticated(_)) => {}
            Err(e) => panic!("unexpected: {e}"),
        }
    }

    #[test]
    fn a_vendor_with_no_transcript_reader_is_refused() {
        assert!(matches!(
            AgentExtractor::for_vendor("nonesuch"),
            Err(ExtractError::Unavailable(_))
        ));
    }
}
