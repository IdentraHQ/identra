//! Point the transcript reader at a real project and report what it found.
//!
//! `cargo run -p identra-core --example transcript_scan -- /path/to/project`
fn main() {
    let project = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let project = std::fs::canonicalize(&project).unwrap();
    let scan = match identra_core::transcripts::scan(&project) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return;
        }
    };
    println!(
        "{} sessions, {} unreadable",
        scan.sessions.len(),
        scan.unreadable.len()
    );
    let (mut bytes, mut skipped, mut empty) = (0usize, 0usize, 0usize);
    for r in &scan.sessions {
        match identra_core::transcripts::read(r) {
            Ok(s) => {
                bytes += s.text.len();
                skipped += s.skipped_lines;
                if s.text.is_empty() {
                    empty += 1;
                }
            }
            Err(e) => eprintln!("{e}"),
        }
    }
    println!(
        "dialogue kept: {bytes} bytes, {skipped} lines skipped, {empty} sessions with no dialogue"
    );
    if let Some(newest) = scan.sessions.first() {
        let s = identra_core::transcripts::read(newest).unwrap();
        println!(
            "\n--- newest session {} (at {}) ---\n{}",
            s.id,
            s.at,
            &s.text[..s.text.len().min(700)]
        );
    }
}
