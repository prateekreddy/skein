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
  if (c.id === "read") {
    return {
      id: c.id, title: "Read-only token", state: "Reading only, not checked", tone: "dim", token: false, ticks: false, unchecked: true,
      says: "Boxes of this identity read with it and cannot push with it. skein has not asked GitHub about it. It is replaced or forgotten under Read-only token, beside the identities.",
    };
  }
  if (c.reads_only) return idnReadingToken(c, d, now);
  const named = idnTokenName(c, d);
  const title = named.title;
  const kind = c.kind === "classic" || d.reaches_all ? "Classic" : "Fine-grained";
  const ticked = repos.length;
  // The ticks are an allow-list skein keeps: what GitHub would let the token reach beyond them is
  // said, and allowed for nothing here.
  const more = (d.reaches_more || []).length;
  const reach = c.kind === "classic" || d.reaches_all
    ? " It can reach every repo the account can push to; it is allowed only for the ones ticked."
    : more ? ` It can also reach ${more === 1 ? "1 other repo; not allowed for it" : `${more} other repos; not allowed for them`} here.` : "";
  const may = `Allowed for the ${ticked === 1 ? "one repo" : `${ticked} repos`} ticked.`;
  const exp = idnExpiryOf(d, now, repos);
  const later = ["far", "none", "unread"].includes(exp.level) ? ` ${exp.says}` : "";
  let state = "Working", tone = "ok", says = `${kind}. ${may}${reach}${later}`;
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
  return { id: c.id, title, state, tone, says, link, token: true, ticks: true, kind, label: (d.label || "").trim(),
    covers: `covers ${idnPlural(ticked, "repo")}` };
}

// A token stored for reading the repos ticked on it and never to push (`gitgate::save_reading_token`):
// what a box you let read one of them, and not push to it, is given.
function idnReadingToken(c, d, now) {
  const repos = c.repos || [];
  const exp = idnExpiryOf(d, now, repos);
  const may = `For reading only: skein gives it to a box you let read ${repos.length === 1 ? "the repo" : "one of the repos"} ticked, and to no other. Ticking a repo gives it to no box by itself.`;
  let state = "Reading only", tone = "ok", says = `${may}${["far", "none", "unread"].includes(exp.level) ? ` ${exp.says}` : ""}`;
  const more = d.reaches_more || [];
  if (d.problem) {
    state = "Cannot be used"; tone = "bad"; says = `This token ${d.problem}.`;
  } else if (d.has_token === false) {
    state = "No token stored"; tone = "bad"; says = "Its repos are ticked and no token is stored for them. Replace token stores one.";
  } else if (d.reaches_all || more.length) {
    state = "It can push"; tone = "bad";
    says = `GitHub lets this token push to ${d.reaches_all ? "every repo its account can push to" : more.join(", ")}, so skein gives it to no box. Replace it with a fine-grained token with Contents: Read-only.`;
  } else if (d.turned_down && exp.level !== "expired") {
    state = "Refused by GitHub"; tone = "bad"; says = `Boxes cannot read with it: ${d.turned_down}. Replace token stores a new one. skein asks GitHub about it again every twenty minutes.`;
  } else if (exp.level === "expired" || exp.level === "soon") {
    state = exp.state; tone = exp.tone;
    says = exp.level === "expired" ? "It has expired, so boxes cannot read with it. Replace token stores a new one." : `${may} It expires soon: ${idnShortDate(idnExpiryAt(d.expires), now)}.`;
  }
  return { id: c.id, title: idnTokenName(c, d).title, state, tone, says, link: null, token: true, ticks: true, reading: true, kind: "Fine-grained",
    label: (d.label || "").trim(), covers: `reads ${idnPlural(repos.length, "repo")}` };
}

// The identities, each as one line: who it commits as, what it holds, how many repos use it, and
// the worst state among its credentials. `filter` keeps an identity whose name, login or committer
// holds it, one with a token whose name holds it, and one a repo in skein uses whose name or
// `owner/name` holds it. A repo on neither GitHub nor this machine alone uses none, whatever its
// record says. `now` is the time each token's expiry is counted from.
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
    const mine = (repos || []).filter(r => r.identity === i.id && (r.slug || r.machine_only));
    const used = mine.length;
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
      // Only a token skein never asks GitHub about is not known to work.
      state: !creds.length ? "Nothing stored" : creds.every(c => c.unchecked) ? "Not checked" : worst.tone === "ok" || worst.tone === "dim" ? "Working" : worst.state,
      tone: !creds.length || creds.every(c => c.unchecked) ? "dim" : worst.tone === "dim" ? "ok" : worst.tone,
      creds,
      // What else the filter reads: each token's names, and each repo using it.
      also: [...(i.credentials || []).flatMap(c => [details.get(c.id)?.label || "", c.id === "read" || c.kind === "app" ? "" : idnTokenName(c, details.get(c.id)).name]),
        ...mine.flatMap(r => [r.id, r.slug || ""])].filter(Boolean),
    };
  }).filter(r => !q || [r.name, r.id, r.login, r.who, ...r.also].some(s => String(s).toLowerCase().includes(q)));
}

// The repos one token can be ticked for, a page at a time: the ones ticked now, the ones GitHub
// listed as reached by this token (every repo the identity can push to, for a classic token, which
// reaches them all), and the ones its last check found it reaching. Ticked ones first, then by
// name. Each says how many boxes its repo has here, or that the token can only read it. `owner`,
// `{ identity, grants }`, is the identity the token is under: a repo in skein that uses another
// identity says so, since a box uses only its repo's own identity's tokens (SKEIN-1986).
export function idnTicks(c, detail, listing, repos, boxes, query, page, owner) {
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
  // One for reading only is not among the tokens GitHub was asked what they reach. Every repo known
  // here is offered, and GitHub is asked about one as it is ticked.
  if (c.reads_only) {
    for (const r of repos || []) if (r.slug) put(r.slug, true);
    for (const r of (listing && listing.repos) || []) put(r.slug, true);
  }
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
    const elsewhere = owner && here && here.identity !== owner.identity;
    return {
      slug: r.slug, on, can: on || r.push,
      note: !r.push && !on ? "read only"
        : elsewhere ? (here.identity ? `${here.id} uses ${idnIdentityName(owner.grants, here.identity)}` : `${here.id} has no identity`)
        : n ? idnPlural(n, "box", "boxes") : here && boxes ? "no box" : "",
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
// is made and nowhere else. `reading` stores it for reading its repos and never to push.
export function idnAddBody({ label = "", repos = [], typed = "", hasToken = false, identity = "", reading = false } = {}, taken) {
  const id = idnNewId(label, taken);
  if (!id) return { problem: "Give the token a name, so you can tell it from the others later." };
  if (!hasToken) return { problem: "Paste the token." };
  const more = idnSlugs(typed);
  if (more.bad.length) return { problem: `${more.bad.join(", ")} ${more.bad.length === 1 ? "is" : "are"} not a repo on GitHub. Write each as owner/name.` };
  const all = [...repos];
  for (const s of more.slugs) if (!all.some(a => idnSame(a, s))) all.push(s);
  if (!all.length) return { problem: "Tick at least one repo it is for, or type one as owner/name." };
  return { body: { id, label: label.trim(), repos: all, ...(identity ? { identity } : {}), ...(reading ? { reads_only: true } : {}) } };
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
// list it as `read`. `forget` is what is said before it is forgotten.
export function idnReadToken(grants) {
  const g = grants || {};
  const holder = (g.identities || []).find(i => (i.credentials || []).some(c => c.id === "read"));
  const name = holder ? (holder.name || "").trim() || holder.id : "";
  if (!g.read_pat_set) {
    return { set: false, state: "None stored", tone: "dim", offer: "Add a read-only token", forget: "",
      says: "Optional, and most setups need none. With one, boxes read private repos that no GitHub App or write token of theirs covers. Nothing pushes with it." };
  }
  const whose = name ? `${name}'s boxes` : "Boxes";
  return {
    set: true, state: "Stored, not checked", tone: "dim", offer: "Replace token",
    says: `${whose} read with it, and nothing pushes with it. skein has not asked GitHub about it, so a wrong one shows only when a box cannot read a private repo. Replacing it changes nothing else.`,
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
// on this token and on no other token of its identity. `identity` is the identity's own entry;
// `boxes` is null until the list has been read.
export function idnRemoval(c, identity, repos, boxes) {
  if (c.reads_only) {
    return { lines: [], bare: [], button: "Remove token",
      says: `Boxes you let read ${(c.repos || []).join(", ")} and not push there stop reading it, unless another token of this identity can. No box loses push access.`,
      notes: ["The token is deleted from this machine and taken back from every box before this answers. It stays valid on GitHub until you delete it there."] };
  }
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
    : only.length ? boxes ? "No box pushes with this token now." : "skein is still reading which boxes push with this token." : "Every repo ticked on it is also ticked on another token of this identity, so no box loses push access.";
  const notes = [
    idle.length && boxes ? `${idle.join(", ")} ${idle.length === 1 ? "has" : "have"} no box here; a box made for ${idle.length === 1 ? "it" : "them"} later would have nothing to push with.` : "",
    kept.length ? `${kept.join(", ")} ${kept.length === 1 ? "stays" : "stay"} ticked on another token.` : "",
    app && only.length ? "This identity also holds the GitHub App: a repo the App is installed on keeps pushing through it." : "",
    "The token is deleted from this machine and taken back from every box before this answers. It stays valid on GitHub until you delete it there.",
  ].filter(Boolean);
  // The repos in skein that use this identity and would be left with no token: what is said once
  // it is removed.
  const bare = app ? [] : (repos || []).filter(r => r.identity === (identity && identity.id) && only.some(s => idnSame(s, r.slug))).map(r => r.id);
  return { says, lines, notes, bare, button: lines.length ? `Remove it, and ${idnPlural(lines.length, "box", "boxes")} stop${lines.length === 1 ? "s" : ""} pushing` : "Remove token" };
}

// The access given to a box for a while, each with how long is left, and what the box may do with
// the repo: read it only, or push to it. `expires` is the grant's
// own RFC 3339 time, absent for one kept until it is ended.
export function idnGrants(grants, now) {
  return ((grants && grants.grants) || []).map(g => {
    const at = Date.parse(g.expires || "");
    let left = "Until you end it";
    if (Number.isFinite(at)) {
      const min = Math.round((at - now) / 60000);
      left = min <= 0 ? "Ended; it goes at the next refresh" : min < 90 ? `${min} min left` : min < 2880 ? `${Math.round(min / 60)} h left` : `${Math.round(min / 1440)} days left`;
    }
    return { box: g.box, repo: g.repo, left, may: g.reads_only ? "may read, and not push to," : "may push to" };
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


// ---------- names, dates and plain sentences ----------

// An identity's name by its id, as every sentence says it: the owner's name for it, else its id.
export function idnIdentityName(grants, id) {
  const i = ((grants && grants.identities) || []).find(x => x.id === id);
  return i ? (i.name || "").trim() || i.id : String(id || "");
}

// What a token is called. The name its owner gave it; or, for a token whose name is only a repo's
// (a token added from a repo card was filed under that repo, as `acme/api` or `acme-api`), "for"
// that repo, so the repo is not mistaken for the token's only one. `title` heads its line, `name`
// goes in a menu and `ref` in a sentence.
export function idnTokenName(c, detail) {
  const label = String((detail || {}).label || "").trim();
  const id = String((c && c.id) || "");
  const repos = (c && c.repos) || [];
  const slugLike = /^[A-Za-z0-9][A-Za-z0-9-]*\/[A-Za-z0-9._-]+$/.test(label);
  const fromId = !label || idnSame(label, id) ? repos.find(s => idnSame(String(s).replace("/", "-"), id)) : "";
  const slug = slugLike ? label : fromId || "";
  if (slug) return { title: `Token for ${slug}`, name: `for ${slug}`, ref: `the token for ${slug}` };
  const n = label || id;
  return { title: `Token ${n}`, name: n, ref: `token ${n}` };
}

const IDN_MON = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
// A moment as a short date in this browser's own time zone: "26 Dec", with the year when it is not
// `now`'s.
export function idnShortDate(at, now) {
  const d = new Date(at);
  const year = Number.isFinite(now) && new Date(now).getFullYear() !== d.getFullYear() ? ` ${d.getFullYear()}` : "";
  return `${d.getDate()} ${IDN_MON[d.getMonth()]}${year}`;
}

const idnCap = s => (s ? s[0].toUpperCase() + s.slice(1) : s);
// A server's sentence with its pointer to this page taken off ("— tick one under Settings → GitHub
// identities"): the reader is on it.
export function idnHere(text) {
  return String(text || "")
    .replace(/\s*[—–]\s*[^—–]*?\bunder Settings → GitHub identities\b[^.]*/g, "")
    .replace(/,?\s*under Settings → GitHub identities/g, "")
    .trim();
}

// ---------- the repos table ----------

// One row per repo in skein: the identity it uses, the token it pushes with, and what is wrong, if
// anything, with the one button that fixes it. The Needs attention list and the Status column are
// both read from this, so the two never disagree.
//
// `probe` is the last "Check all now" (`POST /api/fleet/git-probe`, `gitgate::ProbeResult`, by repo
// id), or null. A repo's token is the one the owner chose for it (`Repo::token`) while that one is
// still ticked for it, else the first of its identity's tokens ticked for it: the one the server
// hands its boxes (`gitgate::tokens_ticked_for`).
//
// `status.fix.kind` is what the button does: "pick" an identity in the row, "add" a token for the
// repo under its identity, "replace" a token, or "switch" the repo to identity `to`. `status.also` is
// a second button beside it: "none", for a repo not chosen for, sets it to no identity.
//
// `none` is a repo the owner set to no identity (`Repo::no_identity`, SKEIN-2031), which is nothing
// to fix: its Status is quiet, and Needs attention leaves it out.
export const IDN_NONE = "__none";
// What a page says while skein cannot read its identities (`git-grants`'s `identities_unread`, and
// `identities` null beside it): the server's words, naming the file and what to do. "" while it can.
// It is not the same as having none, so nothing drawn from the list may be said meanwhile.
export const idnUnread = grants => cannotRead(grants && grants.identities_unread);
// The same for the write access given to boxes (`grants_unread`, with `grants` null), and for the
// standing grants for a pair of repos (`pairs_unread`, with `pairs` null).
export const idnGrantsUnread = grants => cannotRead(grants && grants.grants_unread);
export const idnPairsUnread = grants => cannotRead(grants && grants.pairs_unread);
// What any page says of a file skein cannot read, from the server's `{ says, fix }`
// (`state::locks::Unread`); "" for none.
export function cannotRead(u) {
  if (!u || !u.says) return "";
  const fix = String(u.fix || "").trim();
  return `${idnCap(u.says)}.${fix ? ` To mend it, ${fix}.` : ""}`;
}
// A repo recorded under an identity that is not among `ids` any more: what its Status and its own
// page both say. `null` for one whose identity is there, or that has none.
export function idnRepoGone(rec, ids) {
  if (!rec || !rec.identity || ids.some(i => i.id === rec.identity)) return null;
  return { short: "Identity gone", says: `Its identity ${rec.identity} no longer exists, so its boxes get no GitHub token. Pick another, or No identity.` };
}
export function idnTable(grants, repos, boxes, now, probe) {
  const ids = (grants && grants.identities) || [];
  const details = new Map(((grants && grants.credentials) || []).map(c => [c.id, c]));
  const unread = !!idnUnread(grants);
  const failed = new Map((Array.isArray(probe) ? probe : []).filter(p => !p.ok).map(p => [p.repo, p.detail]));
  const writes = i => (i.credentials || []).filter(c => c.kind !== "app" && !c.reads_only);
  const ticked = (i, slug) => writes(i).filter(c => (c.repos || []).some(s => idnSame(s, slug)));
  return (repos || []).map(r => {
    const slug = r.slug || "";
    const count = (boxes || []).filter(b => b.repo === r.id).length;
    const row = { repo: r.id, slug, boxes: count, identity: r.identity || "", identityName: "", app: false, token: "", tokenName: "", tokens: [], others: [], options: [], none: false, status: null };
    // Every identity, each marked when it has nothing allowed for this repo: a token's ticks are an
    // allow-list skein keeps, whatever GitHub would let the token reach.
    row.options = ids.map(x => {
      const name = (x.name || "").trim() || x.id;
      const allowed = ticked(x, slug).length > 0 || (x.credentials || []).some(c => c.kind === "app");
      return { id: x.id, name, allowed, label: allowed || !slug ? name : `${name} — not allowed for ${r.id}` };
    });
    const ok = { tone: "ok", short: "", says: "", fix: null };
    if (!slug) { row.status = { tone: "dim", short: "Not on GitHub", says: "", fix: null }; return row; }
    // The identities cannot be read: the one recorded is named by its id, and whether it is there or
    // works is not known. The page says why, once.
    if (unread && r.identity) {
      row.unread = true;
      row.options = [{ id: r.identity, name: r.identity, allowed: true, label: r.identity }];
      row.status = { tone: "dim", short: "Not known", says: "skein cannot read your GitHub identities, so it cannot say whether this works. The repo keeps its identity.", fix: null };
      return row;
    }
    const i = ids.find(x => x.id === r.identity);
    const pick = { kind: "pick", label: "Pick identity", repo: r.id };
    if (!i) {
      const asked = (r.identity_candidates || []).length;
      const none = { kind: "none", label: "No identity", repo: r.id };
      row.identity = "";
      row.none = !r.identity && !!r.no_identity;
      const gone = idnRepoGone(r, ids);
      row.status = gone
        ? { tone: "bad", short: gone.short, fix: pick, also: none, says: gone.says }
        : row.none
        ? { tone: "dim", short: "No GitHub access", fix: null, says: "Set to No identity: its boxes get no GitHub token." }
        : { tone: "wait", short: "Not chosen yet", fix: pick, also: none,
          says: `${asked ? `${asked} identities can reach it. ` : ""}Until you choose, its boxes get no GitHub token: no push, no gh and no private repos. Pick an identity, or No identity if they need no GitHub access.` };
      return row;
    }
    row.identityName = (i.name || "").trim() || i.id;
    row.app = (i.credentials || []).some(c => c.kind === "app");
    // The tokens the menu offers: the identity's own that are allowed for it (ticked), and apart
    // from them the rest of its tokens, which it can be allowed on.
    const menu = c => ({ id: c.id, name: idnTokenName(c, details.get(c.id)).name, repos: (c.repos || []).length });
    row.tokens = ticked(i, slug).map(menu);
    row.others = writes(i).filter(c => !(c.repos || []).some(s => idnSame(s, slug))).map(menu);
    const allowed = ticked(i, slug);
    const mine = allowed.find(c => c.id === r.token) || allowed[0];
    // Another identity with a token ticked for it, for a repo whose own has none that works.
    const other = ids.filter(x => x.id !== i.id).map(x => ({ x, c: ticked(x, slug)[0] })).find(o => o.c);
    const otherName = other ? (other.x.name || "").trim() || other.x.id : "";
    if (mine) {
      const d = details.get(mine.id) || {};
      const name = idnTokenName(mine, d);
      row.token = mine.id;
      row.tokenName = name.name;
      const cred = idnCredential(mine, d, now, i.login);
      const exp = idnExpiryOf(d, now, []);
      const replace = { kind: "replace", label: "Replace token", identity: i.id, cred: mine.id };
      const at = idnExpiryAt(d.expires);
      const also = other ? ` Or switch it to ${otherName}, whose ${idnTokenName(other.c, details.get(other.c.id)).ref} is ticked for it.` : "";
      if (row.app) row.status = ok;
      else if (cred.tone === "bad") {
        const why = exp.level === "expired" ? `expired on ${idnShortDate(at, now)}`
          : d.has_token === false ? "has no token stored"
          : d.problem ? "cannot be used" : "is refused by GitHub";
        row.status = { tone: "bad", short: exp.level === "expired" ? "Token expired" : d.has_token === false ? "No token stored" : "Token refused",
          says: `${idnCap(name.ref)} of ${row.identityName} ${why}.${also}`, fix: replace };
      } else if (exp.level === "soon") {
        const days = Math.floor((at - now) / IDN_DAY);
        row.status = { tone: "wait", short: days ? `Expires in ${idnPlural(days, "day")}` : "Expires today",
          says: `${idnCap(name.ref)} expires ${days ? `in ${idnPlural(days, "day")}` : "today"} (${idnShortDate(at, now)}). Boxes using it lose GitHub access then.`, fix: replace };
      } else if (failed.has(r.id)) {
        row.status = { tone: "bad", short: "Push check failed", says: `${idnHere(idnRefusal(failed.get(r.id))).replace(/\.?$/, ".")}`, fix: replace };
      } else row.status = ok;
      return row;
    }
    if (row.app) {
      row.status = failed.has(r.id) ? { tone: "bad", short: "Push check failed", says: `${idnHere(failed.get(r.id)).replace(/\.?$/, ".")}`, fix: null } : ok;
      return row;
    }
    const spare = row.others[0];
    row.status = spare
      ? { tone: "bad", short: "No token", says: `No token of ${row.identityName} is allowed for it, so its boxes cannot push.`,
        fix: { kind: "allow", label: `Allow on ${spare.name}`, repo: r.id, identity: i.id, slug, cred: spare.id } }
      : other
      ? { tone: "bad", short: "No token", says: `${row.identityName} has no token for it. ${otherName} has one.`,
        fix: { kind: "switch", label: `Switch to ${otherName}`, repo: r.id, to: other.x.id } }
      : { tone: "bad", short: "No token", says: `${row.identityName} has no token for it, so its boxes cannot push.`,
        fix: { kind: "add", label: "Add token", repo: r.id, identity: i.id, slug } };
    return row;
  });
}

// The rows of `idnTable` the filter keeps: a repo whose name or `owner/name` holds it, or whose
// identity or token is named so.
export function idnTableFilter(rows, filter) {
  const q = String(filter || "").trim().toLowerCase();
  if (!q) return rows || [];
  return (rows || []).filter(r => [r.repo, r.slug, r.identity, r.identityName, r.tokenName].some(s => String(s || "").toLowerCase().includes(q)));
}

// The Needs attention list: one row per thing to fix, from the same table. A problem with a token
// is one row naming every repo it holds up, and any other problem is one row per repo; `boxes` is
// how many boxes those repos have. `health` adds the expiry of a credential this page does not
// hold ($GH_TOKEN, the gh login), which the server's health report reads (`idnHealthRow`).
export function idnAttention(table, grants, health, now) {
  const out = [];
  for (const r of table || []) {
    const s = r.status;
    if (!s || s.tone === "ok" || s.tone === "dim") continue;
    const key = s.fix && s.fix.kind === "replace" ? `cred:${s.fix.cred}` : `repo:${r.repo}`;
    const had = out.find(o => o.key === key);
    if (had) { had.repos.push(r.repo); had.boxes += r.boxes; continue; }
    out.push({ key, repos: [r.repo], boxes: r.boxes, tone: s.tone, says: s.says, fix: s.fix, ...(s.also ? { also: s.also } : {}) });
  }
  const h = idnHealthRow(health, grants, now);
  if (h) out.push(h);
  return out;
}

// The health report's expiry line (`token_expiry`) as one short row, when it warns of a credential
// this page does not hold: one it does (a stored token, named by its label or its repos) is read
// from the token's own entry instead, by `idnTable`. Null when there is nothing to say. Its button
// shows the report's own recipe, since such a credential is renewed outside skein.
export function idnHealthRow(health, grants, now) {
  const t = health && health.token_expiry;
  if (!t || !(t.level === "unsatisfied") || !t.detail) return null;
  const detail = String(t.detail).trim();
  const low = detail.toLowerCase();
  for (const c of (grants && grants.credentials) || []) {
    const i = ((grants && grants.identities) || []).find(x => (x.credentials || []).some(y => y.id === c.id));
    const own = i && (i.credentials || []).find(y => y.id === c.id);
    const names = [String(c.label || "").trim(), ((own && own.repos) || c.repos || []).join(", ")].filter(Boolean);
    if (names.some(n => low.startsWith(n.toLowerCase()))) return null;
  }
  const m = /^(.+?) (?:expired (\d+) days? ago|expires (today|TODAY)|expires in (\d+) days?|expires in (\d+) day\(s\)|expired (\d+) day\(s\) ago), on (\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(?: UTC)?)/.exec(detail);
  const fix = String(t.fix || "").trim();
  const recipe = fix ? { kind: "recipe", label: "How to renew", text: `${idnCap(fix.replace(/\.$/, ""))}.` } : null;
  if (!m) return { key: "health", repos: [], boxes: 0, tone: "bad", says: `${idnCap(detail.split(/\. /)[0].replace(/\.$/, ""))}.`, fix: recipe };
  const at = idnExpiryAt(m[7]);
  const when = Number.isFinite(at) ? ` (${idnShortDate(at, now)})` : "";
  const gone = m[2] || m[6];
  const left = m[4] || m[5];
  const says = gone ? `${m[1]} expired${when}. Boxes that use it have no GitHub access.`
    : `${m[1]} expires ${left ? `in ${idnPlural(+left, "day")}` : "today"}${when}. Boxes that use it lose GitHub access then.`;
  return { key: "health", repos: [], boxes: 0, tone: "bad", says, fix: recipe };
}

// What "Check all now" found (`POST /api/fleet/git-probe`): a sentence for the notice. Each repo that
// failed is shown in the table and the Needs attention list (`idnTable`'s `probe`).
export function idnProbe(list) {
  const all = Array.isArray(list) ? list : [];
  const bad = all.filter(p => !p.ok);
  if (!all.length) return { tone: "dim", text: "There is no repo on GitHub to check." };
  if (!bad.length) return { tone: "ok", text: all.length === 1 ? "GitHub would let a box push to the one repo." : `GitHub would let a box push to each of the ${all.length} repos.` };
  return { tone: "bad", text: `${idnPlural(bad.length, "repo")} of ${all.length} failed the push check. ${bad.length === 1 ? "It is" : "They are"} under Needs attention.` };
}

// ---------- changing which identity or token a repo uses ----------

// What a tick on a token of identity `identity` does for repo `slug` (SKEIN-1986). A box uses only
// its own repo's identity's tokens, so a tick under another identity changes nothing for a repo in
// skein until the repo is switched: said, with the switch offered. A repo that is not in skein has
// no boxes of its own, and a box of another repo gets nothing by the tick alone: said, with nothing
// to switch. `reading` is a token for reading only, which goes to no box by a tick either. Null when
// the tick takes effect.
export function idnTickEffect(identity, slug, repos, grants, reading) {
  const here = (repos || []).find(r => idnSame(r.slug, slug));
  if (reading || !here) {
    const why = reading ? "" : `${slug} is not a repo in skein, so no box gets the token by this alone. `;
    return { repo: "", to: "", button: "",
      says: `${why}A box of ${idnIdentityName(grants, identity)} gets it once it asks for ${slug} and you allow it in the Inbox.` };
  }
  if (here.identity === identity) return null;
  const mine = idnIdentityName(grants, identity);
  const known = ((grants && grants.identities) || []).some(i => i.id === here.identity);
  return {
    repo: here.id, to: identity, button: `Switch ${here.id} to ${mine}`,
    says: known ? `${here.id} uses ${idnIdentityName(grants, here.identity)}, so this tick does nothing until ${here.id} switches to ${mine}.`
      : here.no_identity && !here.identity ? `${here.id} is set to No identity, so this tick does nothing until it uses ${mine}.`
      : `${here.id} has no identity yet, so this tick does nothing until it uses ${mine}.`,
  };
}

// What makes repo `slug` push with token `to` of identity `identity`: tick it there first when it
// is not yet allowed for the repo (`tick`, a `POST /api/fleet/git-credentials` body), then record it
// as the repo's token (`POST /api/repos/<id>/settings` with `token`). No other token is unticked:
// the allow-list shrinks only when the owner unticks (the owner's decision of 2026-12-21). `kept`
// names the identity's other tokens still allowed for the repo, which it no longer uses.
export function idnPickToken(grants, identity, slug, to) {
  const i = ((grants && grants.identities) || []).find(x => x.id === identity);
  const details = new Map(((grants && grants.credentials) || []).map(c => [c.id, c]));
  const creds = ((i && i.credentials) || []).filter(c => c.kind !== "app" && !c.reads_only);
  const want = creds.find(c => c.id === to);
  if (!want) return { problem: "That token is not under this repo's identity." };
  const on = (want.repos || []).some(s => idnSame(s, slug));
  return {
    tick: on ? null : idnTickBody(want, details.get(want.id), slug, true).body,
    token: to,
    name: idnTokenName(want, details.get(want.id)).ref,
    kept: creds.filter(c => c.id !== to && (c.repos || []).some(s => idnSame(s, slug))).map(c => idnTokenName(c, details.get(c.id)).ref),
  };
}

// The body that renames a token and changes nothing else, or why it cannot be sent.
export function idnRenameBody(c, detail, label) {
  const now = String(label || "").trim();
  if (!now) return { problem: "Give it a name." };
  if (now === String((detail || {}).label || "").trim()) return { problem: "Nothing is changed." };
  return { body: { id: c.id, label: now, repos: c.repos || [] } };
}

// What choosing identity `to` in repo `repo`'s Identity menu offers, before anything is sent. An
// identity with a token allowed for the repo (or the App) is switched to at once (`now`); one with
// none offers to allow the repo on one of its tokens and switch, or to add a token for it.
export function idnSwitchOffer(row, to, grants) {
  const opt = ((row && row.options) || []).find(o => o.id === to);
  if (!opt) return null;
  if (opt.allowed) return { now: true };
  const i = ((grants && grants.identities) || []).find(x => x.id === to);
  const details = new Map(((grants && grants.credentials) || []).map(c => [c.id, c]));
  const tokens = ((i && i.credentials) || []).filter(c => c.kind !== "app" && !c.reads_only)
    .map(c => ({ id: c.id, name: idnTokenName(c, details.get(c.id)).name, ref: idnTokenName(c, details.get(c.id)).ref }));
  return {
    now: false, to, tokens,
    says: tokens.length ? `${opt.name} has no token allowed for ${row.repo}. Allow ${row.repo} on ${opt.name}'s ${tokens[0].ref}?`
      : `${opt.name} has no token yet. Add one for ${row.repo}, then switch.`,
  };
}
