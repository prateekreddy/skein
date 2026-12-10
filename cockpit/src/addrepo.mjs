// Adding a repo at /next is a dialog over the app (SKEIN-1603, screen 5): pick a repo an identity
// can reach on GitHub, or make a new one there, or paste a URL; then the repo is added and its
// first box made, each step said as it happens. Pure: the page (src/web/next/repo-add.js) asks the
// routes and draws what these say.

// The identities the "As" menu offers, from `GET /api/fleet/git-grants`'s `identities`: each with
// what it holds, and whether it can make a repository (only a token can; the App cannot make one
// for a person, `gitgate::create_repo`).
export function addRepoIdentities(grants) {
  return ((grants && grants.identities) || []).map(i => {
    const creds = i.credentials || [];
    const app = creds.some(c => c.kind === "app");
    const tokens = creds.filter(c => c.kind !== "app" && !c.reads_only).length;
    const held = [app ? "the GitHub App" : "", tokens ? `${tokens} token${tokens === 1 ? "" : "s"}` : ""].filter(Boolean);
    return {
      id: i.id,
      label: (i.name || "").trim() || i.id,
      login: i.login || "",
      holds: held.length ? held.join(" and ") : "nothing that can push",
      canCreate: tokens > 0,
      canList: app || tokens > 0,
    };
  });
}

// "pushed 2 h ago", from GitHub's RFC 3339 `pushed_at`; empty when GitHub gave none.
export function addRepoPushed(iso, now) {
  const at = Date.parse(iso || "");
  if (!Number.isFinite(at)) return "";
  const s = Math.max(0, Math.round((now - at) / 1000));
  if (s < 3600) return `pushed ${Math.max(1, Math.round(s / 60))} min ago`;
  if (s < 86400) return `pushed ${Math.round(s / 3600)} h ago`;
  const d = Math.round(s / 86400);
  if (d === 1) return "pushed yesterday";
  if (d < 14) return `pushed ${d} d ago`;
  if (d < 70) return `pushed ${Math.round(d / 7)} w ago`;
  return `pushed ${Math.round(d / 30)} mo ago`;
}

// The list's rows: `listing.repos` (`GET /api/github/repos`) filtered by what was typed, each with
// what it can be: a repo skein already has is shown and cannot be picked; one this identity can
// only read is shown and can be picked, and says so, since its boxes then cannot push. Repos skein
// has go last, as drawn. `added` is every registered repo's slug.
export function addRepoRows(listing, added, query, now) {
  const have = new Set((added || []).filter(Boolean).map(s => s.toLowerCase()));
  const q = String(query || "").trim().toLowerCase();
  const rows = ((listing && listing.repos) || [])
    .filter(r => !q || r.slug.toLowerCase().includes(q))
    .map(r => {
      const already = have.has(r.slug.toLowerCase());
      return {
        slug: r.slug,
        visibility: r.visibility || "",
        when: addRepoPushed(r.pushed_at, now),
        access: already ? "Already added" : r.push ? "Can push" : "Read only",
        tone: already ? "dim" : r.push ? "ok" : "wait",
        pickable: !already,
        credential: r.credential || "",
        clone_url: r.clone_url || `https://github.com/${r.slug}.git`,
        push: !!r.push,
      };
    });
  return [...rows.filter(r => r.pickable), ...rows.filter(r => !r.pickable)];
}

// A pasted source: what the add is sent, or why it would be refused before it is. A local path
// is the one thing the server refuses outright (`registrable_source`), so it is said here first.
export function addRepoPasted(text) {
  const source = String(text || "").trim();
  if (!source) return { source: "", problem: "Paste the repo's git URL." };
  if (/^(\/|~|\.\.?\/)/.test(source) || /^file:/i.test(source)) {
    return { source, problem: "That is a path on a machine, and skein clones only from a git URL: paste the repo's https:// or git@ address." };
  }
  if (!/^(https?:\/\/|ssh:\/\/|git@|git:\/\/)/i.test(source)) {
    return { source, problem: "That does not look like a git URL: it starts https://, ssh://, git:// or git@." };
  }
  return { source, problem: "" };
}

// The slug a GitHub URL names, lower-cased for comparing, or "" for any other host.
export function addRepoSlugOf(url) {
  const m = /github\.com[/:]([^/\s]+)\/([^/\s]+?)(?:\.git)?\/?$/i.exec(String(url || "").trim());
  return m ? `${m[1]}/${m[2]}`.toLowerCase() : "";
}

// The name of a repository to make: what GitHub takes, as `gitgate::repo_name_problem` checks it
// again on the host. "" when it will do.
export function addRepoNameProblem(name) {
  const n = String(name || "").trim();
  if (!n) return "Name the new repository.";
  if (n === "." || n === ".." || n.length > 100 || !/^[A-Za-z0-9._-]+$/.test(n)) {
    return "A GitHub repository name is letters, digits, '.', '-' and '_', at most 100 of them.";
  }
  return "";
}

// The body of `POST /api/repos` for what was picked: the source, the identity the owner chose, and
// the stored token that reached it, reused by id (plan 2.2) so it is never pasted again. A repo
// reached through the App sends no credential: the App's tokens are minted per push.
export function addRepoBody(pick, identity) {
  const body = { source: pick.source };
  if (identity) body.identity = identity;
  if (pick.credential && pick.credential !== "app") body.credential = pick.credential;
  return body;
}

// The steps the add goes through, each with what it is doing. `at` is the step under way (its
// key), `done` the keys finished, `failed` the reason the step under way stopped. Making it on
// GitHub is a step only when the repo is new.
export function addRepoSteps({ create = false, slug = "", identity = "", box = "", branch = "", at = "", done = [], failed = "" } = {}) {
  const where = slug || "the repo";
  const as = identity ? ` as ${identity}` : "";
  const steps = [
    create ? { key: "create", title: "Make it on GitHub", note: `${where}, with a first commit${as}` } : null,
    { key: "clone", title: "Check access and clone", note: `skein checks it can reach ${where}${as}, then copies it here. A large repo takes minutes.` },
    { key: "box", title: box ? `Create the box ${box}` : "Create its first box", note: `Its own checkout${branch ? ` on branch ${branch}` : " on the repo's default branch"}` },
    { key: "agent", title: "Start the agent", note: "It opens here when it is ready for you" },
  ].filter(Boolean);
  return steps.map(s => {
    const state = done.includes(s.key) ? "done" : s.key === at ? (failed ? "failed" : "doing") : "todo";
    return { ...s, state, note: state === "failed" ? failed : s.note };
  });
}

// The footer's one line, saying what pressing Add will do.
export function addRepoSummary({ slug = "", identity = "", push = true, box = "", branch = "" } = {}) {
  if (!slug) return "";
  const parts = [identity ? `as ${identity}` : "", push ? "can push" : "read only", box ? `box ${box}${branch ? ` from ${branch}` : ""}` : ""];
  return `${slug} · ${parts.filter(Boolean).join(" · ")}`;
}
