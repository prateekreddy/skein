// Adding a repo is a dialog over the app (SKEIN-1603, screen 5): pick a repo an identity
// can reach on GitHub, or make a new one there, or paste a URL, or make one that lives only on
// this machine (SKEIN-1660); then the repo is added and its first box made, each step said as it
// happens. Pure: the page (src/web/next/repo-add.js) asks the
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
// is said here first. An SSH address is let through on purpose: the server refuses it in the one
// sentence every add path gives (`registrable_source`), naming the https address to use instead.
export function addRepoPasted(text) {
  const source = String(text || "").trim();
  if (!source) return { source: "", problem: "Paste the repo's git URL." };
  if (/^(\/|~|\.\.?\/)/.test(source) || /^file:/i.test(source)) {
    return { source, problem: "That is a path on a machine, and skein clones only from a git URL: paste the repo's https:// address." };
  }
  if (!/^(https?:\/\/|ssh:\/\/|git@|git:\/\/)/i.test(source)) {
    return { source, problem: "That does not look like a git URL: paste the repo's https:// address." };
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

// The name skein gives a repo at `source` when none is typed, as `repos::repo_id_from_source` takes
// it: the last part of its address.
export function addRepoIdOf(source) {
  return String(source || "").trim().replace(/\/+$/, "").split(/[/:]/).pop().replace(/\.git$/, "");
}

// Why the repo cannot have the name it would get in skein, or "": what is typed in `Name in skein`,
// or else its own (`addRepoIdOf`). The grammar is `util::valid_name`'s and the prefix
// `repos::VISITING_PREFIX`'s. `repos` is every repo skein has (`{ id, slug }`), and the one at the
// same GitHub address is this repo, which may be added again. The server asks all of it again, and
// what only it can tell: a name kept for a repo that was removed.
export function addRepoIdProblem({ name = "", source = "", slug = "", repos = [] } = {}) {
  const typed = String(name).trim();
  const id = typed || addRepoIdOf(source);
  if (!id) return "";
  const other = typed ? "" : " Give it another under Name in skein.";
  if (addRepoLocalNameProblem(id)) return typed ? addRepoLocalNameProblem(id) : `${id} cannot be its name in skein.${other}`;
  if (id.startsWith("visiting-")) return `A name starting with visiting- is kept for boxes that run another machine's jobs.${other}`;
  const held = repos.find(r => r.id === id);
  if (!held || (!held.slug && !slug) || (held.slug && held.slug.toLowerCase() === slug.toLowerCase())) return "";
  const free = slug.includes("/") ? slug.replace("/", "-") : "";
  const such = free && !addRepoLocalNameProblem(free) && !repos.some(r => r.id === free) ? `, such as ${free}` : "";
  return `${id} is already ${held.slug && held.slug !== id ? held.slug : "a repo"} in skein. Give this one another name${typed ? "" : " under Name in skein"}${such}.`;
}

// The body of `POST /api/repos` for what was picked: the source, the identity the owner chose, and
// the stored token that reached it, reused by id (plan 2.2) so it is never pasted again. A repo
// reached through the App sends no credential: the App's tokens are minted per push. `called` is
// Name in skein, sent only when it was typed.
export function addRepoBody(pick, identity, called = "") {
  const body = { source: pick.source };
  if (called.trim()) body.id = called.trim();
  if (identity) body.identity = identity;
  if (pick.credential && pick.credential !== "app") body.credential = pick.credential;
  return body;
}

// ---------- a repo that lives only on this machine (SKEIN-1660) ----------

// The most one folder may hold, as the server enforces it a file at a time
// (`repos::FOLDER_MAX_FILES`, `repos::FOLDER_MAX_BYTES`; a Rust test runs
// `addRepoFolderProblem` at both and one past them).
export const ADD_REPO_FOLDER_MAX_FILES = 20000;
export const ADD_REPO_FOLDER_MAX_BYTES = 2147483648;
const FOLDER_MAX_MB = ADD_REPO_FOLDER_MAX_BYTES / (1024 * 1024);

// The longest first task the first box's agent can be given, in characters
// (never more than `sandbox::FIRST_TASK_MAX_BYTES`; a Rust test asks the bundle for it). The field
// stops there.
export const ADD_REPO_FIRST_TASK_MAX = 2000;

// The three things such a repo can start from, as the dialog offers them and the server takes them
// (`repos::LocalStart`), each with what it says under itself before anything is pressed. A browser
// hands over a file's name and bytes and not its mode, so the folder choice says what skein does
// instead (`repos::FolderUpload::finish`).
export const ADD_REPO_LOCAL_STARTS = [
  { key: "empty", label: "Empty", says: "It starts with one empty commit on main, so its first box has a branch to work on." },
  { key: "folder", label: "From a folder", says: "The folder's files become its first commit. What its .gitignore ignores is left out and a .git inside it is not read. "
    + "A browser does not tell skein which files are executable: a file that starts with #! is made executable and no other is, so mark any other program executable again in the box. "
    + `At most ${ADD_REPO_FOLDER_MAX_FILES} files and ${FOLDER_MAX_MB} MB.` },
  { key: "copy", label: "A one-time copy", says: "Every branch and tag of a git repo, copied once with whatever credential skein holds that can read it. Nothing is fetched from it again and no box pushes to it." },
];

// Why a picked folder cannot be sent, in the words the server refuses it with
// (`repos::staging::folder_too_big`), before any of it is sent. "" when it can.
export function addRepoFolderProblem(picked) {
  if (!picked) return "";
  const what = picked.files.length > ADD_REPO_FOLDER_MAX_FILES ? `has ${picked.files.length} files`
    : picked.bytes > ADD_REPO_FOLDER_MAX_BYTES ? `is ${Math.ceil(picked.bytes / (1024 * 1024))} MB` : "";
  if (!what) return "";
  return `This folder ${what}, and skein takes at most ${ADD_REPO_FOLDER_MAX_FILES} files and ${FOLDER_MAX_MB} MB for a new repo, all its files together. `
    + "Choose a folder without what need not be in the repo (build output, downloaded packages), or start the repo empty.";
}

// The name of a repo with no URL to take one from, checked as the server checks a repo id
// (`util::valid_name`). "" when it will do.
export function addRepoLocalNameProblem(name) {
  const n = String(name || "").trim();
  if (!n) return "Name the repo.";
  if (n.length > 128 || /^[-.]/.test(n) || n.includes("..") || !/^[A-Za-z0-9._-]+$/.test(n)) {
    return "A repo's name is letters, digits, '.', '-' and '_', and does not start with '.' or '-'.";
  }
  return "";
}

// Why the first box cannot have the name typed, or "". The rule is `fleet::valid_short_name`'s
// (src/fleet/names.rs); left empty, skein picks one.
export function addRepoBoxNameProblem(name) {
  const n = String(name || "").trim();
  if (!n || (n.length <= 40 && /^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/.test(n))) return "";
  return "A box's name is lowercase letters, digits and dashes, at most 40 long, and starts and ends with a letter or a digit.";
}

// The files of a folder picked with a directory input (each a File with `webkitRelativePath`,
// "folder/sub/file"), as they will be sent: the path inside the folder, the picked folder's own
// name dropped. Anything under a .git is left out and counted, since the server refuses it
// (`repos::folder_upload_file`): the files are taken, not a history.
export function addRepoFolderFiles(files) {
  const out = { root: "", files: [], bytes: 0, skipped: 0 };
  for (const f of Array.from(files || [])) {
    const parts = String(f.webkitRelativePath || f.name || "").split("/").filter(Boolean);
    if (parts.length > 1 && !out.root) out.root = parts[0];
    const rel = (parts.length > 1 ? parts.slice(1) : parts);
    if (!rel.length) continue;
    if (rel.some(p => p.toLowerCase() === ".git")) { out.skipped += 1; continue; }
    out.files.push({ rel: rel.join("/"), file: f });
    out.bytes += f.size || 0;
  }
  return out;
}

// "3 files, 1.2 MB from site", for the line under the folder button; says what was left out.
export function addRepoFolderSays(picked) {
  if (!picked || !picked.files.length) return picked && picked.skipped ? "That folder holds only a .git directory, which is not read." : "No folder chosen yet.";
  const n = picked.files.length;
  const mb = picked.bytes / (1024 * 1024);
  const size = mb >= 1 ? `${mb.toFixed(1)} MB` : `${Math.max(1, Math.round(picked.bytes / 1024))} KB`;
  return `${n} file${n === 1 ? "" : "s"}, ${size}${picked.root ? ` from ${picked.root}` : ""}`
    + (picked.skipped ? `. ${picked.skipped} under .git left out.` : "");
}

// What the local choice will add, or why Add stays off: `{ name, start, from }` when it can go
// ahead, `problem` otherwise. `files` is how many files the picked folder holds, and `tooBig` is
// `addRepoFolderProblem`'s answer about it.
export function addRepoLocalTarget({ name = "", start = "empty", from = "", files = 0, tooBig = "" } = {}) {
  const problem = addRepoLocalNameProblem(name);
  if (problem) return { problem };
  if (start === "folder" && !files) return { problem: "Choose the folder to start it from." };
  if (start === "folder" && tooBig) return { problem: tooBig };
  if (start === "copy") {
    const p = addRepoPasted(from);
    if (p.problem) return { problem: p.problem };
    return { name: name.trim(), start, from: p.source };
  }
  return { name: name.trim(), start, from: "" };
}

// The body of `POST /api/repos` for a repo that lives only on this machine: `local` in place of
// `source`, and no identity or credential, which the server refuses beside it. `upload` is the
// ticket the folder's files went up under.
export function addRepoLocalBody(target, upload = "") {
  const local = { name: target.name, start: target.start };
  if (target.start === "folder") local.upload = upload;
  if (target.start === "copy") local.from = target.from;
  return { local };
}

// The steps the add goes through, each with what it is doing. `at` is the step under way (its
// key), `done` the keys finished, `failed` the reason the step under way stopped. Making it on
// GitHub is a step only when the repo is new.
export function addRepoSteps({ create = false, local = "", slug = "", identity = "", box = "", branch = "", at = "", done = [], failed = "", sent = "" } = {}) {
  const where = slug || "the repo";
  const as = identity ? ` as ${identity}` : "";
  // A repo that lives only on this machine is made here: `local` is what it starts from. Nothing
  // is made on GitHub and no access is checked, except a copy's source, read once.
  const made = {
    empty: `${where}, kept only on this machine, with a first commit`,
    folder: `${where}, kept only on this machine, with the folder's files as its first commit`,
    copy: `${where}, kept only on this machine. skein copies every branch and tag once; a large repo takes minutes.`,
  }[local];
  const steps = [
    create ? { key: "create", title: "Make it on GitHub", note: `${where}, with a first commit${as}` } : null,
    local === "folder" ? { key: "upload", title: "Send the folder to skein", note: sent || "Its files go to skein on this machine, and nowhere else" } : null,
    made ? { key: "clone", title: "Make it on this machine", note: made }
      : { key: "clone", title: "Check access and clone", note: `skein checks it can reach ${where}${as}, then copies it here. A large repo takes minutes.` },
    { key: "box", title: box ? `Create the box ${box}` : "Create its first box", note: `Its own checkout${branch ? ` on branch ${branch}` : " on the repo's default branch"}` },
    { key: "agent", title: "Start the agent", note: "It opens here when it is ready for you" },
  ].filter(Boolean);
  return steps.map(s => {
    const state = done.includes(s.key) ? "done" : s.key === at ? (failed ? "failed" : "doing") : "todo";
    return { ...s, state, note: state === "failed" ? failed : s.note };
  });
}

// Whether skein can push to a pasted `url` as `identity`: false when it has nothing to push with, and
// null when that is known only once it is added, since a paste is not looked up.
export function addRepoPastedPush(url, identity) {
  return addRepoSlugOf(url) && identity && identity.canList ? null : false;
}

// The footer's one line, saying what pressing Add will do. `push` null is not known, and not said.
export function addRepoSummary({ slug = "", identity = "", push = true, box = "", branch = "", local = false } = {}) {
  if (!slug) return "";
  const what = local ? ["only on this machine", "no GitHub token"] : [identity ? `as ${identity}` : "", push === null ? "" : push ? "can push" : "read only"];
  const parts = [...what, box ? `box ${box}${branch ? ` from ${branch}` : ""}` : ""];
  return `${slug} · ${parts.filter(Boolean).join(" · ")}`;
}
