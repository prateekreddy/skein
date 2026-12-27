// Which group a box's state belongs to.
export const GROUPS = [
  { key: "error", label: "error", match: s => s === "error" },
  { key: "attn", label: "needs you", match: s => ["needs-input", "needs-decision", "blocked", "not-started"].includes(s) },
  { key: "waiting", label: "finished", match: s => s === "waiting" },
  { key: "working", label: "working", match: s => ["working", "running", "live", "compacting", "agent-starting"].includes(s) },
  { key: "ended", label: "ended", match: s => s === "ended" },
  { key: "idle", label: "idle", match: s => s === "idle" },
  { key: "stale", label: "stopped", match: s => s === "stale" },
  { key: "unknown", label: "unknown", match: s => s === "unknown" },
];

// `stale` is a box known to be stopped, and nothing else is (SKEIN-2095), and "stopped" is its word
// wherever it is read (SKEIN-2149). An unrecognised state falls
// to the last group rather than to nothing: a box whose state this page has never heard of is one it
// cannot tell about.
export const groupOf = s => (GROUPS.find(g => g.match(s)) || GROUPS[GROUPS.length - 1]).key;

// One word per thing a person can tell apart. The state that waits on a person is "needs you"
// wherever it is read — the pill, the section, a notification — and never "decision" on one and
// "needs-input" (the wire's word) on another (SKEIN-1298). `live` and `running` are both a box at work, and the
// board counts them as "working" — so the pill says so too, rather than ACTIVE on one row and
// WORKING on the next for the same state (SKEIN-1298). `compacting` keeps its own word: it is a
// working box that will not answer for a while, which is worth knowing. `waiting` is a box that has
// finished and waits for its next word, which the rail and the Inbox call finished.
const LABELS = {
  "needs-input": "needs you", "needs-decision": "needs you", blocked: "needs you",
  live: "working", running: "working", waiting: "finished", stale: "stopped", failed: "failed to start",
  "agent-starting": "starting", "not-started": "not started", "not-reporting": "not reporting",
};
export const labelOf = s => (Object.hasOwn(LABELS, s) ? LABELS[s] : s);
