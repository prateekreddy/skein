// Settings → Work tracking at /next (SKEIN-1723): the connections, and wiring one running box.
// Pure: the page (src/web/next/tracking.js, and box-settings.js for the wiring) asks the routes and
// draws what these say.
//
// A connection is one backlog: a `sync` gateway URL and the Plane token skein mints each box its
// own token with, on this machine. `GET /api/sync` lists them (`tracking::sync_status`): `id`,
// `label`, `gateway_url`, `token_set`, `ready` (both a URL and a token), `checked` (a box was given a
// token at it since they were saved, which is the only time skein tries them) and `repos`, the repos
// that choose it. No route reads a token back.

const trkList = names => (names.length < 3 ? names.join(" and ") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`);

// What the page says above the connections.
export function trkNote(status) {
  const conns = (status && status.connections) || [];
  if (!conns.length) {
    return {
      tone: "",
      says: "No connections yet. A connection is one backlog: the sync gateway your boxes claim work through, and the Plane token skein mints each box its own token with. Add one, then choose it on a repo's page.",
    };
  }
  const half = conns.filter(c => !c.ready).map(c => c.label || c.id);
  const untried = conns.filter(c => !c.checked).map(trkName);
  if (!half.length && untried.length) {
    return {
      tone: "",
      says: `${trkList(untried)} ${untried.length === 1 ? "is" : "are"} saved and not checked: skein first tries a gateway and its token when a box is wired up, from Wire up in the box's settings. Each box gets its own token, so two boxes never hold the same item. Deleting a box revokes its token.`,
    };
  }
  if (!half.length) {
    return {
      tone: "ok",
      says: "Ready. Each box is wired up on its own, from Wire up in its settings: it gets its own token, so two boxes never hold the same item. Deleting a box revokes its token.",
    };
  }
  return {
    tone: "wait",
    says: `${trkList(half)} ${half.length === 1 ? "is" : "are"} not usable yet: a connection needs both a gateway URL and a token before it can mint a box anything.`,
  };
}

// The name a connection is shown by, and the one typed to remove it or forget its token: its label,
// or its id when it has none, as the server reads it (`tracking::connection_confirm_refused`).
export function trkName(c) {
  return (c && (String(c.label || "").trim() || c.id)) || "";
}

// Whether what was typed is the connection's name: Remove and Forget token are armed by that and
// nothing else. Spaces around it are forgiven, as the server forgives them.
export function trkArmed(c, typed) {
  const name = trkName(c);
  return !!name && String(typed || "").trim() === name;
}

// One connection's card: its state, who uses it, and whether Remove can be pressed. The server
// refuses to remove a connection a repo still chooses (`tracking::remove_connection`), so the card
// says so before it is pressed rather than after.
export function trkCard(c) {
  const repos = (c && c.repos) || [];
  const label = trkName(c);
  return {
    state: c.ready ? c.checked ? "ready" : "not checked" : c.token_set ? "no gateway URL" : "no token",
    tone: c.ready ? c.checked ? "ok" : "dim" : "wait",
    used: repos.length ? `Used by ${trkList(repos)}.` : "No repo uses it yet.",
    canRemove: !repos.length,
    removeSays: repos.length
      ? `${trkList(repos)} ${repos.length === 1 ? "uses" : "use"} it: choose another connection on ${repos.length === 1 ? "that repo's page" : "those repos' pages"} first.`
      : `Removing ${label} deletes it and its stored Plane token from this machine.`,
    forgetSays: `Forgetting deletes ${label}'s stored Plane token from this machine. Boxes already wired keep theirs; a box wired up on it after this gets none until another is pasted.`,
    tokenHint: c.token_set ? "stored on this machine" : "plane_api_…",
  };
}

// What saving a card sends to `POST /api/sync/connections`: the whole card in one request, so a URL
// and its token are never half-saved against each other. `id` empty makes a new connection. A blank
// token is left out, which leaves the stored one alone: Forget is the deliberate act.
export function trkSaveBody(id, { label, gateway_url, token }) {
  const body = { id: id || null, label: String(label || "").trim(), gateway_url: String(gateway_url || "").trim() };
  const t = String(token || "").trim();
  if (t) body.token = t;
  return body;
}

// Wiring one box: what its settings' Wire up button says and whether it can be pressed, from
// `GET /api/boxes/<name>/settings` (`effective_connection`, the connection's label, and `wired`,
// whether a token is in the box) and whether the box is running. Only `POST /api/boxes/<name>/sync`
// mints a token (`tracking::sync_provision_box`), and only for a running box: the token is written
// inside it. Choosing a connection (`POST …/settings`) mints nothing. `state` is the box's, for the
// one skein cannot tell about; "" is a box that is in no list read so far, which is the same.
export function trkBoxWire(cur, running, state = "") {
  const conn = (cur && cur.effective_connection) || "";
  if (!conn) return { disabled: true, label: "Wire up", says: "It claims work from nowhere: choose a connection above, or on its repo's page, first." };
  if (!running && (!state || state === "unknown")) return { disabled: true, label: `Wire up ${conn}`, says: "skein cannot tell whether it is running, and its token is written inside it while it runs. Wire up comes back once skein can tell that it is." };
  if (!running) return { disabled: true, label: `Wire up ${conn}`, says: "It is not running, and its token is written inside it, so start it first: opening its Agent or Shell tab starts it." };
  if (cur.wired) return { disabled: false, label: `Mint a new token at ${conn}`, says: `It holds a tracker token already. A new one from ${conn} replaces it.` };
  return { disabled: false, label: `Wire up ${conn}`, says: `Mints it its own token at ${conn} and registers the tracker inside it. Its agent sees the tracker from its next start.` };
}
