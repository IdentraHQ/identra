//! Drive the real extractor over real transcripts.
//!
//! The one check that catches an upstream CLI output-format change before a user does: the unit
//! tests run against a stub, so the day the CLI stops answering in the format asked for, every
//! test stays green and every user's memory quietly stops filling.
//!
//! `cargo run -p identra-core --example ingest_probe -- <project> [budget]`
fn main() {
    let mut args = std::env::args().skip(1);
    let project = std::fs::canonicalize(args.next().unwrap_or_else(|| ".".into())).unwrap();
    let budget: usize = args.next().and_then(|b| b.parse().ok()).unwrap_or(1);

    let extractor = match identra_core::extract::AgentExtractor::for_vendor("claude") {
        Ok(e) => e,
        Err(e) => return eprintln!("{e}"),
    };
    let store = identra_memory::Store::open(project.join(".identra-probe.db")).unwrap();
    let user = project.file_name().unwrap().to_string_lossy().into_owned();

    let t = std::time::Instant::now();
    match identra_core::ingest::ingest(
        &project, &store, &extractor, "claude", &user, "identra", budget,
    ) {
        Ok(run) => {
            println!(
                "read {} sessions in {:?}, {} facts, {} remaining",
                run.read,
                t.elapsed(),
                run.facts,
                run.remaining
            );
            for (id, e) in &run.failures {
                println!("  FAIL {id}: {e}");
            }
            for m in store
                .recent(&identra_memory::Filter::default(), 40)
                .unwrap()
            {
                println!("  [{}] {}", m.run_id, m.content);
            }
        }
        Err(e) => eprintln!("{e}"),
    }
}
