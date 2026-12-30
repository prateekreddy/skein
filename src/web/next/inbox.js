// ---------- the Inbox (SKEIN-1589) ----------
//
// The list beside the item open in it, and at the foot what was sent last. The list has four groups
// (SKEIN-2085), each box in one of them at most: Needs you; Finished, waiting for you; Silent; and
// Working now. Which rows are items, which boxes are in which group, what each answer sends and what
// was decided today are cockpit/src/inbox.mjs; this draws them and sends.
//
// The list (`.ilist`), the item (`#inboxdetail`) and the sent line (`#inboxsent`) are drawn apart,
// each into its own element. In a narrow window the item opens as a panel over the list (screen 16),
// and on a phone it covers it, with its answers at the foot of the screen (phone.css).
// With nothing waiting and nothing open the list is the page, and says so (screen 14).
const IB = {
  sel: null,            // the selected item's key
  gone: "",             // the key of a selected item that went away; nothing is selected until the person picks one
  left: "",             // in a narrow window, the key of an ask that went away while it was open over the list, which the list says
  open: false,          // whether the item is open as a panel over the list (narrow window)
  moved: false,         // the page selected the item shown, after an answer or a delete; no digit answers it until the person chooses it
  movedAt: 0,           // when it did, for a press meant for the item before (IB_PRESS_MS)
  lists: { asks: null, packages: null, writes: null, rules: null, disks: null },
  listsAt: 0,
  listsFor: "",         // the request ids the lists were last read for
  steps: new Map(),     // item key -> { stamp, reading, steps, note }: what led up to it, as last read
  sending: "",          // the key of the item whose answer is on its way
  said: "",             // what the last answer's refusal said, shown on its item
  typed: typedWords("skein.inbox.typed"), // item key -> the reply being written, kept across redraws and a reload of this tab
  picks: new Map(),     // item key -> { picks: {i: [labels]}, typed: {i: words} } of a question dialog's form
  days: new Map(),      // item key -> what its field of days holds, for access to another repo; "1" until it is changed
  whole: new Set(),     // `<item key>/<field>` of each long field of an ask that is shown whole
  restart: null,        // { key, name, plan, asking, busy }: a box's Restart asked or under way
  sent: null,           // what was sent last, `inboxSentSays`'s answer, until it is closed
  onScreen: false,      // whether this page has told the server the Inbox is on screen (`ibVisit`)
  since: null,          // when the visit before this one ended, in ms on this page's clock; null in the first
  looked: new Set(),    // the new items the person has been at since, by `ibMark`
  stillTimer: 0,        // a redraw for when a changed card has stood still (INBOX_STILL_MS)
};
// A time on a card, in the reader's own clock: 10:05.
const ibWhen = iso => localStamp(iso, true);
const ibEl = document.getElementById("inbox");
const ibList = document.getElementById("inboxlist");
const ibDetail = document.getElementById("inboxdetail");

// Markdown a box wrote — a question, a plan, its last message — under the Inbox's own rules
// (SKEIN-2028, cockpit/src/links.mjs): raw HTML escaped, a link followed only to an absolute http,
// https or mailto address and drawn with that address beside it, an image never loaded. A marked
// instance of its own, so the files pane's rules and these never mix.
const ibMarked = new marked.Marked(inboxMarkedOptions(document.baseURI));
const ibMd = text => `<div class="idmd">${ibMarked.parse(String(text || ""))}</div>`;
const ibMdLine = text => ibMarked.parseInline(String(text || ""));

// Reads overlap: an answer sent reads the lists again while the stream's next read is already on
// its way, and under load the older one can answer last. Each read takes a number as it is sent,
// and an answer older than one already drawn is dropped, so a stale list never undoes a newer one:
// a record put back missing took a write request's link away until the next read (SKEIN-1791).
let ibListsSent = 0, ibListsDrawn = 0;
async function loadInboxLists() {
  const ticket = ++ibListsSent;
  const [asks, packages, grants, rules, disks, health] = await Promise.all([
    readJson("/api/fleet/asks").catch(() => null),
    readJson("/api/fleet/substrate").catch(() => null),
    readJson("/api/fleet/git-grants").catch(() => null),
    readJson("/api/fleet/rule-asks").catch(() => null),
    readJson("/api/fleet/disk-asks").catch(() => null),
    // Whether a login is live and which boxes wait at the sign-in screen (cockpit/src/login.mjs);
    // a dead login's item is the queue's row.
    readJson("/api/health").catch(() => null),
  ]);
  if (ticket < ibListsDrawn) return;
  ibListsDrawn = ticket;
  // The rail counts what the Inbox lists, so a login that died or came back is counted there too.
  if (health && typeof health === "object") { NX.health = health; renderRail(); }
  if (Array.isArray(asks)) IB.lists.asks = asks;
  if (Array.isArray(rules)) IB.lists.rules = rules;
  if (Array.isArray(disks)) IB.lists.disks = disks;
  if (Array.isArray(packages)) IB.lists.packages = packages;
  if (grants && Array.isArray(grants.requests)) IB.lists.writes = grants.requests;
  if (grants && Array.isArray(grants.identities)) IB.lists.identities = grants.identities;
  // Ones read before cannot be chosen while skein cannot read them, so none is offered.
  else if (idnUnread(grants)) IB.lists.identities = null;
  IB.listsAt = Date.now();
  renderInbox();
}

// The queue's dead logins first, then its other items (`loginsAndItems`, cockpit/src/login.mjs): one
// read, the one the headline's standing was derived from.
const ibItems = () => loginsAndItems(NX.queue, inboxItems(NX.queue), NX.health, localStamp);
// The four groups, as they are now (`inboxBoxes`), and every item in the order they are listed.
function ibGroups() {
  const needs = ibItems();
  return { needs, ...inboxBoxes({ rows: NX.queue, rowsAt: NX.queueAt, boxes: NX.boxes, boxesAt: NX.boxesAt, jobs: NX.jobs,
    needs, dotOf: s => railDot(s, groupOf), labelOf, now: Date.now() }) };
}
const ibListed = g => [...g.needs, ...g.finished, ...g.silent, ...g.working];
// What the page opens by itself: never a box that is only working.
const ibWaiting = g => [...g.needs, ...g.finished, ...g.silent];
const ibAt = i => i.source === "turn" ? i.at : NX.queueAt;
const ibSelected = items => items.find(i => i.key === IB.sel) || null;
// An age on the page carries the two numbers it is made of — `age_secs` as observed, and when the
// page received it — so `tickAges` can re-draw the words alone, every second, with nothing else
// re-rendered: a quiet fleet sends no event, and an age that moved only on an event said the age of
// the last one for ever (SKEIN-1764). Only the text changes, so focus and an open menu stay put.
const agedSpan = (secs, at, cls) => `<span class="${cls}" data-age-secs="${esc(String(secs))}" data-age-at="${esc(String(at))}">`
  + `${esc(ibAgeWords(cls)(secs, Date.now() - at))}</span>`;
// An age says how long ago, and one of class `agefor` how long: "no word for 47 min".
const ibAgeWords = cls => (/\bagefor\b/.test(cls) ? ageFor : ageNow);
function tickAges() {
  if (document.hidden) return;
  for (const el of document.querySelectorAll("[data-age-at]")) {
    const text = ibAgeWords(el.className)(Number(el.dataset.ageSecs), Date.now() - Number(el.dataset.ageAt));
    if (el.textContent !== text) el.textContent = text;
  }
}
setInterval(tickAges, 1000);
// How long after the page moved to the next item a press on it is taken for the end of a double press
// on the one before: the next item's answers are drawn where the last one's were. With a mouse the
// browser counts the presses at one spot, so there only a second one is, and Send then Dismiss is two
// presses that were meant.
const IB_PRESS_MS = 700;
const ibNarrow = () => window.matchMedia("(max-width: 900px)").matches;

// The headline and the tab title are the server's standing, never a count of the rows (SKEIN-1961).
function ibHeadline(finished) {
  const h = inboxHeadline(NX.standing, finished);
  document.title = h.count ? `(${h.count}) skein` : "skein";
  document.getElementById("inboxsub").textContent = h.sub;
}

function renderInbox() {
  const groups = ibGroups();
  const items = groups.needs;
  const all = ibListed(groups);
  // A Restart being asked goes with its item.
  if (IB.restart && IB.restart.asking && !all.some(i => i.key === IB.restart.key)) IB.restart = null;
  ibHeadline(groups.finished.length);
  // A request whose record is not in hand has nothing to press, so the lists are read again when
  // the set of requests changes, and at most every 20 seconds besides.
  const ids = items.filter(i => i.id).map(i => i.key).join(" ");
  const newSet = ids !== IB.listsFor;
  if (newSet || Date.now() - IB.listsAt > 20000) {
    IB.listsFor = ids;
    IB.listsAt = Date.now();
    loadInboxLists();
  }
  // What led up to each of the first few items is read while the list is on screen, so an item
  // opened from it has its "Leading up to this" already, and the steps do not arrive after it is
  // drawn and push its answers down under a press (SKEIN-2030).
  for (const i of items.slice(0, 10)) if (i.box && i.asked && !IB.steps.has(i.key)) loadInboxSteps(i);
  if (!ibSelected(all)) {
    // A question the box replaced is followed to the card that took its place, with what was
    // being typed into it (SKEIN-1517).
    const next = inboxSuccessor(items, IB.sel, IB.lists);
    if (next && IB.typed.has(IB.sel)) { ibTyped(next, IB.typed.get(IB.sel)); ibTyped(IB.sel, ""); }
    if (next) IB.sel = next;
    // A box that finished or was at work, and now needs its owner: its ask opens in the place of its
    // own item, which had no numbered answer a key was meant for, unless words were being typed.
    else if (ibAskOf(items, IB.sel) && !IB.typed.get(IB.sel)) IB.sel = ibAskOf(items, IB.sel).key;
    // The set just changed and its records are being read: the card that took over may be among
    // them, so the selection waits for them rather than jumping to the top.
    else if (newSet && IB.sel && IB.sel.startsWith("question/")) { /* drawn again once read */ }
    // Any other item that went takes the selection with it: the next one selected in its place would
    // be answered by a key, or a click, meant for the one that was there (SKEIN-2072).
    else {
      if (IB.sel) IB.gone = IB.sel;
      // Not one this page is answering or restarting: what became of that is said where it lands.
      if (IB.sel && IB.open && ibNarrow() && NX.place === "inbox" && IB.sel !== IB.sending && IB.sel !== (IB.restart || {}).key) IB.left = IB.sel;
      const first = NX.queueAt ? ibWaiting(groups)[0] : null;
      if (!first) IB.gone = "";
      IB.sel = first && !IB.gone ? first.key : null;
      // Not while its own answer is on its way: the next item opens in its place (`ibSend`).
      if (!IB.gone || IB.gone !== IB.sending) IB.open = false;
    }
  }
  ibCarryTyped(items);
  const item = ibSelected(all);
  const calm = !ibWaiting(groups).length && !item;
  ibEl.classList.toggle("calm", calm);
  ibEl.classList.toggle("open", IB.open && !!(IB.sel || IB.gone));
  ibPut(ibList, NX.queueAt ? ibListHtml(groups, calm) : NX.unread.queue ? unreadNote("what needs you", NX.unread.queue) : `<div class="note">Reading what needs you…</div>`);
  ibHintsPut(item, all.length > 1);
  ibSentPut();
  if (!calm) renderInboxDetail(item, groups);
  else { ibPut(ibDetail, ""); ibDetail.dataset.item = ""; }
  phNote();
}

// The list: the four groups, then what was answered today.
function ibListHtml(g, calm) {
  const done = g.finished.length;
  const left = inboxLeftSays(IB.left, IB.lists);
  return (left ? `<div class="note" id="inboxleft" role="status">${esc(left)}</div>` : "")
    + (g.needs.length ? ibGroupHtml("inboxneeds", "Needs you", g.needs, ibNeedRow) : `<div class="icalm"><div class="big">Nothing needs you right now.</div>`
      + `<div class="dim">${done ? `${done === 1 ? "One box has" : `${done} boxes have`} finished and wait${done === 1 ? "s" : ""} for your next word.`
        : "New questions, requests and failed checks appear here as they arrive, and the tab title shows the count."}</div></div>`)
    + (done ? ibGroupHtml("inboxfinished", "Finished, waiting for you", g.finished, ibBoxRow) : "")
    + (g.silent.length ? ibGroupHtml("inboxsilent", "Silent", g.silent, ibBoxRow) : "")
    + ibGroupHtml("inboxworking", "Working now", g.working, ibBoxRow, NX.boxesAt ? "No box is working." : "Reading the fleet…")
    + ibTodayHtml(calm);
}
function ibGroupHtml(id, name, items, row, none = "") {
  return `<section class="igroup" id="${id}" aria-label="${esc(name)}"><div class="ibhead"><h2 class="lab">${esc(name)}</h2><span class="dim">${items.length}</span></div>`
    + (items.length ? items.map(row).join("") : `<div class="note">${esc(none)}</div>`) + `</section>`;
}
// What marks an item new, and what it was marked by, so a box's next finish is new again.
const ibMark = i => `${i.key}|${i.source === "turn" ? i.stamp : ""}`;
const ibNewHtml = i => i.group !== "working" && !IB.looked.has(ibMark(i)) && inboxIsNew(i, ibAt(i), IB.since) ? `<span class="inew">new</span>` : "";
function ibNeedRow(i) {
  return `<button type="button" class="qrow${i.key === IB.sel ? " on" : ""}" data-item="${esc(i.key)}">`
    + `<span class="qtop"><span class="tag${i.bad ? " bad" : ""}">${esc(i.tag)}</span>`
    + `<span class="from">${esc([i.box || i.check, i.repo, ibItemOf(i), ibChangedOf(i)].filter(Boolean).join(" · "))}</span>` + ibNewHtml(i)
    + (i.secs === null ? `<span class="age"></span>` : agedSpan(i.secs, NX.queueAt, "age")) + `</span>`
    + `<span class="qtext">${esc(i.text)}</span>`
    // A failed check says what clears it in the list itself, so the list reads as what to do.
    + ((i.source === "setup" || i.source === "login") && i.fix ? `<span class="qfix">To clear it: ${esc(i.fix)}</span>` : "")
    + `</button>`;
}
// A box of the other three groups: which, how long, and two lines of its last words or what it does.
function ibBoxRow(i) {
  return `<button type="button" class="brow ${i.group}${i.key === IB.sel ? " on" : ""}" data-item="${esc(i.key)}">`
    + `<span class="qtop"><span class="mono bbox">${esc(i.box)}</span><span class="from">${esc(i.repo)}</span>${ibNewHtml(i)}`
    + (i.secs === null ? "" : `<span class="age">${i.group === "silent" ? "no word for " : ""}${agedSpan(i.secs, i.at, i.group === "finished" ? "" : "agefor")}</span>`) + `</span>`
    + (i.text ? `<span class="btext">${esc(i.text)}</span>` : "") + `</button>`;
}

// The tracker item a question names, for its row, once its record is read.
const ibItemOf = i => i.source === "question" ? inboxQuestion(inboxRecord(i, IB.lists)).item : "";
// A question that took over another's card is marked changed in the list, where it kept its place.
const ibChangedOf = i => i.source === "question" && (inboxRecord(i, IB.lists) || {}).supersedes ? "changed" : "";

function ibTodayHtml(boxed) {
  const today = inboxAnsweredToday(IB.lists, new Date());
  if (!today.length) return "";
  const rows = today.map(d => `<div class="irow done"><span class="dot"></span>`
    + `<span class="mono ib-box">${esc(d.box)}</span><span class="ib-what"><span class="ib-did">${esc(d.what)}</span> ${esc(d.text)}</span>`
    + `<span class="dim">${esc(localStamp(new Date(d.at).toISOString(), true))}</span></div>`).join("");
  return `<div class="iblock${boxed ? "" : " flat"}" id="inboxtoday"><div class="ibhead"><span class="lab">Answered today</span><span class="dim">${today.length}</span></div>${rows}</div>`;
}

// The keys that do something on the item open; next.css shows them where there is a keyboard.
const ibKeysEl = document.getElementById("inboxkeys");
function ibHintsPut(item, many) {
  const hints = inboxHints(item, item ? inboxAnswers(item, inboxRecord(item, IB.lists)) : null, many);
  ibKeysEl.hidden = !hints.length;
  ibPut(ibKeysEl, hints.map(([keys, does]) => `<span>${keys.map(k => `<kbd>${esc(k)}</kbd>`).join(" ")} ${esc(does)}</span>`).join(""));
}
// What was sent last, and where, at the foot of the Inbox until it is closed or something else is sent.
const ibSentEl = document.getElementById("inboxsent");
function ibSentPut() {
  const s = IB.sent;
  ibSentEl.hidden = !s;
  ibPut(ibSentEl, s ? `<span class="istext"><b>${esc(s.to)}</b> ${esc(s.what)}</span>${s.when ? `<span class="dim">${esc(s.when)}</span>` : ""}`
    + `<button type="button" class="btn quiet" data-sent-close aria-label="Close this line">×</button>` : "");
}
ibSentEl.addEventListener("click", e => {
  if (!e.target.closest("[data-sent-close]")) return;
  IB.sent = null;
  ibSentPut();
});

// A visit to the Inbox, for what is new since the last one (`skein::seen`, SKEIN-2085): the server is
// told when it comes on this screen and when it leaves, and keeps the one mark every page reads.
async function ibVisit() {
  const on = NX.place === "inbox" && !document.hidden;
  if (on === IB.onScreen) return;
  IB.onScreen = on;
  try {
    // `keepalive`, for the leaving that is this page closing.
    const r = await fetch("/api/inbox/visit", { method: "POST", keepalive: true });
    if (!r.ok || !on) return;
    const secs = (await r.json()).last_visit_secs;
    IB.since = typeof secs === "number" ? Date.now() - secs * 1000 : null;
    renderInbox();
  } catch { /* nothing is marked new, and the next visit asks again */ }
}
document.addEventListener("visibilitychange", ibVisit);
// The items the person has been at, kept over a reload of this tab.
const IB_LOOKED = "skein.inbox.looked";
try { for (const k of JSON.parse(sessionStorage.getItem(IB_LOOKED) || "[]")) IB.looked.add(k); } catch { /* a convenience */ }
function ibLooked(...items) {
  for (const i of items) if (i) IB.looked.add(ibMark(i));
  try { sessionStorage.setItem(IB_LOOKED, JSON.stringify([...IB.looked].slice(-500))); } catch { /* a convenience */ }
}

// The words being written, by item, kept over a reload of this tab too (typed.js).
function ibTyped(key, words) {
  if (words) IB.typed.set(key, words); else IB.typed.delete(key);
}
// Words written on a request that went away unanswered from here go to the box's own item, where they
// can still be sent. Not a question's: those were its answer, and go with it (one-outbox.md).
function ibCarryTyped(needs) {
  if (!NX.queueAt) return;
  for (const [key, words] of [...IB.typed]) {
    const [source, box] = key.split("/");
    if (source === "turn" || source === "question" || !box || key === IB.sending || needs.some(i => i.key === key)) continue;
    const own = `turn/${box}`;
    ibTyped(key, "");
    ibTyped(own, [IB.typed.get(own), words].filter(Boolean).join("\n"));
  }
}

function renderInboxDetail(item, groups) {
  if (!item) {
    // Not while its own answer is on its way: the next item is selected once that lands (`ibSend`).
    ibPut(ibDetail, IB.gone && IB.gone !== IB.sending
      ? `<div class="note" id="inboxgone">${esc(ibGoneSays(IB.gone))}</div>` : "");
    ibDetail.dataset.item = "";
    return;
  }
  const record = inboxRecord(item, IB.lists);
  const answers = inboxAnswers(item, record, IB.days.get(item.key));
  // A card that changed in the last few seconds keeps its answers disabled until it stands still,
  // and is drawn again then.
  const changed = item.source === "question" ? inboxChanged(record, Date.now(), ibWhen) : null;
  if (changed && !changed.still && !IB.stillTimer) {
    IB.stillTimer = setTimeout(() => { IB.stillTimer = 0; renderInbox(); }, changed.waitMs + 50);
  }
  const turn = item.source === "turn";
  const busy = IB.sending === item.key || (IB.restart && IB.restart.key === item.key) || (changed && !changed.still) ? " disabled" : "";
  const b = item.box ? boxNamed(item.box) : null;
  const head = `<div class="phead idhead"><span class="tag${item.bad ? " bad" : item.group === "finished" || item.group === "working" ? " calm" : ""}">${esc(item.tag)}</span>`
    + (item.box ? `<button type="button" class="idbox" data-open="${esc(item.box)}">${esc(item.box)}</button>` : `<span class="mono">${esc(item.check)}</span>`)
    + `<span class="dim">${esc([item.repo, b && b.branch].filter(Boolean).join(" · "))}`
    + `${item.secs === null ? "" : `${item.repo || (b && b.branch) ? " · " : ""}${{ finished: "finished", silent: "no word for", working: "working for" }[item.group] || "asked"} `
      + agedSpan(item.secs, ibAt(item), !turn || item.group === "finished" ? "" : "agefor")}</span>`
    + `<span class="grow"></span>`
    + (item.box ? `<button type="button" class="btn" data-open="${esc(item.box)}">Open box</button>` : "")
    + `<button type="button" class="btn quiet idclose" data-close><span class="idpos">‹ ${esc(ibPosition(item, groups))}</span><span class="idclosew">Close <kbd>esc</kbd></span></button></div>`;
  // A box's own words read as it wrote them, markdown and all; skein's own lines stay plain.
  const theirs = item.source === "question" || (item.source === "permission" && inboxDialog(item));
  let body = turn ? ibTurnHtml(item) : theirs ? `<h2 class="idask">${ibMdLine(item.text)}</h2>` : `<h2 class="idask">${esc(item.text)}</h2>`;
  if (changed) {
    const b4 = changed.before;
    body += `<div class="idwhy idchanged"><span class="lab">${esc(changed.text)}</span>`
      + (b4 ? `<details><summary>Its earlier version</summary><pre class="idinput idbefore">${esc(b4.question)}</pre>`
        + (b4.options.length ? `<span class="dim">${esc(b4.options.join(" · "))}</span>` : "") + `</details>` : "")
      + (changed.still ? "" : `<span class="dim">Your answers wait until it has stood still for five seconds.</span>`)
      + `</div>`;
  }
  const asksFor = inboxAsksFor(item, record);
  if (asksFor) body += `<div class="dim idasks">${esc(asksFor)}</div>`;
  if (item.why) body += `<div class="idwhy"><span class="lab">Its reason, in its own words</span><span>${esc(item.why)}</span></div>`;
  const about = item.source === "question" ? inboxQuestion(record).item : "";
  if (about) body += `<div class="idwhy iditem"><span class="lab">Tracker item</span><span><span class="mono">${esc(about)}</span>. Your answer is posted there as a comment as well.</span></div>`;
  if (item.stops) body += `<div class="idwhy"><span class="lab">What it stops</span><span>${esc(item.stops)}</span></div>`;
  if (item.fix) body += `<div class="idwhy"><span class="lab">What clears it</span><span>${esc(item.fix)}</span></div>`;
  const job = item.link ? safeHref(item.link, document.baseURI) : null;
  if (job) body += `<div class="idwhy"><span class="lab">On GitHub</span><span><a href="${esc(job)}" target="_blank" rel="noopener">Open the failing job</a></span></div>`; // judged by safeHref(item.link, …) above
  for (const cannot of inboxAccessBlocked(item, record)) {
    body += `<div class="idwhy idblocked"><span class="lab">${esc(cannot.lab)}</span><span>${esc(cannot.says)}</span>`
      + (cannot.step ? `<span>${esc(cannot.step)}</span>` : "")
      + (cannot.setting ? `<span><button type="button" class="btn" data-setting-open="${esc(cannot.setting)}">Open GitHub identities</button></span>` : "")
      + `</div>`;
  }
  const dialog = inboxDialog(item);
  if (dialog) {
    if (dialog.unshown) body += `<div class="dim">${esc(dialog.unshown)}</div>`;
    // The agent's own question dialog (SKEIN-1369). One question is the headline already; several
    // are each said in the form below.
    if (dialog.questions[0].header && !dialog.form) body += `<div class="idwhy idperm"><span class="lab">${esc(dialog.questions[0].header)}</span></div>`;
    body += `<div class="dim">Its terminal is asking too. Whichever answers first is the answer.</div>`;
  }
  const plan = inboxPlan(item);
  if (plan) {
    // The agent's plan (SKEIN-2028), whole: approving it lets the agent leave plan mode and act.
    body += plan.plan
      ? `<div class="idwhy idplan"><span class="lab">The plan${plan.file ? ` · <span class="mono">${esc(plan.file)}</span>` : ""}</span>${ibMd(plan.plan)}</div>`
      : `<div class="idwhy idplan"><span class="lab">The plan</span><span>The engine sent no plan with it: read it in its terminal before you approve it.</span></div>`;
    if (plan.fields.length) body += `<div class="idwhy idperm"><span class="lab">Approving it also approves</span>${ibFields(item, plan.fields, true)}</div>`;
    body += `<div class="dim">Its terminal is asking too. Whichever answers first is the answer.</div>`;
  }
  const stuck = inboxStuck(item);
  if (stuck) {
    body += `<div class="idwhy idstuck"><span class="lab">What it is stuck on</span><span>${esc(stuck.says)}</span></div>`;
    if (stuck.last) body += `<div class="idwhy idstuck"><span class="lab">Its last message</span>${ibMd(stuck.last)}</div>`;
  }
  const perm = inboxPermission(item);
  if (perm) {
    body += `<div class="idwhy idperm"><span class="lab">${esc(perm.tool)}${perm.agent ? ` · asked by its subagent ${esc(perm.agent)}` : ""}</span>`
      + (perm.says ? `<span class="idpsays"><span class="dim">The agent describes it as:</span> ${esc(perm.says)}</span>` : "")
      + ibFields(item, perm.fields, perm.named) + (perm.unshown ? `<span>${esc(perm.unshown)}</span>` : "") + `</div>`;
    if (perm.saves.length) {
      body += `<div class="idwhy idsaves"><span class="lab">Always allow would save</span>`
        + perm.saves.map(l => `<code>${esc(l)}</code>`).join("") + `</div>`;
    }
    body += `<div class="dim">Its terminal is asking too. Whichever answers first is the answer.</div>`;
  }
  body += ruleAskHtml(inboxRule(item));
  if (item.asked && item.box) body += ibStepsHtml(item);
  // The answers, apart from what is read before them: a phone holds them at the foot of the screen.
  let act = "";
  if (answers.form) {
    act += ibFormHtml(item, answers.form, busy) + ibWordsHtml(item, answers, busy);
  } else if (answers.choices.length || answers.reply) {
    act += `<div class="idans"><span class="lab">Your answer</span>` + (answers.days === undefined ? ""
      : `<label class="iddays">How many days <input type="number" id="inboxdays" min="1" max="${INBOX_MAX_DAYS}" step="1" inputmode="numeric" value="${esc(answers.days)}"${busy}></label>`)
      + (!answers.choices.length ? "" : `<div class="idopts">`
      + answers.choices.map((c, i) => `<button type="button" class="opt${c.recommended ? " rec" : ""}" data-choice="${i}"${busy || (c.off ? " disabled" : "")}>`
        + `<span class="ot">${i < 9 ? `<kbd>${i + 1}</kbd>` : ""}${esc(c.label)}</span>`
        + (c.note ? `<span class="on">${esc(c.note)}</span>` : "") + `</button>`).join("")
      + `</div>`);
    // Under the answers, so its going moves none of them.
    if (IB.moved && answers.choices.length) act += `<div class="dim" id="inboxheld">The page moved here by itself, so the number keys wait until you click here or press another key.</div>`;
    if (answers.reply) {
      const hint = answers.replyHint || (answers.choices.length ? "Or answer in your own words…" : "Answer in your own words…");
      act += `<div class="idreply"><textarea id="inboxreply" aria-label="${esc(answers.replyLabel ? `${answers.replyLabel}, in your own words` : "Answer in your own words")}" placeholder="${esc(hint)}"${busy}>${esc(IB.typed.get(item.key) || "")}</textarea>`
        + `<button type="button" class="btn primary" data-reply${busy}>${esc(answers.replyLabel || "Send")}</button></div>`
        + `<div class="dim">${answers.replyLabel ? "Your words go back with it, and that is its answer." : "Your words are its answer."}</div>`;
    }
    if (answers.dismiss) act += `<div><button type="button" class="btn quiet" data-dismiss${busy}>${esc(answers.dismiss.label)}</button></div>`;
    act += `</div>` + ibWordsHtml(item, answers, busy);
  } else if (answers.words) {
    act += ibWordsHtml(item, answers, busy);
  } else if (item.id && !record && item.source !== "disk" && item.source !== "rule") {
    act += `<div class="dim">${inboxRecordUnread(item, IB.lists) ? "Reading this request…" : "This request is not in its list any more. It may have been answered elsewhere."}</div>`;
  }
  if (IB.sending === item.key) act += `<div class="dim">Sending…</div>`;
  act += ibRestartHtml(item);
  if (IB.said && IB.said.key === item.key) {
    act += `<div class="idsaid">${esc(IB.said.text)}`
      + (IB.said.open ? ` <button type="button" class="btn" data-open="${esc(IB.said.open)}">Open ${esc(IB.said.open)}</button>` : "") + `</div>`;
  }
  // Under the field, since it is read only once the box is opened and its coming must move nothing.
  const rest = turn ? ibStepsHtml(item) : "";
  const facts = b ? `<div class="idfacts"><span class="lab">This box</span>`
    + ibFact("State", labelOf(b.state)) + ibFact("Repo", b.repo || "") + ibFact("Branch", b.branch || "")
    + (b.headline && !turn && b.headline.trim() !== item.text.trim() ? ibFact("Doing", b.headline) : "")
    + ibFact("Waiting", limHeldSays(b.held_mail, Date.now() / 1000)) + `</div>` : "";
  const earlier = item.box ? inboxDecided(IB.lists).filter(d => d.box === item.box).slice(0, 3) : [];
  const past = earlier.length ? `<div class="idfacts"><span class="lab">Earlier answers to this box</span>`
    + earlier.map(d => `<span class="idpast">${esc(d.what)} · ${esc(d.text)} <span class="dim">· ${esc(localStamp(new Date(d.at).toISOString()))}</span></span>`).join("")
    + `</div>` : "";
  ibPut(ibDetail, head + `<div class="idbody"><div class="idmain"><div class="idread">${body}</div><div class="idact${answers.form ? " form" : ""}">${act}</div><div class="idrest">${rest}</div></div>`
    + (facts || past ? `<aside class="idside">${facts}${past}</aside>` : "") + `</div>`, item.key);
  // The next item is read from its top.
  const pane = ibDetail.querySelector(".idbody");
  if (phOn() && ibDetail.dataset.item !== item.key) pane.scrollTop = 0;
  ibDetail.dataset.item = item.key;
}
// The fields of an ask's input (`inboxFields`, cockpit/src/inbox.mjs): a long one's start, and all of
// it once asked for, which is kept here since a redraw would shut an open `<details>`.
function ibFields(item, fields, named) {
  return fields.map((f, i) => {
    const key = `${item.key}/${i}`, whole = IB.whole.has(key);
    return `<div class="idfield">${named ? `<span class="mono dim">${esc(f.name)}</span>` : ""}`
      + `<pre class="idinput">${esc(f.cut && !whole ? f.cut.text : f.text)}</pre>`
      + (f.note ? `<span class="dim">${esc(f.note)}</span>` : "")
      + (f.cut ? `<span class="dim">${whole ? "" : `${esc(f.cut.says)} `}<button type="button" class="btn" data-whole="${esc(key)}" aria-expanded="${whole}">${whole ? "Show less" : "Show all of it"}</button></span>` : "") + `</div>`;
  }).join("");
}
// Where an item is in its group, as a phone says over it: "Inbox, 1 of 4".
function ibPosition(item, groups) {
  const of = groups[item.group] || groups.needs;
  return `Inbox, ${of.findIndex(i => i.key === item.key) + 1} of ${of.length}`;
}
// The ask a box's own item gave way to, under Needs you, or undefined.
const ibAskOf = (needs, key) => (key && key.startsWith("turn/") ? needs.find(i => i.box === key.slice(5)) : undefined);
// Why the item that was open is not.
function ibGoneSays(key) {
  const box = key.startsWith("turn/") ? key.slice(5) : "";
  if (ibAskOf(ibItems(), key)) return `${box} needs you now. It is in the list, under Needs you.`;
  const [, of] = key.split("/"), own = `turn/${of}`;
  const words = !box && of && IB.typed.has(own) ? ` What you wrote is kept${ibListed(ibGroups()).some(i => i.key === own) ? ` on ${of}'s own item in the list` : ` for ${of}`}.` : "";
  return `${box || "The request that was open here"} is no longer waiting.${words} Choose another from the list.`;
}
// A box that finished, went silent or is working: what it is at, and its last words in full.
function ibTurnHtml(item) {
  const head = { finished: `${item.box} has finished, and waits for your next word`, silent: `${item.box} has gone silent`, working: item.text }[item.group];
  let html = `<h2 class="idask">${esc(head)}</h2>`;
  if (item.group === "finished") {
    if (item.note) html += `<div class="idwhy"><span class="lab">What skein says of it</span><span>${esc(item.note)}</span></div>`;
    html += item.last ? `<div class="idwhy idlast"><span class="lab">Its last words</span>${ibMd(item.last)}</div>` : item.note ? "" : `<div class="dim">${esc(item.text)}</div>`;
  } else if (item.group === "silent") {
    html += `<div class="idwhy"><span class="lab">What skein knows</span><span>${esc(item.note)} Open it to look; Restart is there too.</span></div>`;
    if (item.text !== item.note && item.text) html += `<div class="idwhy"><span class="lab">What it was doing</span><span>${esc(item.text)}</span></div>`;
  }
  return html;
}
// The field whose words go to the item's box as a message, on an item they do not answer, and which
// of the two it is.
function ibWordsHtml(item, answers, busy) {
  if (!answers.words) return "";
  const open = item.source === "turn" ? "" : item.source === "box"
    ? "It goes to the box as a message. What the box is stopped on stays open in its terminal."
    : "It goes to the box as a message. The request above stays open until you answer it.";
  return `<div class="idans idwords"><span class="lab">Write to ${esc(item.box)}</span>`
    + `<div class="idreply"><textarea id="inboxreply" aria-label="${esc(`Write to ${item.box}`)}" placeholder="${esc(item.group === "finished" ? "What should it do next?" : "Your words to the box…")}"${busy}>${esc(IB.typed.get(item.key) || "")}</textarea>`
    + `<button type="button" class="btn primary" data-reply${busy}>Send</button></div>`
    + (open ? `<div class="dim">${esc(open)}</div>` : "")
    + (item.source === "turn" && answers.dismiss ? `<div><button type="button" class="btn quiet" data-dismiss${busy}>${esc(answers.dismiss.label)}</button> <span class="dim">Takes it off this list until it finishes again.</span></div>` : "")
    + `</div>`;
}
// Through the page's one redraw (redraw.js): only what changed is rebuilt, an age is not a change,
// and a field being written keeps its text and its caret. The detail's subject is the item, so text
// typed for one never lands in the next one's field.
function ibPut(el, html, subject = "") { redraw(el, html, subject); }
// A question dialog that asks several questions, or lets several options be picked, as a form with
// one Send (SKEIN-1369): each question, its options to pick, and a line for its own words, which
// stand in for the picks. What was picked and typed is kept per item across redraws.
function ibFormHtml(item, form, busy) {
  const kept = IB.picks.get(item.key) || { picks: {}, typed: {} };
  const qs = form.questions.map((q, i) => {
    const picked = kept.picks[i] || [];
    return `<div class="idq"><span class="lab">${esc(q.header ? `${q.header} · ` : "")}${ibMdLine(q.question)}${q.multi ? ` <span class="dim">· pick any</span>` : ""}</span>`
      + (q.options.length ? `<div class="idopts">` + q.options.map(o => `<button type="button" class="opt" data-pick="${i}" data-label="${esc(o.label)}" aria-pressed="${picked.includes(o.label)}"${busy}>`
        + `<span class="ot">${esc(o.label)}</span>${o.note ? `<span class="on">${esc(o.note)}</span>` : ""}</button>`).join("") + `</div>` : "")
      + `<input type="text" class="idother" data-other="${i}" aria-label="${esc(q.question)}: in your own words" placeholder="${q.options.length ? "Or in your own words…" : "Your answer…"}" value="${esc(kept.typed[i] || "")}"${busy}></div>`;
  }).join("");
  return `<div class="idans"><span class="lab">Your answer</span>${qs}`
    + `<div class="idsend"><button type="button" class="btn primary" data-form-send${busy}>Send</button> `
    + `<button type="button" class="btn quiet" data-dismiss${busy}>Dismiss</button></div></div>`;
}
function ibFormKept(key) {
  if (!IB.picks.has(key)) IB.picks.set(key, { picks: {}, typed: {} });
  return IB.picks.get(key);
}
function ibPick(item, i, label) {
  const form = inboxDialog(item);
  const q = form && form.questions[i];
  if (!q) return;
  const kept = ibFormKept(item.key);
  const had = kept.picks[i] || [];
  kept.picks[i] = had.includes(label) ? had.filter(l => l !== label) : q.multi ? [...had, label] : [label];
  renderInbox();
}
// Whether an answer is picked in a form still listed and not sent, for the reload after an update.
function ibPicked() {
  const listed = new Set(ibItems().map(i => i.key));
  return [...IB.picks].some(([key, k]) => listed.has(key) && Object.values(k.picks).some(labels => labels.length));
}
function ibFormSend(item) {
  const answers = inboxAnswers(item, null);
  const kept = IB.picks.get(item.key) || { picks: {}, typed: {} };
  const said = inboxDialogAnswers(answers.form, kept.picks, kept.typed);
  if (!said) { IB.said = { key: item.key, text: "Pick or write an answer to at least one question first." }; renderInbox(); return; }
  ibSend(item, answers.formSend(said), Object.values(said).join("; "));
}
const ibFact = (k, v) => v ? `<div class="idfact"><span class="k">${esc(k)}</span><span class="v">${esc(v)}</span></div>` : "";

// "Leading up to this": the last few steps of the box's conversation before it asked, read once
// per item from the transcript route's `before=` (SKEIN-1590).
function ibStepsHtml(item) {
  const got = IB.steps.get(item.key);
  // A box that has gone on since is read again, with what was read before up until it is.
  if (!got || got.stamp !== item.stamp || (got.failed && Date.now() - got.failed >= IB_STEPS_AGAIN_MS)) loadInboxSteps(item);
  let inner;
  if (!got || got.reading) inner = `<div class="dim idstep">Reading the box's conversation…</div>`;
  else if (!got.steps.length) inner = `<div class="dim idstep">${esc(got.note || (item.asked ? "Nothing in the box's conversation before it asked." : "Nothing in the box's conversation yet."))}</div>`;
  else inner = got.steps.map(s => `<div class="idstep"><span class="t">${esc(s.time)}</span><span class="w">${esc(s.who)}</span><span class="x">${esc(s.text)}</span></div>`).join("");
  return `<div class="idlead"><span class="lab">Leading up to this</span><div class="idsteps">${inner}</div></div>`;
}
// How long after a read that failed the open item's steps are asked for again.
const IB_STEPS_AGAIN_MS = 5000;
async function loadInboxSteps(item) {
  const was = IB.steps.get(item.key);
  IB.steps.set(item.key, was && !was.reading ? { ...was, stamp: item.stamp } : { stamp: item.stamp, reading: true });
  let got = { steps: [], note: "Could not read the box's conversation. It is read again in a few seconds.", failed: Date.now() };
  try {
    const before = item.asked || new Date().toISOString();
    const view = await ask(`/api/boxes/${encodeURIComponent(item.box)}/transcript?before=${encodeURIComponent(before)}&steps=5`);
    got = { steps: inboxSteps(view), note: view.note || "" };
  } catch { /* the note above says so */ }
  if (IB.steps.get(item.key)?.stamp !== item.stamp) return;   // read again since, for what it said next
  IB.steps.set(item.key, { ...got, stamp: item.stamp });
  if (got.failed) setTimeout(() => { if (IB.sel === item.key) renderInbox(); }, IB_STEPS_AGAIN_MS + 50);
  if (IB.sel === item.key) renderInbox();
}

// Send one answer. The item stays until the queue no longer has it; a refusal is said on the item,
// in the server's words, because it is the only way the person learns the card was stale.
//
// `said` is what the line at the foot says was sent, and `words` whether it went as a message rather
// than an answer: then the item stays open as it was, unless it was a finished box, which has its
// next word and leaves its group.
async function ibSend(item, send, said = "", words = false) {
  if (!send || IB.sending) return;
  const order = ibWaiting(ibGroups()).map(i => i.key);
  const stays = words && item.group !== "finished";
  const box = boxNamed(item.box);
  ibLooked(item);
  IB.sending = item.key;
  IB.said = "";
  renderInbox();
  try {
    // Where a question's answer went, said once it is there (SKEIN-1375).
    const posted = (await ask(send.url, { method: send.method, json: send.body }) || {}).posted;
    const went = inboxAnswerSaid(item.box, posted);
    if (went && !went.ok) notice(went.text, "warn");
    if (item.box && said) IB.sent = inboxSentSays(item.box, said, { words, box, posted: went && went.ok ? posted.item : "", resets: limUsedUpTill(NX.limits, Date.now() / 1000) });
    ibForgetTyped(item.key);
    // The next item takes the selection, so answering down the list is one key after another. An
    // item the person has opened since the press keeps it. The stream can take the answered item
    // off the list before this answer lands, so the next is read from the list as it was pressed.
    if (!stays && (IB.sel === item.key || (!IB.sel && IB.gone === item.key))) {
      const now = new Set(ibWaiting(ibGroups()).map(x => x.key));
      const i = order.indexOf(item.key);
      IB.sel = order.slice(i + 1).find(k => now.has(k)) || order.slice(0, i).reverse().find(k => now.has(k)) || null;
      IB.gone = "";
      // A second press of the key that answered, or one held down, is not an answer to it.
      IB.moved = true;
      IB.movedAt = Date.now();
      if (!IB.sel) IB.open = false;
    }
  } catch (e) {
    // The box withdrew or replaced the question before the press (SKEIN-1517), or another
    // answer got there first (SKEIN-1564): either way a line typed on the card has nowhere to go.
    const refused = e.status ? inboxRefused(e, ibWhen) : { text: `Not recorded: ${(e && e.message) || e}` };
    if (refused.withdrawn || refused.answered) ibForgetTyped(item.key);
    IB.said = { key: item.key, text: refused.text };
  }
  IB.sending = "";
  await Promise.all([loadQueue(), loadInboxLists()]);
  // A refusal for an item the re-read took away (answered elsewhere, SKEIN-1769) has no item left
  // to be said on, so it goes in a notice: it is how the person learns the item was stale.
  if (IB.said && !ibListed(ibGroups()).some(x => x.key === IB.said.key)) { notice(IB.said.text, "warn"); IB.said = ""; }
  renderInbox();
}

// What was typed or picked for an item, forgotten once it has gone or has nowhere to go: from the page's
// record and from the fields themselves, since a redraw keeps what a field holds (redraw.js).
function ibForgetTyped(key) {
  ibTyped(key, "");
  IB.picks.delete(key);
  IB.days.delete(key);
  if (ibDetail.dataset.item === key) for (const f of ibDetail.querySelectorAll("textarea, input[type=text]")) f.value = "";
}

function ibAct(item, what) {
  if (!item) return;
  const answers = inboxAnswers(item, inboxRecord(item, IB.lists), IB.days.get(item.key));
  if (what === "dismiss") return ibSend(item, answers.dismiss && answers.dismiss.send, item.source === "turn" ? "" : answers.dismiss?.label);
  if (what === "reply") {
    const field = document.getElementById("inboxreply");
    const send = inboxReply(answers, field ? field.value : "");
    if (!send) { if (field) field.focus(); return; }
    return ibSend(item, send, field.value, !answers.reply);
  }
  const c = answers.choices[what];
  if (!c || c.off) return;
  if (c.open) openBox(c.open);
  else if (c.identities) idsOpenAt(c.identities);
  else if (c.login) ibLogin(item, c.login);
  else if (c.restart) ibRestart(item, c.restart);
  else ibSend(item, c.send, c.label);
}

// The agent's own sign-in (login.js). When its terminal closes, health and the queue are read
// again, so the page says from the server's answer whether the runtime is signed in now, not from
// the terminal: a login that worked takes its item away and is said in a notice; one that did not
// leaves the item, which says what the server last said and what to do next.
function ibLogin(item, runtime) {
  IB.said = "";
  openLogin(runtime, async said => {
    await Promise.all([loadQueue(), loadInboxLists()]);
    const closed = loginClosed(runtime, said, loginLive(NX.health, runtime));
    if (closed.ok) notice(closed.text);
    if (ibItems().some(i => i.key === item.key)) IB.said = { key: item.key, text: closed.text };
    renderInbox();
  });
}

// A box at the sign-in screen, restarted from its item (SKEIN-1760). Which restart, and whether to
// ask, is `boxRestartPlan` (cockpit/src/boxview.mjs) with what the login check adds to it
// (`loginRestartAlso`, cockpit/src/login.mjs): the box view's Restart, asked the same way. While
// it runs the item says so; once it answers, health and the queue are read again and the page says
// from them whether the box is past the sign-in screen (`loginRestarted`), not from the answer.
const ibRestartPlan = name => boxRestartPlan(boxNamed(name), groupOf, loginRestartAlso(name, NX.health));
function ibRestart(item, name) {
  if (IB.restart || IB.sending) return;
  IB.said = "";
  const plan = ibRestartPlan(name);
  if (!plan || !plan.can) {
    IB.said = { key: item.key, open: name, text: !NX.boxesAt || boxNamed(name)?.state === "unknown"
      ? `skein cannot tell whether ${name} is running, so it was not restarted.`
      : `${name} is not running, so there is nothing to restart. Open it to start it: a start hands it the fleet's login too.` };
    renderInbox();
    return;
  }
  if (!plan.ask) { ibRestartNow(item, name, plan); return; }
  ibRestartAsk(item, name, plan);
}
function ibRestartAsk(item, name, plan) {
  IB.restart = { key: item.key, name, plan, asking: true, busy: false };
  renderInbox();
  // Cancel has the focus, so a stray Enter costs nothing.
  document.getElementById("ibrestartno")?.focus();
}
function ibRestartCancel() {
  if (!IB.restart || IB.restart.busy) return;
  IB.restart = null;
  renderInbox();
}
async function ibRestartNow(item, name, plan) {
  IB.restart = { key: item.key, name, plan, asking: false, busy: true };
  renderInbox();
  const d = await askEither(`/api/boxes/${encodeURIComponent(name)}/${plan.path}`, { method: "POST", json: plan.body });
  await Promise.all([loadQueue(), loadInboxLists(), loadBoxes()]);
  // The agent alone was asked for, and the box is out of date or its last start did not finish, so
  // nothing ended: ask about the box.
  const older = boxRestartOlder(boxNamed(name), d, groupOf, loginRestartAlso(name, NX.health));
  if (older) { ibRestartAsk(item, name, older); return; }
  IB.restart = null;
  const out = loginRestarted(name, plan, d, NX.health);
  if (out.ok) notice(out.text);
  else IB.said = { key: item.key, open: name, text: out.text };
  renderInbox();
}
function ibRestartHtml(item) {
  const r = IB.restart;
  if (!r || r.key !== item.key) return "";
  if (r.busy) return `<div class="dim" id="ibrestarting" aria-live="polite">${esc(r.plan.doing)} It is handed the fleet's login as it starts; this can take a few minutes.</div>`;
  return `<div class="idwhy" id="ibrestartask" role="group" aria-label="${esc(r.plan.question)}">`
    + `<span class="lab">${esc(r.plan.question)}</span><span>${esc(r.plan.says)}</span>`
    + `<span><button type="button" class="btn" id="ibrestartno">Cancel</button> `
    + `<button type="button" class="btn primary" id="ibrestartyes">${esc(r.plan.button)}</button></span></div>`;
}

// The person is at the item shown: its number keys answer it. Only the line that says they wait is
// hidden, so nothing is redrawn under the key or the press that did it.
function ibChosen() {
  IB.moved = false;
  const held = document.getElementById("inboxheld");
  if (held) held.hidden = true;
}
// `keys`: moved to with j or k, which take the focus along wherever it was, so that the next Enter
// opens the box of the item shown and presses nothing else.
function ibSelect(key, open, keys = false) {
  const all = ibListed(ibGroups());
  ibLooked(ibSelected(all), all.find(i => i.key === key));
  IB.sel = key;
  IB.gone = "";
  IB.left = "";
  IB.moved = false;
  IB.open = !!open;
  IB.said = "";
  // A focus on a row goes with the selection, so Enter opens the box of the item shown.
  const onRow = !!document.activeElement?.closest?.("#inboxlist [data-item]");
  renderInbox();
  const on = ibList.querySelector("[data-item].on");
  if (on && (onRow || keys)) on.focus({ preventScroll: true });
  if (on) on.scrollIntoView({ block: "nearest" });
}

// The item put away: the list alone again, in a narrow window, or where nothing waits.
function ibClose(item) {
  IB.open = false;
  if (item && item.group === "working") IB.sel = null;
  renderInbox();
}

ibList.addEventListener("click", e => {
  const row = e.target.closest("[data-item]");
  if (row) ibSelect(row.dataset.item, ibNarrow());
});
ibDetail.addEventListener("click", e => {
  if (IB.moved && Date.now() - IB.movedAt < IB_PRESS_MS && (phOn() || e.detail > 1) && e.target.closest("button")) return;
  ibChosen();
  const item = ibSelected(ibListed(ibGroups()));
  const t = e.target;
  if (t.closest("[data-close]")) { ibClose(item); return; }
  if (t.closest("#ibrestartno")) { ibRestartCancel(); return; }
  if (t.closest("#ibrestartyes")) { const r = IB.restart; if (r && r.asking && item && item.key === r.key) ibRestartNow(item, r.name, r.plan); return; }
  const setting = t.closest("[data-setting-open]");
  if (setting) { go("settings", setting.dataset.settingOpen); return; }
  const box = t.closest("[data-open]");
  if (box) { openBox(box.dataset.open); return; }
  const whole = t.closest("[data-whole]");
  if (whole) { const k = whole.dataset.whole; if (!IB.whole.delete(k)) IB.whole.add(k); renderInbox(); return; }
  const c = t.closest("[data-choice]");
  if (c) { ibAct(item, Number(c.dataset.choice)); return; }
  if (t.closest("[data-reply]")) { ibAct(item, "reply"); return; }
  const pick = t.closest("[data-pick]");
  if (pick && item) { ibPick(item, Number(pick.dataset.pick), pick.dataset.label); return; }
  if (t.closest("[data-form-send]") && item) { ibFormSend(item); return; }
  if (t.closest("[data-dismiss]")) ibAct(item, "dismiss");
});
ibDetail.addEventListener("input", e => {
  if (e.target.id === "inboxreply" && IB.sel) ibTyped(IB.sel, e.target.value);
  // The answers that last for days say how many, so they are drawn again as it changes.
  if (e.target.id === "inboxdays" && IB.sel) { IB.days.set(IB.sel, e.target.value); renderInbox(); }
  if (e.target.dataset && e.target.dataset.other !== undefined && IB.sel) ibFormKept(IB.sel).typed[e.target.dataset.other] = e.target.value;
});
ibDetail.addEventListener("keydown", e => {
  // ⌘↵ / Ctrl+↵ sends the typed answer; a plain ↵ is a new line.
  if (e.target.id === "inboxreply" && e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
    e.preventDefault();
    ibAct(ibSelected(ibListed(ibGroups())), "reply");
  }
});
document.addEventListener("keydown", e => {
  if (NX.place !== "inbox") return;
  const t = e.target;
  const inField = keyIsFields(e);
  const row = t.closest?.("#inboxlist [data-item]");
  const onControl = !row && !!t.closest?.("button, a[href], summary, [role=button]");
  // Escape takes back a Restart being asked before it closes anything.
  if (e.key === "Escape" && IB.restart && IB.restart.asking) { e.preventDefault(); ibRestartCancel(); return; }
  // A button held down presses once: its repeats would answer again.
  if (e.repeat && e.key === "Enter" && onControl) { e.preventDefault(); return; }
  if (IB.moved && inboxKeyChooses(e)) ibChosen();
  const action = inboxKeyFor(e, { moved: IB.moved, inField, onControl, dialogOpen: dlgOpen(), open: IB.open && ibNarrow() });
  if (!action) return;
  const items = ibListed(ibGroups());
  const item = ibSelected(items);
  e.preventDefault();
  if (action === "close") {
    if (inField) t.blur();
    else ibClose(item);
  } else if (action === "next" || action === "previous") {
    const key = inboxStep(items, IB.sel, action === "next" ? 1 : -1);
    if (key) ibSelect(key, IB.open, true);
  } else if (action === "reply") {
    const field = document.getElementById("inboxreply");
    if (field) { if (ibNarrow()) { IB.open = true; renderInbox(); } document.getElementById("inboxreply")?.focus(); }
  } else if (action === "open-box") {
    // On a row the focus was moved to, that row's box, whichever item is selected.
    const of = row ? items.find(i => i.key === row.dataset.item) : item;
    if (of && of.box) openBox(of.box);
  } else if (action.startsWith("answer-")) {
    ibAct(item, Number(action.slice(7)) - 1);
  }
});

// A box's ask to change its rules, as the Inbox and the box's Rules tab both draw it: the rule as
// it reads now, then as the box asks it to read, one block per rule it is about, each the owner's
// or the box's own words. "" for an item that is no rule ask.
function ruleAskHtml(rule) {
  if (!rule) return "";
  const n = rule.before.length;
  let html = rule.before.map((t, i) => `<div class="idwhy idrule"><span class="lab">${esc(rule.what)} · ${n > 1 ? `rule ${i + 1} of ${n} now` : "the rule now"}</span>`
    + `<pre class="idinput idbefore">${esc(t)}</pre></div>`).join("");
  if (rule.after) {
    html += `<div class="idwhy idrule"><span class="lab">${n ? "As the box asks it to read" : esc(rule.what)}${rule.repoWide ? " · for every box of its repo" : rule.everyBox ? " · for every box in every repo" : ""}</span>`
      + `<pre class="idinput idafter">${esc(rule.after)}</pre></div>`;
  } else if (rule.change === "retract") {
    html += `<div class="dim">If you accept, nothing replaces it.</div>`;
  } else if (rule.change === "widen") {
    html += `<div class="dim">If you accept, ${rule.everyBox ? "every box in every repo" : "every box of its repo"} keeps it, as it reads now.</div>`;
  }
  return html;
}
