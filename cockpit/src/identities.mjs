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

// A fine-grained token that may be waiting for an organisation's admin (SKEIN-1602): GitHub's 404
// for a repo whose owner is not the identity's own account, as the server passes it on ("GitHub
// rejected it for acme/api (404: Not Found)"). GitHub documents no answer of its own for a token
// pending approval, only that it "will only be able to read public resources until it is
// approved", so an org's private repo is a 404 to it, as it is to a token made without that repo.
// Both are said. A fine-grained token reaches one owner's repos, its account's or one org's, so a
// repo of the identity's own account is never this, and a classic token is not asked for approval.
// `token` is what the caller knows of the token refused: `login`, the identity's account on GitHub,
// and `classic`. Without it, or with no login (skein could not ask GitHub whose account it is),
// this answers null, since a 404 alone says nothing about approval.
// Answers `{ org, slug }` or null.
export function idnOrgPending(text, token) {
  if (!token || token.classic) return null;
  const m = /rejected it for ([^/\s]+)\/([^\s()]+) \(404\b/.exec(String(text || ""));
  if (!m || !String(token.login || "").trim() || idnSame(m[1], token.login)) return null;
  return { org: m[1], slug: `${m[1]}/${m[2]}` };
}

// A typed token is classic by the prefixes the server reads it by (`gitgate::token_kind`).
export const idnTypedClassic = token => /^gh[po]_/.test(String(token || "").trim());

// What to say for a refusal: GitHub's words, and before them what to do when the refusal is one
// the owner clears on GitHub rather than by pasting another token. `sso` is the address GitHub
// gave for doing it, when it gave one (`idnSsoUrl`): the page then draws the link, and this says
// so instead of saying where to click.
export function idnRefusal(text, sso, token) {
  const t = String(text || "").trim();
  const org = idnOrgToAuthorise(t);
  if (!org) {
    const wait = idnOrgPending(t, token);
    if (!wait) return t;
    return `Waiting for an ${wait.org} admin, or not given ${wait.slug}. GitHub does not show this token ${wait.slug}. `
      + `A fine-grained token made for ${wait.org} reads only public repos until an ${wait.org} admin approves it, if ${wait.org} asks for that, and GitHub emails you when they decide. `
      + `If it is not waiting, add ${wait.slug} to the token's repositories on GitHub, or use a token that has it. GitHub said: ${t}`;
  }
  if (idnSsoUrl(sso)) return `Authorise this token for ${org}: GitHub gave the link below for it. GitHub said: ${t}`;
  return `Authorise this token for ${org}: on GitHub, open your personal access tokens and choose Configure SSO beside it. GitHub said: ${t}`;
}

// An address GitHub gave for authorising a token, if it may be drawn as a link: a page on
// https://github.com/ written in plain printable characters, or "". It came out of a response
// header, so it is whatever the far end wrote; the server holds it to the same rule
// (`gitgate::sso_url_to_show`), and this is the page's own check of what it is about to link.
export function idnSsoUrl(url) {
  const u = String(url || "");
  if (u.length > 600 || !/^https:\/\/github\.com\/[\x21-\x7e]*$/.test(u) || /["'<>\\`]/.test(u)) return "";
  return u;
}

// How often the server asks GitHub again about a token it turned down (`gitgate::ask_again_after`,
// SKEIN-1688), said on that token's line when GitHub gave no link for it; `idnSsoLink`'s note says
// the same beside a link.
export const IDN_ASKS_AGAIN = "skein asks GitHub about it again on its own, every twenty minutes for the first hour and then less often, at most six hours apart.";

// The link for a refusal GitHub gave an address with, or null: only for the refusal the address
// answers (single sign-on), and only an address `idnSsoUrl` passes. `asked` is when GitHub gave
// it (RFC 3339), for one read back from the server rather than just received. The page opens it
// in a new tab when the owner presses it; nothing here or on the server ever fetches it. The note
// is for a stored token's own line, which the server's tick asks GitHub about again.
export function idnSsoLink(text, sso, asked, now) {
  const org = idnOrgToAuthorise(text);
  const href = idnSsoUrl(sso);
  if (!org || !href) return null;
  const at = Date.parse(asked || "");
  const old = Number.isFinite(at) && Number.isFinite(now) && now - at > 3600000;
  return {
    href,
    text: `Authorise it for ${org} on GitHub`,
    note: (old ? "GitHub gave this link more than an hour ago, and its links for this stop working after about an hour. " : "")
      + "Once it is authorised, this line clears on its own: skein asks GitHub again every twenty minutes for the first hour and then less often, at most six hours apart, with a new link each time GitHub still refuses it. Replace token with the same token asks at once.",
  };
}

// ---------- when a token expires (SKEIN-1669) ----------

// How many days before a token expires its line turns into a warning.
export const IDN_WARN_DAYS = 7;
const IDN_DAY = 86400000;
const IDN_MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

// GitHub's spelling of an expiry ("2026-10-15 13:19:49 UTC", its
// `github-authentication-token-expiration` header) as milliseconds, or NaN for anything else,
// a date that does not exist included.
export function idnExpiryAt(text) {
  const m = /^\s*(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2}):(\d{2})(?: UTC)?\s*$/.exec(String(text || ""));
  if (!m) return NaN;
  const [y, mo, d, h, mi, sec] = m.slice(1).map(Number);
  const at = Date.UTC(y, mo - 1, d, h, mi, sec);
  const back = new Date(at);
  if (back.getUTCMonth() !== mo - 1 || back.getUTCDate() !== d || back.getUTCHours() !== h || back.getUTCMinutes() !== mi) return NaN;
  return at;
}
const idnDay = at => { const d = new Date(at); return `${d.getUTCDate()} ${IDN_MONTHS[d.getUTCMonth()]} ${d.getUTCFullYear()}`; };
const idnClock = at => { const d = new Date(at); return `${String(d.getUTCHours()).padStart(2, "0")}:${String(d.getUTCMinutes()).padStart(2, "0")} UTC`; };
const idnList = list => list.length < 2 ? list.join("") : `${list.slice(0, -1).join(", ")} and ${list[list.length - 1]}`;

// What one token's expiry comes to at `now` (milliseconds), from what the server keeps of it:
// `expires`, GitHub's own spelling of the date, and `expiry_asked`, when skein was told. `repos`
// are the repos ticked on it, whose boxes are the ones that lose it.
//
// `level` is "" when GitHub has not been asked yet (nothing is said), "none" when it named no
// date, "unread" for a date this cannot read (said in GitHub's words), "far" for one more than
// `IDN_WARN_DAYS` days off, "soon" inside them and "expired" from the moment it passes. Days are
// whole days left, rounded down: 7 days exactly is "in 7 days", a second less is "in 6 days".
export function idnExpiryOf(detail, now, repos) {
  const d = detail || {};
  if (!d.expiry_asked) return { level: "", state: "", tone: "", says: "" };
  if (!String(d.expires || "").trim()) return { level: "none", state: "", tone: "", says: "GitHub gives it no expiry date." };
  const at = idnExpiryAt(d.expires);
  if (!Number.isFinite(at)) return { level: "unread", state: "", tone: "", says: `GitHub says it expires ${String(d.expires).trim()}.` };
  const who = (repos || []).length ? `the boxes of ${idnList(repos)}` : "its boxes";
  const renew = "Replace token stores a new one and keeps its ticks.";
  const left = at - now;
  if (left <= 0) {
    const ago = Math.floor(-left / IDN_DAY);
    return {
      level: "expired", state: "Expired", tone: "bad",
      says: `It expired on ${idnDay(at)}, ${ago ? `${idnPlural(ago, "day")} ago` : "less than a day ago"}, so GitHub refuses it and ${who} cannot push with it. ${renew}`,
    };
  }
  const days = Math.floor(left / IDN_DAY);
  if (left <= IDN_WARN_DAYS * IDN_DAY) {
    return {
      level: "soon", state: days ? `Expires in ${idnPlural(days, "day")}` : "Expires within a day", tone: "wait",
      says: `It expires on ${idnDay(at)} at ${idnClock(at)}. After that ${who} cannot push with it. ${renew}`,
    };
  }
  return { level: "far", state: "", tone: "", says: `It expires on ${idnDay(at)}, in ${idnPlural(days, "day")}.` };
}

// One credential of an identity as the screen draws it. `c` is the identity's own entry
// (`id`, `kind`, `repos`, `reads_only`); `detail` is the same id's entry in `credentials`, which a
// write token has and the App and the read token do not. `now` is the time its expiry is counted
// from, in milliseconds. `login` is the identity's account on GitHub, which tells a repo of its own
// from an organisation's (`idnOrgPending`).
export function idnCredential(c, detail, now, login) {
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
      says: "Boxes of this identity read with it and cannot push with it. It is replaced or forgotten under Read-only token, beside the identities.",
    };
  }
  const title = `Token ${(d.label || "").trim() || c.id}`;
  const kind = c.kind === "classic" || d.reaches_all ? "Classic" : "Fine-grained";
  const ticked = repos.length;
  const reach = c.kind === "classic" || d.reaches_all
    ? "It reaches every repo the account can push to"
    : (d.reaches_more || []).length ? `GitHub also lets it push to ${idnPlural(d.reaches_more.length, "repo")} not ticked here` : "";
  const may = `skein may use it for the ${ticked === 1 ? "one repo" : `${ticked} repos`} ticked`;
  const exp = idnExpiryOf(d, now, repos);
  const later = ["far", "none", "unread"].includes(exp.level) ? ` ${exp.says}` : "";
  let state = "Working", tone = "ok", says = `${kind}. ${reach ? `${reach}; ` : ""}${may}.${later}`;
  let link = null;
  if (d.problem) {
    state = "Cannot be used"; tone = "bad"; says = `This token ${d.problem}.`;
  } else if (d.has_token === false) {
    state = "No token stored"; tone = "bad"; says = `${kind}. Its repos are ticked and no token is stored for them, so their boxes cannot push with it. Replace token stores one.`;
  } else if (exp.level === "expired") {
    // Before what GitHub said when it refused it: the date is why.
    state = exp.state; tone = exp.tone; says = `${kind}. ${exp.says}`;
  } else if (d.turned_down) {
    const org = idnOrgToAuthorise(d.turned_down);
    const asked = { login, classic: kind === "Classic" };
    const wait = idnOrgPending(d.turned_down, asked);
    link = idnSsoLink(d.turned_down, d.sso_url, d.sso_asked, now);
    state = org ? `Authorise it for ${org}` : wait ? `Waiting for an ${wait.org} admin, or not given ${wait.slug}` : "Refused by GitHub";
    tone = "bad"; says = idnRefusal(d.turned_down, link ? link.href : "", asked);
    if (!link) says += ` ${IDN_ASKS_AGAIN}`;
  } else if (d.unchecked) {
    state = "Not checked yet"; tone = "wait"; says = `GitHub could not be asked about it when it was saved (${d.unchecked}). skein asks again within twenty minutes.`;
  } else if (exp.level === "soon") {
    state = exp.state; tone = exp.tone; says = `${kind}. ${exp.says}`;
  } else if (d.cannot_read) {
    state = "Working, cannot read CI"; tone = "wait"; says = `${says} It pushes, and its boxes cannot see whether CI passed: ${d.cannot_read}.`;
  }
  return { id: c.id, title, state, tone, says, link, token: true, ticks: true, kind, label: (d.label || "").trim() };
}

// The identities, each as one line: who it commits as, what it holds, how many repos use it, and
// the worst state among its credentials. `filter` narrows by name, login or committer; `now` is
// the time each token's expiry is counted from.
export function idnRows(grants, repos, filter, now) {
  const g = grants || {};
  const details = new Map((g.credentials || []).map(c => [c.id, c]));
  const q = String(filter || "").trim().toLowerCase();
  const order = { bad: 0, wait: 1, ok: 2, dim: 3 };
  return (g.identities || []).map(i => {
    const creds = (i.credentials || []).map(c => idnCredential(c, details.get(c.id), now, i.login));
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
    // Every credential that reached it (`gitgate::Reachable::credentials`), so a repo the App
    // reaches too is still this token's to tick.
    if (r.credential === c.id || (r.credentials || []).includes(c.id) || (all && r.push)) put(r.slug, !!r.push);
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

// The page of 100 to ask GitHub for next for token `credId`, or 0 when the listing says GitHub has
// no more for it (`gitgate::Listing::more`, SKEIN-1669).
export function idnMore(listing, credId) {
  const n = listing && listing.more && listing.more[credId];
  return Number.isInteger(n) && n > 0 ? n : 0;
}

// `listing` with one more page for token `credId` put in (`GET /api/github/repos?identity=&credential=&page=`):
// each repo it names that was not listed is added, one that was is named as reached by this token
// too, and what to ask for next is the page's answer. A new object; `listing` is not changed.
export function idnWithMore(listing, credId, got) {
  const l = listing || { repos: [], notes: [], cut: false, more: {} };
  const repos = (l.repos || []).map(r => ({ ...r, credentials: [...(r.credentials || [r.credential])] }));
  for (const r of (got && got.repos) || []) {
    const had = repos.find(x => idnSame(x.slug, r.slug));
    if (!had) { repos.push({ ...r, credentials: [...(r.credentials || [credId])] }); continue; }
    if (!had.credentials.includes(credId)) had.credentials.push(credId);
    if (r.push && !had.push) had.push = true;
  }
  const more = { ...(l.more || {}) };
  const next = got && got.more && got.more[credId];
  if (Number.isInteger(next) && next > 0) more[credId] = next; else delete more[credId];
  return { ...l, repos, more };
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

// The repos a new token of identity `id` is offered ticks for when it is added: the ones recorded
// under that identity, then what GitHub lists the identity as able to push to. The token is filed
// under the identity the page names (`identity` in the body), so any repo may be ticked; one this
// list does not hold is typed (`idnSlugs`).
export function idnAddOffer(id, repos, listing) {
  const out = [];
  const put = s => { if (s && !out.some(o => idnSame(o, s))) out.push(s); };
  for (const r of repos || []) if (r.identity === id) put(r.slug);
  for (const r of (listing && listing.repos) || []) if (r.push) put(r.slug);
  return out;
}

// The repos typed beside the ticks, as `owner/name` apart by spaces or commas, and the words typed
// that are not one.
export function idnSlugs(typed) {
  const words = String(typed || "").split(/[\s,]+/).filter(Boolean);
  const ok = w => /^[A-Za-z0-9][A-Za-z0-9-]*\/[A-Za-z0-9._-]+$/.test(w);
  return { slugs: words.filter(ok), bad: words.filter(w => !ok(w)) };
}

// The body that adds a token to identity `identity`, or why it cannot be sent yet. `hasToken` is
// whether the token field holds anything: the token itself is read from the field when the request
// is made and nowhere else.
export function idnAddBody({ label = "", repos = [], typed = "", hasToken = false, identity = "" } = {}, taken) {
  const id = idnNewId(label, taken);
  if (!id) return { problem: "Give the token a name, so you can tell it from the others later." };
  if (!hasToken) return { problem: "Paste the token." };
  const more = idnSlugs(typed);
  if (more.bad.length) return { problem: `${more.bad.join(", ")} ${more.bad.length === 1 ? "is" : "are"} not a repo on GitHub. Write each as owner/name.` };
  const all = [...repos];
  for (const s of more.slugs) if (!all.some(a => idnSame(a, s))) all.push(s);
  if (!all.length) return { problem: "Tick at least one repo it is for, or type one as owner/name." };
  return { body: { id, label: label.trim(), repos: all, ...(identity ? { identity } : {}) } };
}

// The body that makes an identity (`was` absent) or edits one, or why it cannot be sent. An edit
// carries only what changed: the route leaves alone a field it is not sent.
export function idnIdentityBody({ name = "", commitName = "", commitEmail = "" } = {}, was) {
  const now = { name: name.trim(), commit_name: commitName.trim(), commit_email: commitEmail.trim() };
  if (!now.name) return { problem: "Give the identity a name, so you can tell it from the others." };
  if (now.commit_email && !/^[^\s<>@]+@[^\s<>@]+$/.test(now.commit_email)) return { problem: `${now.commit_email} is not an email address.` };
  if (!was) return { body: now };
  const had = { name: (was.name || "").trim() || was.id, commit_name: was.commit_name || "", commit_email: was.commit_email || "" };
  const body = Object.fromEntries(Object.entries(now).filter(([k, v]) => v !== had[k]));
  if (!Object.keys(body).length) return { problem: "Nothing is changed." };
  return { body };
}

// What putting the GitHub App under identity `id` would do, said before it is done. `can` is
// whether there is anything to press: the identity does not hold it already.
export function idnApp(id, grants) {
  const g = grants || {};
  const ids = g.identities || [];
  const holds = i => (i.credentials || []).some(c => c.kind === "app");
  const mine = ids.find(i => i.id === id);
  if (!mine || holds(mine)) return { can: false, says: "", button: "" };
  const from = ids.find(holds);
  const name = i => (i.name || "").trim() || i.id;
  if (!String(g.app_id || "").trim()) {
    return { can: true, ready: false, setup: true, button: "Check with GitHub and use it here", offer: "Set up a GitHub App",
      says: `skein has no GitHub App set up on this machine yet. Make one on GitHub, under Settings, Developer settings, GitHub Apps, with Contents, Pull requests and Issues set to read and write and Checks and Actions to read, and generate a private key for it. Then give its App ID and that key here. GitHub is asked whether they belong together before either is kept, and ${name(mine)}'s repos then push through it wherever you install it.` };
  }
  return {
    can: true, ready: true, button: "Use the App here", offer: "Use the GitHub App",
    says: `${name(mine)}'s repos will push through GitHub App ${g.app_id} wherever it is installed on them, with a token as the fallback.`
      + (from ? ` It leaves ${name(from)}, whose repos then push with their tokens alone.` : "")
      + (g.app_problem ? ` It cannot make tokens just now: ${g.app_problem}.` : ""),
  };
}

// The read-only token (SKEIN-1728): one per machine, optional, kept by `POST
// /api/fleet/git-read-token` and forgotten by posting it empty. `read_pat_set` says whether one is
// stored and never what it is; the identity whose boxes read with it is the one whose credentials
// list it as `reads_only`. `forget` is what is said before it is forgotten.
export function idnReadToken(grants) {
  const g = grants || {};
  const holder = (g.identities || []).find(i => (i.credentials || []).some(c => c.reads_only));
  const name = holder ? (holder.name || "").trim() || holder.id : "";
  if (!g.read_pat_set) {
    return { set: false, state: "None stored", tone: "dim", offer: "Add a read-only token", forget: "",
      says: "Optional, and most setups need none. With one, boxes read private repos that no GitHub App or write token of theirs covers. Nothing pushes with it." };
  }
  const whose = name ? `${name}'s boxes` : "Boxes";
  return {
    set: true, state: "Stored", tone: "ok", offer: "Replace token",
    says: `${whose} read with it, and nothing pushes with it. Replacing it changes nothing else.`,
    forget: `Forget the read-only token? Private repos that no GitHub App or write token covers stop being readable to ${name ? whose : "the boxes"}. It is taken back from every box before this answers.`,
  };
}

// The body that sets up the GitHub App from its id and private key (SKEIN-1683), or why it cannot
// be sent. The key is checked only for being one at all; whether it is the App's is GitHub's to
// say, and the server asks. No problem quotes the key.
export function idnAppSetupBody({ appId = "", key = "", identity = "" } = {}) {
  const id = String(appId).trim();
  if (!id) return { problem: "Give the App ID: the number on the App's settings page on GitHub, under About." };
  if (!/^\d{1,20}$/.test(id)) return { problem: `The App ID is a number, as GitHub shows it under About, not ${id}.` };
  const k = String(key);
  if (!k.trim()) return { problem: "Paste the App's private key, or choose the .pem file GitHub gave you." };
  if (!/-----BEGIN [A-Z ]*PRIVATE KEY-----/.test(k)) return { problem: "That is not a private key. Paste the whole .pem file GitHub gave you, from -----BEGIN to -----END, or choose the file." };
  return { body: { app_id: id, key: k, identity } };
}

// Whether the GitHub App is installed anywhere yet, said on its line under the identity that holds
// it (SKEIN-1683). `listing` is what that identity reaches (`GET /api/github/repos?identity=`, the
// App's repos named by the credential "app"), `null` while it is being asked; `failed` is why it
// could not be. `watch` is whether the page keeps asking: until a repo reached through the App
// appears. `link` is the App's install link, when the server has its name.
export function idnAppInstall(grants, listing, failed) {
  const g = grants || {};
  const href = idnSsoUrl(g.app_install_url);
  const link = href ? { href, text: "Install it on GitHub" } : null;
  const through = ((listing && listing.repos) || []).filter(r => (r.credentials || [r.credential]).includes("app"));
  if (through.length) {
    const owners = [...new Set(through.map(r => String(r.slug || "").split("/")[0]).filter(Boolean))];
    return { state: "installed", tone: "ok", watch: false, link: null,
      says: `Installed: it reaches ${idnPlural(through.length, "repo")}${owners.length ? ` of ${owners.join(", ")}` : ""}. Which repos is chosen on GitHub, where it is installed.` };
  }
  const asked = (listing && listing.notes || []).find(n => /^The GitHub App could not be asked/.test(n)) || (failed ? `GitHub could not be asked: ${failed}` : "");
  if (asked) return { state: "unknown", tone: "wait", watch: true, link, says: `${asked}. skein asks again while this is open.` };
  if (listing === null || listing === undefined) return { state: "asking", tone: "dim", watch: true, link, says: "Asking GitHub where it is installed…" };
  return { state: "waiting", tone: "wait", watch: true, link,
    says: link ? "It is not installed on any repo yet. Install it on GitHub on the repos its boxes push to; this line says so when it is."
      : "It is not installed on any repo yet. Install it from its page on GitHub, under Install App; this line says so when it is." };
}

// What "Change" beside repo `r` offers: every identity but the one it has, and what moving does.
export function idnMove(r, grants) {
  const ids = ((grants && grants.identities) || []);
  return {
    options: ids.filter(i => i.id !== r.identity).map(i => ({ id: i.id, name: (i.name || "").trim() || i.id })),
    says: "Its boxes are given the new identity's token within moments, if one is ticked for it. A box that is running commits as before until it restarts.",
  };
}

// The name typed to remove a token: the one its line shows it by, its label, or its id when it has
// none, as the server reads it (`gitgate::credential_removal_refused`). `c` is the token's line
// (`idnCredential`).
export function idnRemoveName(c) {
  return (c && (String(c.label || "").trim() || c.id)) || "";
}

// Whether what was typed is the token's name: Remove is armed by that and nothing else. Spaces
// around it are forgiven, as the server forgives them.
export function idnRemoveArmed(c, typed) {
  const name = idnRemoveName(c);
  return !!name && String(typed || "").trim() === name;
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
        repo: r.id, who: "no identity", tone: "bad", movable: !!r.slug,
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
      movable: true,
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

// The standing grants for a pair of repos (`pairs`, `gitgate::PairGrant`, SKEIN-1702): every box of
// `from` that asks to push to `repo` is let in as it asks. `granted` is the RFC 3339 time it was
// given, for the page to show in the reader's zone; an entry naming no pair is not drawn, since
// there would be nothing a withdrawal could name.
export function idnPairs(grants) {
  return ((grants && grants.pairs) || [])
    .filter(p => p && typeof p.from === "string" && p.from && typeof p.repo === "string" && p.repo)
    .map(p => ({ from: p.from, repo: p.repo, granted: typeof p.granted === "string" ? p.granted : "" }));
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
// deadline. A warning carries the report's own recipe (`renew_recipe`, the check's `fix`), because
// where a token is replaced depends on which one it is: a write token on its own line below, the
// read-only token in its own section, `$GH_TOKEN` and a gh login not on this page at all. One
// sentence for all of them sent three of the four to a Replace token that does not hold them.
export function idnExpiry(health) {
  const t = health && health.token_expiry;
  if (!t || !t.detail) return { tone: "dim", text: "" };
  const cap = s => s[0].toUpperCase() + s.slice(1);
  const detail = cap(t.detail);
  if (t.level === "unsatisfied") {
    const fix = String(t.fix || "").trim().replace(/\.$/, "");
    return { tone: "bad", text: fix ? `${detail}. ${cap(fix)}.` : `${detail}.` };
  }
  if (t.level === "unknown") return { tone: "wait", text: `${detail}.` };
  return { tone: "ok", text: `Expiry: ${t.detail}.` };
}
