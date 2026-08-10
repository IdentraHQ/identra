import { describe, expect, test } from "bun:test";
import { buildGraph, sourceKey, type GraphFact } from "./memoryshape";

const fact = (id: number, run_id: string, content = `f${id}`): GraphFact => ({
  id,
  content,
  run_id,
  created_at: 1_000 + id,
});

describe("memory graph", () => {
  test("facts from past sessions share one lane, described not identified", () => {
    const g = buildGraph(
      [
        fact(1, "claude/aaaa-1111"),
        fact(2, "claude/bbbb-2222"),
        fact(3, "orchestrator"),
      ],
      new Map(),
    );
    const past = g.lanes.find((l) => l.key === "past:claude");
    expect(past?.facts.length).toBe(2);
    expect(past?.label).toBe("read from past claude sessions");
    // The uuid is never a label: nobody can look one up. It stays on the fact row, which is where
    // somebody actually debugging this would go looking for it.
    expect(g.lanes.map((l) => l.label + l.key).join()).not.toContain(
      "aaaa-1111",
    );
    expect(g.lanes.find((l) => l.key === "orchestrator")?.label).toBe(
      "orchestrator",
    );
  });

  test("a fact with no recorded source says so instead of vanishing", () => {
    expect(sourceKey("").label).toBe("source not recorded");
    const g = buildGraph([fact(1, "")], new Map());
    expect(g.lanes[0].facts.length).toBe(1);
  });

  // The invariant that matters. An edge between two agents is what a granted permission looks like
  // in Identra, so this diagram must never draw one — every link it emits joins two facts.
  test("every link joins two facts and never two sources", () => {
    const facts = [fact(1, "agent-a"), fact(2, "agent-b")];
    const g = buildGraph(facts, new Map([[1, 2]]));
    const ids = new Set(facts.map((f) => f.id));
    expect(g.links.length).toBe(1);
    for (const l of g.links) {
      expect(ids.has(l.from)).toBe(true);
      expect(ids.has(l.to)).toBe(true);
    }
    // And no link is keyed by a lane, which is the only way an agent-to-agent edge could appear.
    const laneKeys = new Set(g.lanes.map((l) => l.key));
    for (const l of g.links) {
      expect(laneKeys.has(String(l.from))).toBe(false);
      expect(laneKeys.has(String(l.to))).toBe(false);
    }
  });

  test("a link whose other end is outside the set is dropped, not dangled", () => {
    const g = buildGraph([fact(1, "a")], new Map([[1, 99]]));
    expect(g.links).toEqual([]);
  });

  test("total reports what was drawn, so a caller can say how much that was", () => {
    const many = Array.from({ length: 120 }, (_, i) => fact(i + 1, "a"));
    expect(buildGraph(many, new Map()).total).toBe(120);
  });
});
