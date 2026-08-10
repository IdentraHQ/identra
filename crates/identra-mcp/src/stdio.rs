//! Speak MCP over stdin and stdout, so an agent CLI can run Identra with no app and no port.
//!
//! # Why this exists at all
//!
//! The HTTP bus binds `127.0.0.1:0` — a fresh ephemeral port on every launch — and the desktop app
//! papers over that by rewriting the agent's config file with the live port each time it starts.
//! An install line someone pastes into a terminal is written once and never rewritten. Those two
//! facts cannot both hold, so the way in for someone who has not installed the app is a transport
//! with no address at all: the CLI spawns this binary, and the pipes are the connection.
//!
//! # What stdout is
//!
//! On this transport stdout *is* the protocol. The spec is explicit that a server must not write
//! anything to stdout that is not a valid protocol message, and the failure mode when it does is
//! the worst kind: the client's parser breaks on a line it did not expect, the session dies with
//! an error about JSON, and nothing points at the log line that caused it. Every diagnostic here
//! goes to stderr, which the client shows the user and never parses.
//!
//! # Who is calling
//!
//! Nobody can say. There is no header to carry a token, and one client owns this process for its
//! whole life. So the name the client offers at `initialize` is treated as a label — it goes on
//! the facts this session writes, so a person can see later which agent learned what — and never
//! as an identity. Nothing is authorized on the strength of it, which is why the tools that decide
//! anything from the caller are not offered over this transport.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::reader::Reader;
use crate::server::{dispatch, Bus, Transport};

/// Serve one client over stdin/stdout until it closes the pipe.
///
/// Returns when stdin reaches end of file, which is how the client says the session is over.
pub fn serve(project_dir: PathBuf) -> std::io::Result<()> {
    let project = project_dir.clone();
    let bus = Arc::new(Bus::headless(project_dir));
    let mut backlog: Option<Reader> = None;
    // One client, one message at a time, so a current-thread runtime is the whole of what the
    // async tool layer needs here. The multi-threaded scheduler exists for the desktop bus, where
    // several agents are genuinely in flight at once.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    // Named by the client at `initialize`. Descriptive only — see the module docs.
    let mut caller = String::from("agent");

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            // The client went away mid-read. Ordinary: someone closed the terminal.
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            // A frame this side cannot parse has no id, so there is nobody to answer. Staying
            // alive is right: one bad frame is not a reason to end a working session.
            eprintln!("identra: ignoring unparseable frame");
            continue;
        };

        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        if method == "initialize" {
            if let Some(name) = req
                .get("params")
                .and_then(|p| p.get("clientInfo"))
                .and_then(|c| c.get("name"))
                .and_then(Value::as_str)
            {
                caller = name.to_string();
            }
            // Reading starts before the handshake is answered, because the answer is the whole
            // product and a first one that says "nothing learned yet" on a machine with a year of
            // sessions on it is the defect this release exists to fix.
            //
            // A client that sends `initialize` twice does not get two readers.
            //
            // Started, and not waited for. It is tempting to hold the handshake until the first
            // fact lands so that the very first connect in a project is already useful, and it was
            // built that way first. Measured, one extraction is about thirty-five seconds however
            // much of a session it is given — the cost is the model call, not the reading — and an
            // MCP client commonly allows a server it just spawned thirty seconds to finish
            // `initialize` before killing it. So the wait could not win: it either ran out and
            // bought eighteen seconds of silence for nothing, or it succeeded by overrunning the
            // window and getting the server killed on the one connect that most needed to work.
            //
            // What it answers with instead is the truth, immediately: how much of this project's
            // history it has read and how much is left. By the second session there are facts.
            backlog.get_or_insert_with(|| Reader::start(project.clone()));
        }

        // No id means a notification, and a notification must not be answered.
        let Some(id) = req.get("id").cloned() else {
            continue;
        };

        let reply = match rt.block_on(dispatch(
            &bus,
            &caller,
            Transport::Stdio,
            method,
            req.get("params"),
        )) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };

        // One message per line, and nothing else ever written here. `to_string` on a serde value
        // cannot emit a raw newline — they are escaped inside strings — so the framing holds for
        // any fact text, including one extracted from a session full of them.
        if writeln!(stdout, "{reply}").is_err() || stdout.flush().is_err() {
            // Broken pipe: the client is gone. Exit clean rather than error.
            break;
        }
    }
    // The client is gone, so nothing is waiting on this process any more — but an extraction that
    // is already running is a call the user has been billed for, and killing it here would throw
    // the answer away and re-ask for it next session. So: start nothing new, let the one in flight
    // finish writing, then exit. Detaching instead would leave that child running with nowhere to
    // put its result, which is the orphan this avoids.
    if let Some(backlog) = backlog {
        backlog.finish();
    }
    Ok(())
}

impl Bus {
    /// A bus with no window and no terminals, for a transport that has neither.
    ///
    /// The tools that would use them are not offered over stdio, so what this leaves unusable is
    /// exactly what is already unreachable.
    pub fn headless(project_dir: PathBuf) -> Bus {
        Bus::new(
            Arc::new(identra_core::terminal::TerminalManager::new(Arc::new(
                |_, _| {},
            ))),
            Arc::new(Mutex::new(project_dir)),
            Arc::new(|_| {}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(bus: &Bus, transport: Transport, method: &str, params: Value) -> Value {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(dispatch(bus, "someone", transport, method, Some(&params)))
            .unwrap_or_else(|(code, m)| json!({"error": {"code": code, "message": m}}))
    }

    fn names(tools: &Value) -> Vec<String> {
        tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The rule stdio rests on. Every tool that decides something from `caller` — who your peers
    /// are, what a peer said, landing a peer's branch — needs an identity this transport cannot
    /// prove, so none of them are offered here.
    #[test]
    fn stdio_offers_memory_and_nothing_that_needs_to_know_who_is_calling() {
        let bus = Bus::headless(std::env::temp_dir());
        let offered = names(&call(&bus, Transport::Stdio, "tools/list", json!({})));
        assert_eq!(
            offered,
            vec!["add_memory", "list_memory", "search_memory"],
            "stdio tool list changed"
        );

        let over_http = names(&call(&bus, Transport::Http, "tools/list", json!({})));
        for gated in [
            "list_peers",
            "get_peer_context",
            "send_to_node",
            "land_work",
            "connect_nodes",
        ] {
            assert!(over_http.contains(&gated.to_string()), "{gated} left HTTP");
            assert!(!offered.contains(&gated.to_string()), "{gated} on stdio");
        }
    }

    /// Hiding a tool is not gating it. A client that names an unlisted tool anyway is refused by
    /// the same list that hid it, rather than dispatched.
    #[test]
    fn a_tool_left_off_the_stdio_list_cannot_be_called_by_naming_it() {
        let bus = Bus::headless(std::env::temp_dir());
        let refused = call(
            &bus,
            Transport::Stdio,
            "tools/call",
            json!({"name": "list_peers", "arguments": {}}),
        );
        assert_eq!(refused["error"]["code"], -32601, "{refused}");

        // And the same call over HTTP is not refused by this gate.
        let allowed = call(
            &bus,
            Transport::Http,
            "tools/call",
            json!({"name": "list_peers", "arguments": {}}),
        );
        assert!(allowed.get("error").is_none(), "{allowed}");
    }

    /// The handshake still carries what it exists to carry, on a transport with no window behind
    /// it and no token in front of it.
    #[test]
    fn initialize_over_stdio_still_returns_the_connect_instructions() {
        let bus = Bus::headless(std::env::temp_dir());
        let out = call(
            &bus,
            Transport::Stdio,
            "initialize",
            json!({"protocolVersion": "2025-06-18", "clientInfo": {"name": "claude"}}),
        );
        assert!(
            out["instructions"].as_str().is_some_and(|s| !s.is_empty()),
            "{out}"
        );
    }
}
