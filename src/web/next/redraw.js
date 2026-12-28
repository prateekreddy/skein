// ---------- redrawing a part of the page without taking it from the person (SKEIN-2030) ----------
//
// Every stream event redraws the page (`renderAll`, boot.js), and a part drawn by writing its
// `innerHTML` whole is rebuilt node by node each time: a field the person is typing in is replaced
// under the caret, so the keystrokes after a redraw go nowhere; text typed into a field the page
// does not keep in its own state is gone; an open menu shuts. Next-repo.mjs caught it on CI (run
// 50958496418), where Remove stayed unarmed with the repo's name half typed. Every part that a
// stream event, a poll or a timer redraws writes through `redraw`, the one way, rather than each
// page guarding its own fields.
//
// What it keeps, and the rule each follows:
//
// - **Nothing is rebuilt that would come out the same.** A part whose markup has not changed is
//   left as it is, so focus, the caret, an open `<select>`, a hover and a scroll stay put. An age
//   (`data-age-at`, inbox.js's `agedSpan`) is not a change: every read stamps its own arrival into
//   it, so where only the ages differ the drawn spans take the new stamps and `tickAges` says them.
// - **What the person typed stays theirs.** A field typed into (a `textarea`, or an `input` that
//   takes text) that the person changed since it was drawn keeps its value through a redraw that draws the same field with the
//   same starting value: the page has said nothing new about it. A page that means to change what
//   a field holds draws a different value, or sets the field's `.value` itself, as a send that
//   clears its field does. A checkbox, a radio or a `<select>` is not carried, except while
//   it is being saved (below): a click or a
//   choice in one is an act the page answers at once, and what it is drawn with is the page's
//   record of that answer, a refusal included.
// - **Words kept over a reload are put back** in a field the markup names with `data-keep`
//   (typed.js), and stay in it whatever the page draws there, until they are sent.
// - **A field that saves on change is the person's until the save of what it holds is answered.**
//   The page hands the fields a save carries to `rdSent` and says how it ended. The answer draws the
//   saved value, which is new to the page and old to a person who typed on meanwhile; so such a
//   field takes what is drawn only once a save of the very text it holds went through, and text
//   typed since, or refused, stays, to be saved when the field is left. A choice (a checkbox, a
//   `<select>`) is held the same way while its save is out, and a refused one shows the record.
// - **An open menu stays open.** Nothing put back after a rebuild reopens a `<select>`'s list, so a
//   part holding one whose list was opened (pressed, or opened from the keyboard) is redrawn when
//   the list closes: a choice, Escape, or the focus leaving it. Then with the last markup asked
//   for. Only an opened one: a select that merely has the focus (a dialog focuses its first
//   control) held back every redraw of its part until it was left, and that redraw then landed
//   between the press and the release of the click that left it, so the click went nowhere (the
//   add dialog's mode buttons, SKEIN-2030).
// - **Focus and the caret stay in the field.** The field being typed in is the same element after
//   the redraw (`rdAround`), so its focus, caret and any key half-way in are untouched; anything
//   else that had focus (a button, a field the markup moved) has it again, with the same selection.
// - **A button being pressed stays under the press.** Leaving a field saves it, and that redraws the
//   part between the press and the release of the click that left it; a browser gives the click to
//   what was both pressed and released on, so a button replaced in between lost it (SKEIN-2044).
//
// A field is the same field when it has the same tag, `id` and `data-*` attributes
// (`data-other="0"`, `data-set="name"`); one with no `id` and no `data-*` is not carried, nor is one
// of several that read alike. And it is
// the same field only while the part shows the same thing: `subject` names what that is (the
// repo on a repo page, the item in the Inbox's detail), and a redraw for another subject carries
// nothing, so text typed for one repo or one question never lands in the next one's field.
//
// **A part inside a part** (the rules on the Memory page) is also drawn by the outer one's markup,
// which makes it a new element `redraw` has not drawn. The markup says what it shows with
// `data-subject`, the subject its own redraw passes; without it, the part's next redraw could not
// tell it shows the same thing, and would take the field being typed in away.
//
// Any region of a part may carry `data-subject` too, when it shows less than the whole part does (one
// memory file, one connection's card, an open form): a field in it is the same field only while the
// region's subject is the same (`rdKey`). So a part's own subject names what all of it shows, and a
// change to one region leaves a field being typed in elsewhere in the part alone.
//
// **A key typed into a field that is taken away is never a page key** (`keyIsTyped`, at the end).

const RD_DRAWN = new WeakMap();
const RD_AGED = /<span class="[^"]*" data-age-secs="([^"]*)" data-age-at="([^"]*)">[^<]*<\/span>/g;

// The key a field in `part` is found by after a redraw, or "" for one that has none: its own names,
// and the subject of the region of the part it is in.
function rdKey(f, part) {
  const data = [...f.attributes].filter(a => a.name.startsWith("data-")).map(a => `${a.name}=${a.value}`).sort();
  if (!f.id && !data.length) return "";
  const region = f.closest("[data-subject]");
  const of = region && region !== part && part.contains(region) ? region.dataset.subject : "";
  return `${f.tagName}#${f.id}[${data.join(",")}]${of}`;
}
// Whether a field is one the person types into, whose text a redraw carries.
const RD_UNTYPED = new Set(["checkbox", "radio", "file", "button", "submit", "reset", "hidden", "range", "color", "image"]);
const rdTyped = f => f.tagName === "TEXTAREA" || (f.tagName === "INPUT" && !RD_UNTYPED.has(f.type));
// What a field was drawn holding, and what it holds now.
function rdDrawnValue(f) {
  if (f.tagName === "SELECT") {
    const d = [...f.options].find(o => o.defaultSelected) || f.options[0];
    return d ? d.value : "";
  }
  if (f.type === "checkbox" || f.type === "radio") return String(f.defaultChecked);
  return f.defaultValue;
}
function rdValue(f) {
  if (f.type === "checkbox" || f.type === "radio") return String(f.checked);
  return f.value;
}
function rdPut(f, value) {
  if (f.type === "checkbox" || f.type === "radio") f.checked = value === "true";
  else if (f.tagName !== "SELECT" || [...f.options].some(o => o.value === value)) f.value = value;
}

// Each field's last save: `{ text, settled, typed }`, what it held as it was sent and whether the
// answer has come, on the element and carried to the one that replaces it.
const RD_SENT = new WeakMap();
// `fields` are being saved as they are now. Answers the function the page calls when the save is
// answered, before it draws: `true` when it went through, `false` when it was refused.
function rdSent(fields) {
  const sent = fields.map(f => {
    const s = { text: rdValue(f), settled: false, typed: rdTyped(f) };
    RD_SENT.set(f, s);
    return s;
  });
  return ok => { for (const s of sent) if (ok || !s.typed) s.settled = true; };
}
const rdWas = f => ({ drawn: rdDrawnValue(f), now: rdValue(f), sent: RD_SENT.get(f) });
// Whether what a field held (`was`: what it was drawn with, what it held, its last save) stays
// through a redraw that draws it with `drawn`.
function rdStays(was, drawn) {
  const s = was.sent;
  if (!s) return was.now !== was.drawn && drawn === was.drawn;
  if (!s.settled) return true;
  return was.now !== s.text && was.now !== was.drawn;
}
// After a redraw: the field holds what it should, and its last save is forgotten once drawn. A
// field typed on since keeps the record with no text, so what it holds stays until its own save.
function rdSettle(f, was) {
  const stays = rdStays(was, rdDrawnValue(f));
  const value = stays ? was.now : rdDrawnValue(f);
  if (rdValue(f) !== value) rdPut(f, value);
  if (!was.sent) return;
  if (!stays) { RD_SENT.delete(f); return; }
  if (was.sent.settled) was.sent.text = null;
  RD_SENT.set(f, was.sent);
}

// Rebuild `el` from `html` around `keep`, the elements the person is acting in, keeping each of
// them and every element it sits in: everything else in the part is the new markup's, and each kept
// element takes the new markup's attributes and, inside it, the new markup's other children.
//
// Which elements: the field being typed in, every file input, and what is being pressed in a button
// or a link (`rdPressed`). Replacing the field with a copy,
// however carefully its value, focus and caret were put back, lost keys: Chromium takes a key's
// keydown and the text it inserts as two events, a stream message can run between them, and an
// edit begun on the element taken away finished there, so a letter went missing or the caret came
// back one place behind it. A file input cannot be copied at all: its files cannot be set from a
// script, and a picker opened from it hands the choice, and the change event that says so, to that
// element and no other, so a copy left the person's folder on an element no longer on the page
// (next-repo.mjs's "No folder chosen yet." on a busy machine, the add dialog redrawn as its listing
// answered). An element the new markup does not hold, under the same key at the same depth, is let
// go. Says false, having changed nothing, when none is kept.
function rdAround(el, keep, html) {
  const tpl = document.createElement("template");
  tpl.innerHTML = html;
  const chain = (n, top) => { const c = []; for (; n && n !== top; n = n.parentNode) c.unshift(n); return n === top ? c : null; };
  const twins = new Map();
  for (const f of tpl.content.querySelectorAll(`input, textarea, select, ${RD_PRESSABLE}`)) {
    const k = rdKey(f, tpl.content);
    if (k) twins.set(k, twins.has(k) ? null : f);
  }
  // A label inside a button is what a press lands on, and has no key of its own: it is found from
  // its button's twin by its place in it, and where the button now holds something else, the button
  // itself is what is kept.
  const twinOf = f => {
    const b = f.closest(RD_PRESSABLE);
    const twin = twins.get(rdKey(b && el.contains(b) ? b : f, el));
    if (!twin || !b || b === f || !el.contains(b)) return [f, twin];
    const inside = rdPlace(f, b).reduce((n, i) => n && n.children[i], twin);
    return inside && inside.tagName === f.tagName ? [f, inside] : [b, twin];
  };
  // Old element to new, and new to old, along each kept element's chain.
  const toNew = new Map(), toOld = new Map();
  for (const held of keep) {
    const [f, twin] = twinOf(held);
    const was = twin && chain(f, el), now = twin && chain(twin, tpl.content);
    if (!was || !now || was.length !== now.length) continue;
    if (was.some((n, i) => n.tagName !== now[i].tagName || (toNew.has(n) && toNew.get(n) !== now[i]) || (toOld.has(now[i]) && toOld.get(now[i]) !== n))) continue;
    was.forEach((n, i) => { toNew.set(n, now[i]); toOld.set(now[i], n); });
  }
  if (!toNew.size) return false;
  const place = (into, from) => {
    const want = [...from.childNodes].map(c => toOld.get(c) || c);
    for (const c of [...into.childNodes]) if (!toNew.has(c)) c.remove();
    // What is left in `into` is kept, in the new order (the chains held the same tags at the same
    // depth, so they are in it); the new nodes go in around them.
    let at = into.firstChild;
    for (const n of want) {
      if (n === at) at = at.nextSibling;
      else into.insertBefore(n, at);
    }
    for (const n of want) {
      const put = toNew.get(n);
      if (!put) continue;
      for (const a of [...n.attributes]) if (!put.hasAttribute(a.name)) n.removeAttribute(a.name);
      for (const a of [...put.attributes]) if (n.getAttribute(a.name) !== a.value) n.setAttribute(a.name, a.value);
      place(n, put);
    }
  };
  place(el, tpl.content);
  return true;
}

// What is being pressed in a button or a link, from the press until its click, before the page
// answers it: the element under the pointer, which may be a label inside the button.
const RD_PRESSABLE = 'button, a, summary, [role="button"]';
let rdPressed = null;
const rdPlace = (n, top) => { const p = []; for (; n !== top; n = n.parentElement) p.unshift([...n.parentElement.children].indexOf(n)); return p; };
const rdPress = e => { rdPressed = e.target.nodeType === 1 && e.target.closest(RD_PRESSABLE) ? e.target : null; };
// The press is over, or has become something other than a click, as a dragged tab's has (tabs.js).
const rdRelease = () => { rdPressed = null; };
// A touch says its `mousedown` only when it is let go, and that is when a field is left; so both
// begin a press. The click follows the `mouseup` at once, or never comes.
window.addEventListener("pointerdown", rdPress, true);
window.addEventListener("mousedown", rdPress, true);
window.addEventListener("click", rdRelease, true);
window.addEventListener("pointercancel", rdRelease, true);
window.addEventListener("mouseup", () => { const was = rdPressed; setTimeout(() => { if (rdPressed === was) rdRelease(); }); }, true);

// The `<select>` whose list is open, as far as the page can tell (a browser does not say): from the
// press or the key that opens it until a choice, Escape, Enter, Tab or the focus leaving it. What
// was held back for it is drawn once it closes, after the events that closed it.
let rdOpenMenu = null;
const rdMenuClosed = [];
function rdCloseMenu(e) {
  if (!rdOpenMenu || (e && e.target !== rdOpenMenu)) return;
  rdOpenMenu = null;
  setTimeout(() => { for (const f of rdMenuClosed.splice(0)) f(); });
}
document.addEventListener("mousedown", e => {
  if (e.target.tagName === "SELECT") rdOpenMenu = rdOpenMenu === e.target ? (rdCloseMenu(e), null) : e.target;
}, true);
document.addEventListener("keydown", e => {
  if (e.target.tagName !== "SELECT") return;
  if (["Escape", "Enter", "Tab"].includes(e.key)) rdCloseMenu(e);
  else if (e.key === " " || e.key === "F4" || (e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp"))) rdOpenMenu = e.target;
}, true);
document.addEventListener("change", rdCloseMenu, true);
document.addEventListener("blur", rdCloseMenu, true);

// Where `n` is in `el`, as the tag and class of each element from `el` down to it with its place
// among its parent's children, and the element at such a path: so a scroller is found again in a
// rebuild that draws the same structure.
function rdPath(n, el) {
  const p = [];
  for (; n && n !== el; n = n.parentElement) p.unshift(`${[...n.parentElement.children].indexOf(n)}:${n.tagName}.${n.className}`);
  return p;
}
function rdAt(el, path) {
  let n = el;
  for (const step of path) {
    const i = parseInt(step, 10);
    n = n.children[i];
    if (!n || `${i}:${n.tagName}.${n.className}` !== step) return null;
  }
  return n;
}

const RD_SUBJECT = new WeakMap();
const RD_LATER = new WeakMap();
// Whether anything but `redraw` changed the part since it last drew it: a close that empties it,
// a drag's marks on a tab, a button a handler disabled in place. Such a part no longer holds what
// was drawn, so it is drawn again even when the markup asked for is the same. Not a change: an age
// saying itself again (`tickAges`), and a part inside it that `redraw` draws on its own.
const RD_WATCH = new WeakMap();
const RD_TOUCHED = new WeakSet();
// Whether a change the observer saw is one of the part's own: not an age, not a part inside it
// that `redraw` draws, and not a mark the page sets on an element with `data-fit` from how it is
// laid out (fleet.js's labels that do not fit), which the same markup would be given again.
function rdOwnChange(el, r) {
  if (r.type === "attributes" && r.target.nodeType === 1 && r.target.hasAttribute("data-fit")) return false;
  for (let n = r.target.nodeType === 1 ? r.target : r.target.parentNode; n && n !== el; n = n.parentNode) {
    if (RD_WATCH.has(n) || (n.dataset && n.dataset.ageAt !== undefined)) return false;
  }
  return true;
}
function rdTouched(el) {
  const watch = RD_WATCH.get(el);
  if (!watch) return true;
  if (watch.takeRecords().some(r => rdOwnChange(el, r))) RD_TOUCHED.add(el);
  return RD_TOUCHED.has(el);
}
function rdWatch(el) {
  let watch = RD_WATCH.get(el);
  if (!watch) {
    // The observer's records reach its callback in a microtask after the change, and are gone from
    // `takeRecords` once they have: so the callback keeps the answer.
    watch = new MutationObserver(rs => { if (rs.some(r => rdOwnChange(el, r))) RD_TOUCHED.add(el); });
    watch.observe(el, { subtree: true, childList: true, attributes: true, characterData: true });
    RD_WATCH.set(el, watch);
  }
  watch.takeRecords();
  RD_TOUCHED.delete(el);
}
function redraw(el, html, subject = "") {
  if (!el) return;
  const key = html.replace(RD_AGED, "<age>");
  const drawnFor = el.dataset.subject ?? RD_SUBJECT.get(el);
  const same = drawnFor === subject;
  if (el.dataset.subject !== undefined && !same) el.dataset.subject = subject;
  if (!rdTouched(el) && same && RD_DRAWN.get(el) === key) {
    const stamps = [...html.matchAll(RD_AGED)];
    const drawn = el.querySelectorAll("[data-age-at]");
    if (drawn.length === stamps.length) {
      drawn.forEach((d, i) => { d.dataset.ageSecs = stamps[i][1]; d.dataset.ageAt = stamps[i][2]; });
      if (stamps.length && typeof tickAges === "function") tickAges();
      rdWatch(el);
      return;
    }
  }
  const at = document.activeElement;
  if (same && at && at === rdOpenMenu && el.contains(at)) {
    const waiting = RD_LATER.has(el);
    RD_LATER.set(el, [html, subject]);
    if (!waiting) rdMenuClosed.push(() => {
      const later = RD_LATER.get(el);
      RD_LATER.delete(el);
      if (later) redraw(el, ...later);
    });
    return;
  }
  RD_LATER.delete(el);
  // Where each scroller in the part was scrolled to: a part that holds its own scroller (the repo
  // page's `.rppage`) rebuilt it at the top on every redraw, so an answer landing while the person
  // was scrolled down to Move threw the page back up under their press.
  const scrolled = [...el.querySelectorAll("*")].filter(n => n.scrollTop || n.scrollLeft).map(n => [rdPath(n, el), n.scrollTop, n.scrollLeft]);
  // What the person typed, and where they are, before the part is rebuilt.
  const kept = new Map();
  if (same) for (const f of el.querySelectorAll("input, textarea, select")) {
    if (!rdTyped(f) && !RD_SENT.has(f)) continue;
    const k = rdKey(f, el);
    // Two fields that read alike: neither can be told from the other, so neither is carried.
    if (k) kept.set(k, kept.has(k) ? null : rdWas(f));
  }
  const focusKey = same && at && at !== el && el.contains(at) ? rdKey(at, el) : "";
  const sel = focusKey && typeof at.selectionStart === "number" ? [at.selectionStart, at.selectionEnd, at.selectionDirection] : null;
  // The field being typed in and every file input are never replaced: the part is rebuilt around
  // them (`rdAround`), so the element under the caret, and one a picker will answer, stay on the
  // page through the redraw.
  const typing = focusKey && rdTyped(at) ? at : null;
  // So is a field just pressed that the focus is on its way to: the press takes the focus from the
  // field before, whose change may save and redraw here, before the pressed one has it.
  const inHand = [...new Set([typing, rdTypingIn])].filter(f => f && same && rdTyped(f) && el.contains(f));
  const inHandWas = inHand.map(rdWas);
  const pressed = rdPressed && el.contains(rdPressed) && el !== rdPressed ? [rdPressed] : [];
  const keep = same ? [...el.querySelectorAll('input[type="file"]'), ...inHand, ...pressed] : [];
  if (!(keep.length && rdAround(el, keep, html))) el.innerHTML = html;
  for (const [path, top, left] of scrolled) {
    const n = rdAt(el, path);
    if (n) { n.scrollTop = top; n.scrollLeft = left; }
  }
  RD_DRAWN.set(el, key);
  RD_SUBJECT.set(el, subject);
  if (kept.size) {
    for (const f of el.querySelectorAll("input, textarea, select")) {
      if (inHand.includes(f)) continue;
      const k = rdKey(f, el);
      const was = k && kept.get(k);
      if (was) rdSettle(f, was);
    }
  }
  inHand.forEach((f, i) => { if (f.isConnected) rdSettle(f, inHandWas[i]); });
  twBack(el);
  rdWatch(el);
  if (!focusKey || (typing && document.activeElement === typing)) return;
  const back = [...el.querySelectorAll("input, textarea, select, button, a, [tabindex]")].find(f => rdKey(f, el) === focusKey);
  if (!back) return;
  back.focus({ preventScroll: true });
  if (sel && typeof back.setSelectionRange === "function") {
    try { back.setSelectionRange(sel[0], sel[1], sel[2]); } catch { /* not a text field */ }
  }
}

// ---------- a key typed into a field that has gone ----------
//
// A field can still go while it is typed in: the question it answers is withdrawn, a step is done
// elsewhere, a read fails. The focus then falls to the page, and the rest of the word arrives there
// as page keys: `n` opens the new-box palette, and in the Inbox a digit answers the next question.
// So those keys stay the field's until the person does something that leaves it: a press, Tab,
// Escape, the Enter that sends (a plain Enter in a textarea is a new line), or the focus going to
// something else. A press on a field puts them in it. Every listener for plain keys asks
// `keyIsTyped`, not where the key landed.
const rdTakesText = t => !!t && t.nodeType === 1 && (rdTyped(t) || t.isContentEditable);
let rdTypingIn = null;              // the field the person is in or pressed, on the page or taken off it
const rdFieldKeys = new WeakSet();  // the keydowns that belong to a field that has gone
window.addEventListener("focusin", e => { rdTypingIn = rdTakesText(e.target) ? e.target : null; }, true);
window.addEventListener("pointerdown", e => { rdTypingIn = rdTakesText(e.target) ? e.target : null; }, true);
window.addEventListener("keydown", e => {
  if (rdTakesText(e.target)) rdTypingIn = e.target;
  else if (rdTypingIn && !rdTypingIn.isConnected) rdFieldKeys.add(e);
  else rdTypingIn = null;
  const sends = e.key === "Enter" && rdTypingIn && (rdTypingIn.tagName === "INPUT" || e.metaKey || e.ctrlKey);
  if (sends || e.key === "Escape" || e.key === "Tab") rdTypingIn = null;
}, true);
// Whether a keydown is text for a field: the one it landed in, or the one taken away under it.
function keyIsTyped(e) { return rdTakesText(e.target) || rdFieldKeys.has(e); }
// Whether a keydown is some field's own: text being typed, or a letter that picks in a `<select>`.
function keyIsFields(e) { return ["INPUT", "SELECT"].includes(e.target.tagName) || keyIsTyped(e); }
// Whether anything has been typed on this page since it loaded, for what would drop it (the reload
// after an update, update.js). It stays true once text was sent or saved: which fields still hold
// something is known to each part alone, and being wrong the other way loses what was typed. A
// terminal's text is the box's, and a search is nothing to keep.
let rdPageTyped = false;
window.addEventListener("input", e => {
  if (rdTakesText(e.target) && !e.target.closest(".thost, #pal, [type=search]")) rdPageTyped = true;
}, true);
