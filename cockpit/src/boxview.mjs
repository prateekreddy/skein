// A box's view at /next (SKEIN-1593): its header line, its tabs, the paths its Files tab walks, and
// its settings with when each one takes effect.
//
// Plan 1.7 and the agreed screens 2 (a box) and 12 (a box's settings). Leaf functions only, like
// every module here: `groupOf`, `labelOf` and `railDot` are the caller's to pass, so the header and
// the rail read a state with one definition of it.

// The tabs, in the drawn order. Session and Diff from the current cockpit are not carried over.
export const BOX_PANES = [
  { key: "agent", label: "Agent" },
  { key: "shell", label: "Shell" },
  { key: "files", label: "Files" },
  { key: "transcript", label: "Transcript" },
  { key: "rules", label: "Rules" },
];

// A remembered tab that is still a tab, else the Agent.
export function boxPane(saved) {
  return BOX_PANES.some(p => p.key === saved) ? saved : "agent";
}

// How long ago an RFC 3339 moment was, in the board's words; "" for no moment or a bad one.
function boxSince(iso, now) {
  const t = Date.parse(iso || "");
  if (Number.isNaN(t)) return "";
  const s = Math.max(0, Math.floor((now - t) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  if (s < 86400) return `${Math.floor(s / 3600)} h`;
  return `${Math.floor(s / 86400)} d`;
}

// What the board says of a box in one of the states the engine gives that the rail's groups do not
// know (`starting`, `failed`, `compacting`, `not-reporting`, SKEIN-1629), or null for any other
// state. One definition, read by the box's header, the rail and the Fleet page alike, so the three
// never disagree, and none of them folds one of these into "stale" (which reads as a stopped box).
//
// `box` is an `/api/boxes` row: `state`, and for these states `failure` (why the last start failed),
// `start` (`{ step, doing, number, of, what_to_do? }`: where a start is, or where a failed one
// stopped and what to do; null before the first step) and `engine_seen` (when the box's engine last
// beat). `now` is milliseconds since the epoch. Each answer is
//   word    the state in words;           tone    its colour ("work" | "attn" | "dim");
//   detail  the line under the header;    step    where the start is or stopped, "" when unknown;
//   todo    a failed start's what to do;  note    the rail's few words;
//   doing   the Fleet page's "Doing now"; group   where the Fleet page sorts it.
export function boxEngineState(box, now) {
  const state = (box && box.state) || "";
  const st = box && box.start && typeof box.start === "object" && box.start.number > 0 ? box.start : null;
  const at = st ? `step ${st.number} of ${st.of}` : "";
  if (state === "starting") {
    const step = st ? `Step ${st.number} of ${st.of}: ${st.doing || st.step}` : "";
    return {
      word: "starting", tone: "work", detail: "", step, todo: "",
      note: at || "starting", doing: step || "Starting", group: "working",
    };
  }
  if (state === "failed") {
    const why = String((box && box.failure) || "").trim();
    return {
      word: "failed to start", tone: "attn",
      detail: why || "skein kept no reason. Its Shell tab, or restarting it, will say more.",
      step: st ? `Stopped at step ${st.number} of ${st.of}: ${st.doing || st.step}` : "",
      todo: String((st && st.what_to_do) || "").trim(),
      note: "failed", doing: why || "Failed to start", group: "error",
    };
  }
  if (state === "compacting") {
    return {
      word: "compacting", tone: "work",
      detail: "Its conversation is being summarised. It answers again when that is done.",
      step: "", todo: "", note: "compacting", doing: "", group: "working",
    };
  }
  if (state === "not-reporting") {
    const quiet = boxSince(box && box.engine_seen, now);
    return {
      word: "not reporting", tone: "dim",
      detail: quiet
        ? `Its agent last reported ${quiet} ago. The box is up, but skein cannot tell what it is doing.`
        : "Its agent has not reported. The box is up, but skein cannot tell what it is doing.",
      step: "", todo: "",
      note: quiet ? `quiet ${quiet}` : "not reporting",
      doing: quiet ? `Its agent last reported ${quiet} ago` : "Its agent has not reported",
      group: "idle",
    };
  }
  return null;
}

// The header's state: the dot, the word, its colour (`tone`), a line under it when the word alone
// does not say what to do, and for a start the step it is on or stopped at (`step`) and, for a
// failed one, what to do (`todo`). The engine's states are `boxEngineState`'s; every other state is
// the rail's word and dot.
export function boxHeadState(box, now, { groupOf, labelOf, railDot }) {
  const state = (box && box.state) || "";
  const dot = railDot(state, groupOf);
  const e = boxEngineState(box, now);
  if (e) return { dot, word: e.word, tone: e.tone, detail: e.detail, step: e.step, todo: e.todo };
  return { dot, word: labelOf(state), tone: dot === "wait" || dot === "attn" ? "wait" : "", detail: "", step: "", todo: "" };
}

// ---------- Files: the whole box, from its `/` ----------

// The breadcrumb for a path under the box's `/`: the root first, then each directory.
export function filesCrumbs(path) {
  const out = [{ label: "/", path: "" }];
  let at = "";
  for (const part of String(path || "").split("/").filter(Boolean)) {
    at = at ? `${at}/${part}` : part;
    out.push({ label: part, path: at });
  }
  return out;
}

// A child of a directory, as a path under `/`.
export function filesJoin(dir, name) {
  return dir ? `${dir}/${name}` : name;
}

// The directory a file is in.
export function filesDir(path) {
  const i = String(path || "").lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

// The places a whole-box listing names (`places` on `/files?scope=box`), as shortcuts: the
// checkout first, since it is where the work is, then HOME. A place the box did not name, or one
// that is the root itself, is left out, and one named twice is listed once.
export function filesPlaces(places) {
  const out = [];
  if (!places) return out;
  for (const [label, path] of [["Checkout", places.checkout], ["Home", places.home]]) {
    const p = String(path || "").replace(/^\/+|\/+$/g, "");
    if (p && !out.some(o => o.path === p)) out.push({ label, path: p });
  }
  return out;
}

// How a file is shown: an image inline, markdown rendered, anything else as text.
export function fileKind(path) {
  const ext = (String(path || "").split("/").pop().split(".").slice(1).pop() || "").toLowerCase();
  if (["png", "jpg", "jpeg", "gif", "webp"].includes(ext)) return "image";
  if (ext === "md" || ext === "markdown") return "markdown";
  return "text";
}

// A path relative to a markdown file's directory, resolved under `/` (`..` climbs, `.` stays). A
// link that climbs past the root stops at it.
export function filesResolve(base, href) {
  const out = [];
  for (const s of `${base ? `${base}/` : ""}${href}`.split("/")) {
    if (s === "" || s === ".") continue;
    if (s === "..") out.pop(); else out.push(s);
  }
  return out.join("/");
}

// ---------- Settings, each saying when it takes effect (screen 12) ----------

// When each setting is read, which is the whole of what "applies now" or "at the next start"
// means. From the code that reads each one:
//   * disk: measured against at every check (`fleet::box_disk_limit`), so at once;
//   * GitHub access: the credential is placed as the box comes up (`gitgate::set_box_scope`);
//   * commit as: written into the box's HOME at every start (`fleet::start`'s `identity_script`);
//   * workshop box: a namespace is built when a box comes up (`fleet::set_box_privileged`);
//   * work tracking: read when the box's token is minted (`tracking::sync_provision_box`), and a
//     change away from the connection that minted it revokes that token at once.
export const BOX_SETTING_WHEN = {
  tracking: "When its token is next minted. Changing it revokes the old token at once.",
  identity: "From this box's next start.",
  disk: "Applies at once.",
  "git-scope": "From this box's next start.",
  privileged: "From this box's next start.",
  agent: "From the agent's next start.",
};

const boxGb = mb => (mb >= 1024 ? `${Math.round((mb / 1024) * 10) / 10} GB` : `${mb} MB`);

// The settings panel as rows, from `/api/boxes/<name>/settings` (`cur`) and the work-tracking
// connections of `/api/sync` (`connections`). Each row: `key` (the route it saves through),
// `label`, `when`, `kind` ("select" | "text" | "pair" | "switch" | "fact"), the current `value`,
// and for a select its `options`. Empty is inheritance throughout, and each inherited choice
// names what inheriting means today, because "default" alone does not say which way the box goes.
export function boxSettingRows(cur, connections = []) {
  const c = cur || {};
  const rows = [];
  rows.push({
    key: "identity", label: "Commit as", when: BOX_SETTING_WHEN.identity, kind: "pair",
    value: [c.own_git_name || "", c.own_git_email || ""],
    placeholder: [c.effective_git_name || "name", c.effective_git_email || "email"],
    hint: "Blank uses the fleet's committer.",
  });
  const eff = c.effective_git_scope === "repo" ? "its own repo only" : "the whole fleet credential";
  rows.push({
    key: "git-scope", label: c.repo ? `May push only to ${c.repo}` : "GitHub access", when: BOX_SETTING_WHEN["git-scope"], kind: "select",
    value: c.git_scope || "",
    options: [
      { value: "", label: `Fleet default: ${eff}` },
      { value: "repo", label: "Its own repo; it asks for any other" },
      { value: "fleet", label: "Unscoped: the fleet-wide credential" },
    ],
    disabled: c.git_scope_available === false,
    hint: c.git_scope_available === false ? "Nothing to scope with yet: set up a GitHub App in Settings." : "",
  });
  rows.push({
    key: "disk", label: "Disk share", when: BOX_SETTING_WHEN.disk, kind: "text",
    value: c.own_disk || "",
    placeholder: c.effective_disk_mb ? boxGb(c.effective_disk_mb) : "unlimited",
    hint: "A size such as 10g or 512m; none for unlimited; blank for the fleet default. Measured, not enforced.",
  });
  const repoDefault = c.repo_connection ? `Repo default: ${c.repo_connection}` : "Repo default: not tracked";
  rows.push({
    key: "tracking", label: "Work tracking", when: BOX_SETTING_WHEN.tracking, kind: "select",
    // "" stored means "claims nowhere"; absent means it inherits. The route can only send a
    // string, so the panel reads `has_tracking_override` to tell them apart.
    value: c.connection ? c.connection : c.has_tracking_override ? "none" : "",
    options: [
      { value: "", label: repoDefault },
      { value: "none", label: "Not tracked" },
      ...connections.map(x => ({ value: x.id, label: `${x.label}${x.ready ? "" : " (not ready)"}` })),
    ],
  });
  rows.push({
    key: "privileged", label: "Workshop box", when: BOX_SETTING_WHEN.privileged, kind: "switch",
    value: !!c.privileged,
    hint: c.privileged
      ? "It reads every other box's credentials and conversations. Keep it to the box skein is developed in."
      : "Off: the box sees only its own repo's files.",
  });
  rows.push({ key: "agent", label: "Agent", when: BOX_SETTING_WHEN.agent, kind: "fact", value: c.agent || "claude" });
  return rows;
}

// What saving one setting sends: the route under `/api/boxes/<name>/` and its body. One setting,
// one write, so a change to one field never sends another's value (CONTRIBUTING rule 4).
// Absent and empty are the grammar: a cleared field inherits again rather than being "set to
// nothing", and work tracking's "none" is the empty string the route stores as "claims nowhere".
export function boxSettingWrite(key, value) {
  if (key === "tracking") {
    return { path: "tracking", body: { connection: value === "" ? null : value === "none" ? "" : value } };
  }
  if (key === "identity") {
    const [name, email] = (value || []).map(v => String(v || "").trim());
    return { path: "identity", body: name || email ? { name, email } : {} };
  }
  if (key === "disk") {
    const v = String(value || "").trim();
    return { path: "disk", body: { limit: v || null } };
  }
  if (key === "git-scope") return { path: "git-scope", body: { scope: value || null } };
  if (key === "privileged") return { path: "privileged", body: { on: !!value } };
  return null;
}

// The Rules tab's count: the number of rules once they have been read, nothing before.
export function rulesCount(read) {
  return read && Array.isArray(read.rules) ? String(read.rules.length) : "";
}
