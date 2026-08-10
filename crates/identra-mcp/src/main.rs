//! `identra` — the one binary an agent CLI spawns, and the one command that checks it works.
//!
//! No app, no port, no daemon. A line pasted into a terminal registers this binary with an agent
//! CLI, and from then on every session in that project opens already knowing what the project has
//! learned. `identra doctor` is the second half of that promise: without it, memory that fills and
//! memory that silently does not look exactly the same.

use std::io::Write;
use std::path::PathBuf;

const USAGE: &str = "\
identra — project memory for coding agents

USAGE
  identra serve [--project DIR]    Speak MCP over stdin/stdout. This is what an agent CLI runs.
  identra doctor [--project DIR]   Report whether memory is filling, and what is stopping it.
  identra install                  Print the line that registers identra with your agent CLI.

With no command, serve is assumed, so a client can be configured to run `identra` on its own.
--project defaults to the current directory.";

/// Print a line, and do not die because somebody piped this into `head`.
///
/// Rust ignores SIGPIPE and surfaces the closed pipe as an ordinary write error, which `println!`
/// answers by panicking — so `identra doctor | head -5` printed five lines and then a panic
/// backtrace, which is a very poor first impression for the command whose entire job is to tell
/// you calmly whether things are working. A reader that stopped reading is not an error here.
fn line(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flags: Vec<&str> = args.iter().map(String::as_str).collect();

    if flags.contains(&"--help") || flags.contains(&"-h") {
        return line(USAGE);
    }
    if flags.contains(&"--version") || flags.contains(&"-V") {
        return line(&format!("identra {}", env!("CARGO_PKG_VERSION")));
    }

    let project = match project_dir(&flags) {
        Ok(p) => p,
        Err(e) => fail(&e),
    };

    match flags.first().copied() {
        None | Some("serve") | Some("--project") => {
            if let Err(e) = identra_mcp::stdio::serve(project) {
                fail(&format!("serve: {e}"));
            }
        }
        Some("doctor") => doctor(&project),
        Some("install") => install(&project),
        Some(other) => fail(&format!("unknown command: {other}\n\n{USAGE}")),
    }
}

/// `--project DIR`, or the current directory.
///
/// The current directory is the right default because that is what an agent CLI hands its MCP
/// servers: the project the developer is actually working in.
fn project_dir(flags: &[&str]) -> Result<PathBuf, String> {
    let given = flags
        .iter()
        .position(|f| *f == "--project")
        .and_then(|i| flags.get(i + 1))
        .map(PathBuf::from);
    let dir = match given {
        Some(d) => d,
        None => std::env::current_dir().map_err(|e| format!("no current directory: {e}"))?,
    };
    dir.canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))
}

/// Say whether memory is actually filling, and if not, which of the several reasons it is.
///
/// The reason this command exists: everything else in this release fails quietly. An extractor that
/// cannot log in, a CLI that changed its output format, a project whose sessions live somewhere
/// else — all of them produce exactly the same thing a brand new project produces, which is an
/// empty block and no complaint. This is the one surface that tells the two apart.
fn doctor(project: &std::path::Path) {
    line(&format!("project   {}", project.display()));

    let source = identra_core::ingest::SOURCE;
    match identra_core::transcripts::scan(project) {
        Ok(scan) => {
            line(&format!("sessions  {} on disk", scan.sessions.len()));
            for (path, why) in scan.unreadable.iter().take(3) {
                line(&format!("          unreadable: {} ({why})", path.display()));
            }
        }
        // Ordinary, not broken: this project has never been opened in that CLI.
        Err(e) => line(&format!("sessions  {e}")),
    }

    match identra_mcp::server::open_memory(project) {
        Ok(store) => {
            let held = store
                .recent(&identra_memory::Filter::default(), 10_000)
                .map(|f| f.len())
                .unwrap_or(0);
            line(&format!("memory    {held} fact(s) held"));
            if let Ok((read, facts, failed)) = store.ingest_progress(source) {
                line(&format!(
                    "read      {read} session(s), {facts} fact(s) found, {failed} failed"
                ));
            }
        }
        Err(e) => line(&format!("memory    cannot open the store: {e}")),
    }

    match identra_core::extract::AgentExtractor::for_vendor(source) {
        Ok(_) => line(&format!("extractor {source} is installed and signed in")),
        Err(e) => line(&format!("extractor {e}")),
    }

    // The part a user cannot see for themselves, and the one that decides whether any of this is
    // worth doing. A client can connect perfectly, receive the facts, and never show them to its
    // model — and from the outside that is indistinguishable from working.
    line("clients");
    for agent in identra_core::agents::detect()
        .iter()
        .filter(|a| a.available)
    {
        let verdict = if agent.reads_connect_instructions {
            "reads what identra sends at connect"
        } else {
            "connects, but never shows its model what identra sends"
        };
        line(&format!("          {:<12} {verdict}", agent.name));
    }
}

/// Print the line that registers this binary, using this binary's own resolved path.
///
/// Its own path, not the name `identra`, because the most likely first user has just downloaded it
/// and has not put it on PATH. A line that only works after a step nobody mentioned is a line that
/// does not work.
fn install(project: &std::path::Path) {
    let me = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "identra".into());
    line(&format!(
        "claude mcp add identra -- {me} serve --project {}",
        project.display()
    ));
}

fn fail(message: &str) -> ! {
    eprintln!("identra: {message}");
    std::process::exit(1)
}
