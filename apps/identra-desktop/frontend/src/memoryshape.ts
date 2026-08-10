// The shape of what a project knows: where each fact came from, and what replaced what.
//
// This is deliberately not the canvas. The canvas drew agents as nodes and connections as edges,
// and a real user rejected it; more importantly, an edge between two agents is what a permission
// looks like in this product — `canvas.rs` treats it as the user's consent for one agent to read
// another. Drawing that shape anywhere it is not a permission teaches the wrong thing about the one
// gesture that has to stay unambiguous. So there is exactly one kind of edge here and it joins two
// facts: an older reading of something, and the later one that revised it.
//
// What it is for: a list of two hundred facts answers "what do we know" and cannot answer "what has
// this project changed its mind about", which is the question you ask before you trust a memory
// somebody else's software extracted from your history.

export type GraphFact = {
  id: number;
  content: string;
  run_id: string;
  created_at: number;
};

export type Lane = {
  /// How the source reads to a person. Sessions read out of a transcript are described rather than
  /// identified: the uuid is not something anyone can look up.
  label: string;
  /// The grouping key, kept so two facts from one session land in one lane.
  key: string;
  facts: GraphFact[];
};

export type Link = {
  /// The older reading.
  from: number;
  /// The fact that revised it.
  to: number;
};

export type Graph = {
  lanes: Lane[];
  links: Link[];
  /// Facts the graph was built from. Never a capped slice — see `buildGraph`.
  total: number;
};

/// Group `run_id` into something a person can read, matching the wording the list and the mirror
/// use so one fact does not describe itself two ways in two places.
export function sourceKey(runId: string): { key: string; label: string } {
  const slash = runId.indexOf("/");
  if (slash > 0) {
    const cli = runId.slice(0, slash);
    return { key: `past:${cli}`, label: `read from past ${cli} sessions` };
  }
  if (runId === "") return { key: "unknown", label: "source not recorded" };
  return { key: runId, label: runId };
}

/// Build the graph from every fact in the store.
///
/// `facts` must be the whole store, not the browse list. The memory list is capped at fifty and has
/// a scrollbar to admit it; a diagram has no scrollbar, so a capped one is a picture that silently
/// claims to be the whole picture. `total` is carried out so a caller can say what it drew.
///
/// `revised` is the same supersession map the panel and the connect block use, computed once by the
/// engine. Recomputing it here would let the diagram disagree with the text beside it.
export function buildGraph(
  facts: GraphFact[],
  revised: Map<number, number>,
): Graph {
  const byKey = new Map<string, Lane>();
  for (const f of facts) {
    const { key, label } = sourceKey(f.run_id);
    const lane = byKey.get(key) ?? { key, label, facts: [] };
    lane.facts.push(f);
    byKey.set(key, lane);
  }
  const known = new Set(facts.map((f) => f.id));
  const links: Link[] = [];
  for (const [from, to] of revised) {
    // A link to a fact outside the set would draw an edge to nothing. That happens when the two
    // ends were computed over different slices, which is exactly the bug the whole-store rule
    // above exists to prevent — so it is dropped rather than drawn as a dangling line.
    if (known.has(from) && known.has(to)) links.push({ from, to });
  }
  const lanes = [...byKey.values()].sort(
    (a, b) => b.facts.length - a.facts.length,
  );
  return { lanes, links, total: facts.length };
}
