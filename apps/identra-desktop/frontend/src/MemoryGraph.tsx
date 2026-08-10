// What this project has changed its mind about, and where its knowledge came from.
//
// The list beside this answers "what do we know". It cannot answer "what did we used to think", and
// that is the question somebody asks the first time software hands them two hundred facts it
// extracted from a year of their own terminal history. A revision chain is the one thing in this
// data with a shape worth drawing: everything else is a list, and a list should stay one.
//
// It draws no agent-to-agent edge, ever. In Identra an edge between two agents is a permission the
// user granted, enforced in three places in the bus, and drawing that shape where it is not a
// permission is how a person learns to read it as decoration. See `memoryshape.ts`.
import { useMemo } from "react";
import { buildGraph, type GraphFact } from "./memoryshape";

// Room for a readable stack without the panel needing its own scroll region for the diagram. Past
// this, the lane says how many more it holds rather than drawing them at one pixel each.
const PER_LANE = 8;

export default function MemoryGraph({
  facts,
  revised,
}: {
  // Every fact in the store, not the browse page. A diagram has no scrollbar to admit a cap with.
  facts: GraphFact[];
  revised: Map<number, number>;
}) {
  const graph = useMemo(() => buildGraph(facts, revised), [facts, revised]);
  const revisedIds = useMemo(
    () => new Set(graph.links.map((l) => l.from)),
    [graph.links],
  );
  const supersededBy = useMemo(
    () => new Map(graph.links.map((l) => [l.from, l.to])),
    [graph.links],
  );
  const contentOf = useMemo(
    () => new Map(facts.map((f) => [f.id, f.content])),
    [facts],
  );

  if (graph.total === 0) return null;

  return (
    <div className="identra-memgraph">
      <p className="identra-memgraph__caption">
        {/* The count is the honesty: it says what was drawn, so nobody reads the picture as the
            whole store when it is not. */}
        {graph.total} fact{graph.total === 1 ? "" : "s"} from{" "}
        {graph.lanes.length} source{graph.lanes.length === 1 ? "" : "s"}
        {revisedIds.size > 0
          ? `, ${revisedIds.size} since revised`
          : ", none revised"}
        .
      </p>
      <ul className="identra-memgraph__lanes">
        {graph.lanes.map((lane) => (
          <li key={lane.key} className="identra-memgraph__lane">
            <span className="identra-memgraph__source">{lane.label}</span>
            <span className="identra-memgraph__dots">
              {lane.facts.slice(0, PER_LANE).map((f) => (
                <span
                  key={f.id}
                  className="identra-memgraph__dot"
                  data-revised={revisedIds.has(f.id) ? true : undefined}
                  /* The whole fact on hover, and on focus, so the diagram is not a thing only a
                     mouse can read. A dot with no way to find out what it is would be decoration. */
                  tabIndex={0}
                  title={
                    revisedIds.has(f.id)
                      ? `${f.content}\n\nA later fact says: ${
                          contentOf.get(supersededBy.get(f.id) ?? -1) ??
                          "something else"
                        }`
                      : f.content
                  }
                  aria-label={
                    revisedIds.has(f.id)
                      ? `Revised later: ${f.content}`
                      : f.content
                  }
                />
              ))}
              {lane.facts.length > PER_LANE && (
                <span className="identra-memgraph__more">
                  +{lane.facts.length - PER_LANE}
                </span>
              )}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}
