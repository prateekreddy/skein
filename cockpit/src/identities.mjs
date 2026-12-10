// Settings → GitHub identities at /next (SKEIN-1602, screen 6): every identity on one line, one open
// at a time; each of its credentials with what state it is in and the repos it is ticked for; which
// identity each repo uses; and the write access given to a box for a while. Pure: the page
// (src/web/next/identities.js) asks the routes and draws what these say.
//
// The shapes read are the routes': `GET /api/fleet/git-grants` (`identities`, `credentials`,
// `grants`), `GET /api/repos`, `GET /api/boxes`, `GET /api/github/repos?identity=` (`gitgate::Listing`),
// `POST /api/fleet/git-probe` (`gitgate::ProbeResult`) and `GET /api/health`'s `token_expiry`.

// How many repos one page of a credential's list holds.
export const IDN_PAGE = 24;

const idnPlural = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
const idnSame = (a, b) => String(a || "").toLowerCase() === String(b || "").toLowerCase();

// GitHub's refusal of a token an organisation has not been told to trust, as the server passes it
// on ("GitHub rejected it for acme/api (403: Resource protected by organization SAML enforcement.
// …)"): the organisation, or "" when the text is some other refusal.
export function idnOrgToAuthorise(text) {
  const t = String(text || "");
  if (!/SAML enforcement/i.test(t)) return "";
  const m = /rejected it for ([^/\s]+)\//.exec(t);
  return m ? m[1] : "an organisation";
}

// What to say for a refusal: GitHub's words, and before them what to do when the refusal is one
// the owner clears on GitHub rather than by pasting another token.
export function idnRefusal(text) {
  const t = String(text || "").trim();
  const org = idnOrgToAuthorise(t);
  if (!org) return t;
  return `Authorise this token for ${org}: on GitHub, open your personal access tokens and choose Configure SSO beside it. GitHub said: ${t}`;
}

// One credential of an identity as the screen draws it. `c` is the identity's own entry
// (`id`, `kind`, `repos`, `reads_only`); `detail` is the same id's entry in `credentials`, which a
// write token has and the App and the read token do not.
export function idnCredential(c, detail) {
  const d = detail || {};
  const repos = c.repos || [];
  if (c.kind === "app") {
    return {
      id: c.id, title: "GitHub App", state: "Tokens made per push", tone: "dim", token: false, ticks: false,
      says: "Its tokens are made for one push at a time and last an hour, so nothing of it is stored here. Which repos it covers is chosen where it is installed on GitHub.",
    };
  }
  if (c.reads_only) {
    return {
      id: c.id, title: "Read-only token", state: "Reading only", tone: "dim", token: false, ticks: false,
      says: "Boxes of this identity read with it and cannot push with it. It is replaced on the current cockpit.",
    };
  }
  const title = `Token ${(d.label || "").trim() || c.id}`;
  const kind = c.kind === "classic" || d.reaches_all ? "Classic" : "Fine-grained";
  const ticked = repos.length;
  const reach = c.kind === "classic" || d.reaches_all
    ? "It reaches every repo the account can push to"
    : (d.reaches_more || []).length ? `GitHub also lets it push to ${idnPlural(d.reaches_more.length, "repo")} not ticked here` : "";
  const may = `skein may use it for the ${ticked === 1 ? "one repo" : `${ticked} repos`} ticked`;
  let state = "Working", tone = "ok", says = `${kind}. ${reach ? `${reach}; ` : ""}${may}.`;
  if (d.problem) {
    state = "Cannot be used"; tone = "bad"; says = `This token ${d.problem}.`;
  } else if (d.has_token === false) {
    state = "No token stored"; tone = "bad"; says = `${kind}. Its repos are ticked and no token is stored for them, so their boxes cannot push with it. Replace token stores one.`;
  } else if (d.turned_down) {
    const org = idnOrgToAuthorise(d.turned_down);
    state = org ? `Authorise it for ${org}` : "Refused by GitHub"; tone = "bad"; says = idnRefusal(d.turned_down);
  } else if (d.unchecked) {
    state = "Not checked yet"; tone = "wait"; says = `GitHub could not be asked about it when it was saved (${d.unchecked}). skein asks again within twenty minutes.`;
  } else if (d.cannot_read) {
    state = "Working, cannot read CI"; tone = "wait"; says = `${says} It pushes, and its boxes cannot see whether CI passed: ${d.cannot_read}.`;
  }
  return { id: c.id, title, state, tone, says, token: true, ticks: true, kind, label: (d.label || "").trim() };
}

// The identities, each as one line: who it commits as, what it holds, how many repos use it, and
// the worst state among its credentials. `filter` narrows by name, login or committer.
export function idnRows(grants, repos, filter) {
  const g = grants || {};
  const details = new Map((g.credentials || []).map(c => [c.id, c]));
  const q = String(filter || "").trim().toLowerCase();
  const order = { bad: 0, wait: 1, ok: 2, dim: 3 };
  return (g.identities || []).map(i => {
    const creds = (i.credentials || []).map(c => idnCredential(c, details.get(c.id)));
    const tokens = creds.filter(c => c.token).length;
    const holds = [creds.some(c => c.id === "app") ? "GitHub App" : "", tokens ? idnPlural(tokens, "token") : "",
      !tokens && creds.some(c => c.id === "read") ? "read-only token" : ""].filter(Boolean);
    const used = (repos || []).filter(r => r.identity === i.id).length;
    const worst = [...creds].sort((a, b) => order[a.tone] - order[b.tone])[0];
    const who = i.commit_name || i.commit_email
      ? `${i.commit_name || "no name"} <${i.commit_email || "no email"}>` : "the fleet's own committer";
    return {
      id: i.id,
      name: (i.name || "").trim() || i.id,
      login: i.login || "",
      who,
      holds: holds.length ? holds.join(" · ") : "nothing yet",
      used: used ? `${idnPlural(used, "repo")} use${used === 1 ? "s" : ""} it` : "No repo uses it yet",
      state: !creds.length ? "Nothing stored" : worst.tone === "ok" || worst.tone === "dim" ? "Working" : worst.state,
      tone: !creds.length ? "dim" : worst.tone === "dim" ? "ok" : worst.tone,
      creds,
    };
  }).filter(r => !q || [r.name, r.id, r.login, r.who].some(s => s.toLowerCase().includes(q)));
}

// The repos one token can be ticked for, a page at a time: the ones ticked now, the ones GitHub
// listed as reached by this token (every repo the identity can push to, for a classic token, which
// reaches them all), and the ones its last check found it reaching. Ticked ones first, then by
// name. Each says how many boxes its repo has here, or that the token can only read it.
export function idnTicks(c, detail, listing, repos, boxes, query, page) {
  const d = detail || {};
  const ticked = c.repos || [];
  const all = c.kind === "classic" || d.reaches_all;
  const bySlug = new Map();
  const put = (slug, push) => {
    const k = slug.toLowerCase();
    const had = bySlug.get(k);
    bySlug.set(k, { slug: had ? had.slug : slug, push: (had && had.push) || push });
  };
  for (const s of ticked) put(s, true);
  for (const s of d.reaches_more || []) put(s, true);
  for (const r of (listing && listing.repos) || []) {
    if (r.credential === c.id || (all && r.push)) put(r.slug, !!r.push);
  }
  const q = String(query || "").trim().toLowerCase();
  const rows = [...bySlug.values()].filter(r => !q || r.slug.toLowerCase().includes(q)).map(r => {
    const on = ticked.some(t => idnSame(t, r.slug));
    const here = (repos || []).find(x => idnSame(x.slug, r.slug));
    const n = here ? (boxes || []).filter(b => b.repo === here.id).length : 0;
    return {
      slug: r.slug, on, can: on || r.push,
      note: !r.push && !on ? "read only" : n ? idnPlural(n, "box", "boxes") : here ? "no box" : "",
    };
  }).sort((a, b) => (a.on === b.on ? (a.slug.toLowerCase() < b.slug.toLowerCase() ? -1 : 1) : a.on ? -1 : 1));
  const pages = Math.max(1, Math.ceil(rows.length / IDN_PAGE));
  const at = Math.min(Math.max(0, page | 0), pages - 1);
  return { rows: rows.slice(at * IDN_PAGE, (at + 1) * IDN_PAGE), total: rows.length, pages, page: at };
}

// The body of `POST /api/fleet/git-credentials` that ticks or unticks one repo and changes nothing
// else: the label is sent back as it is, and no token is sent, so the stored one is left alone. A
// token cannot be left ticked for nothing (`WriteCredential::problem`), so the last tick is refused
// here, in words, before it is sent.
export function idnTickBody(c, detail, slug, on) {
  const now = c.repos || [];
  const repos = on ? (now.some(r => idnSame(r, slug)) ? now : [...now, slug]) : now.filter(r => !idnSame(r, slug));
  if (!repos.length) return { problem: "A token ticked for no repo is one skein could never use. Remove the token instead." };
  return { body: { id: c.id, label: ((detail || {}).label || "").trim(), repos } };
}

// The id a new token is filed under, from what the owner called it: lowercase letters, digits and
// dashes (`gitgate::valid_credential_id`), and none an identity already has.
export function idnNewId(label, taken) {
  const base = String(label || "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40);
  if (!base) return "";
  const have = new Set([...(taken || []), "app", "read"]);
  if (!have.has(base)) return base;
  for (let n = 2; ; n++) if (!have.has(`${base}-${n}`)) return `${base}-${n}`;
}

// The repos a new token of identity `id` can be ticked for when it is added: the ones recorded
// under that identity. skein files a new token under the identity of the first repo it is ticked
// for (`gitgate`'s `home_for`), so a repo of another identity would put it there instead.
export function idnAddable(id, repos) {
  return (repos || []).filter(r => r.identity === id && r.slug).map(r => r.slug);
}

// The body that adds a token, or why it cannot be sent yet. `hasToken` is whether the token field
// holds anything: the token itself is read from the field when the request is made and nowhere else.
export function idnAddBody({ label = "", repos = [], hasToken = false } = {}, taken) {
  const id = idnNewId(label, taken);
  if (!id) return { problem: "Give the token a name, so you can tell it from the others later." };
  if (!hasToken) return { problem: "Paste the token." };
  if (!repos.length) return { problem: "Tick at least one repo it is for." };
  return { body: { id, label: label.trim(), repos } };
}

// What removing one token takes away, said before it is removed: every box of every repo ticked
// on this token and on no other token of its identity. `identity` is the identity's own entry.
export function idnRemoval(c, identity, repos, boxes) {
  const others = ((identity && identity.credentials) || []).filter(o => o.id !== c.id && o.kind !== "app" && !o.reads_only);
  const app = ((identity && identity.credentials) || []).some(o => o.kind === "app");
  const only = (c.repos || []).filter(s => !others.some(o => (o.repos || []).some(r => idnSame(r, s))));
  const lines = [];
  const idle = [];
  for (const slug of only) {
    const here = (repos || []).find(r => idnSame(r.slug, slug));
    const mine = here ? (boxes || []).filter(b => b.repo === here.id).map(b => b.name).sort() : [];
    if (mine.length) for (const name of mine) lines.push({ box: name, slug });
    else idle.push(slug);
  }
  const kept = (c.repos || []).filter(s => !only.includes(s));
  const says = lines.length
    ? `${idnPlural(lines.length, "box", "boxes")} would have nothing to push with:`
    : only.length ? "No box pushes with this token now." : "Every repo ticked on it is also ticked on another token of this identity, so no box loses push access.";
  const notes = [
    idle.length ? `${idle.join(", ")} ${idle.length === 1 ? "has" : "have"} no box here; a box made for ${idle.length === 1 ? "it" : "them"} later would have nothing to push with.` : "",
    kept.length ? `${kept.join(", ")} ${kept.length === 1 ? "stays" : "stay"} ticked on another token.` : "",
    app && only.length ? "This identity also holds the GitHub App: a repo the App is installed on keeps pushing through it." : "",
    "The token is deleted from this machine and taken back from every box before this answers. It stays valid on GitHub until you delete it there.",
  ].filter(Boolean);
  return { says, lines, notes, button: lines.length ? `Remove it, and ${idnPlural(lines.length, "box", "boxes")} stop${lines.length === 1 ? "s" : ""} pushing` : "Remove token" };
}

// Which identity each repo uses, and with what: the identity's name, then the App when the
// identity holds it (tried first), then the token ticked for the repo. A repo with no identity
// says why, in the server's own sentence when it left one.
export function idnUses(repos, grants) {
  const ids = (grants && grants.identities) || [];
  return (repos || []).map(r => {
    const i = ids.find(x => x.id === r.identity);
    if (!i) {
      const asked = (r.identity_candidates || []).length;
      return {
        repo: r.id, who: "no identity", tone: "bad",
        why: asked ? `${asked} identities reach it and none is chosen yet: it is asked in the Inbox.`
          : r.identity_note || (r.slug ? "Its boxes get no GitHub access until it has one." : "Not on GitHub, so it needs none."),
      };
    }
    const name = (i.name || "").trim() || i.id;
    const creds = i.credentials || [];
    const app = creds.some(c => c.kind === "app");
    const token = creds.find(c => c.kind !== "app" && !c.reads_only && (c.repos || []).some(s => idnSame(s, r.slug)));
    const with_ = [app ? "App" : "", token ? token.id : ""].filter(Boolean);
    return {
      repo: r.id,
      who: `${name} · ${with_.length ? with_.join(", then ") : "nothing ticked"}`,
      tone: with_.length ? "" : "bad",
      why: !with_.length ? `No token of ${name} is ticked for ${r.slug || r.id}, so its boxes cannot push.`
        : app && token ? "The App is used where it is installed on the repo; the token is the fallback."
        : app ? "Through the App, so no token is used." : "With the token ticked for it.",
    };
  });
}

// The write access given to a box for a while, each with how long is left. `expires` is the grant's
// own RFC 3339 time, absent for one kept until it is ended.
export function idnGrants(grants, now) {
  return ((grants && grants.grants) || []).map(g => {
    const at = Date.parse(g.expires || "");
    let left = "Until you end it";
    if (Number.isFinite(at)) {
      const min = Math.round((at - now) / 60000);
      left = min <= 0 ? "Ended; it goes at the next refresh" : min < 90 ? `${min} min left` : min < 2880 ? `${Math.round(min / 60)} h left` : `${Math.round(min / 1440)} days left`;
    }
    return { box: g.box, repo: g.repo, left };
  });
}

// What "Check all now" found (`POST /api/fleet/git-probe`): one sentence when every repo's
// credential worked, else each repo that failed with the reason given.
export function idnProbe(list) {
  const all = Array.isArray(list) ? list : [];
  const bad = all.filter(p => !p.ok);
  if (!all.length) return { tone: "dim", text: "There is no repo on GitHub to check a credential for.", lines: [] };
  if (!bad.length) return { tone: "ok", text: `GitHub would let a box push to ${all.length === 1 ? "the one repo" : `each of the ${all.length} repos`} just now.`, lines: [] };
  return {
    tone: "bad",
    text: `${idnPlural(bad.length, "repo")} of ${all.length} cannot be pushed to just now:`,
    lines: bad.map(p => `${p.repo}: ${idnRefusal(p.detail)}`),
  };
}

// The expiry sentence, from the health report's own reading (`token_expiry`): a deadline inside
// the week is a warning, a reading that could not be taken says so, and a pass says the nearest
// deadline. The report's recipe is not repeated: it names the current cockpit's panes, and here the
// token is replaced on its own line.
export function idnExpiry(health) {
  const t = health && health.token_expiry;
  if (!t || !t.detail) return { tone: "dim", text: "" };
  const detail = t.detail[0].toUpperCase() + t.detail.slice(1);
  if (t.level === "unsatisfied") return { tone: "bad", text: `${detail}. Replace token, on a token's own line below, stores a new one and keeps its ticks.` };
  if (t.level === "unknown") return { tone: "wait", text: `${detail}.` };
  return { tone: "ok", text: `Expiry: ${t.detail}.` };
}
