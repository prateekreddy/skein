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
//   clears its field does. A checkbox, a radio or a `<select>` is not carried: a click or a
//   choice in one is an act the page answers at once, and what it is drawn with is the page's
//   record of that answer, a refusal included.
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
//
// A field is the same field when it has the same tag, `id` and `data-*` attributes
// (`data-other="0"`, `data-set="name"`); one with no `id` and no `data-*` is not carried. And it is
// the same field only while the part shows the same thing: `subject` names what that is (the
// repo on a repo page, the item in the Inbox's detail), and a redraw for another subject carries
// nothing, so text typed for one repo or one question never lands in the next one's field.

const RD_DRAWN = new WeakMap();
const RD_AGED = /<span class="[^"]*" data-age-secs="([^"]*)" data-age-at="([^"]*)">[^<]*<\/span>/g;

// The key a field is found by after a redraw, or "" for one that has none.
function rdKey(f) {
  const data = [...f.attributes].filter(a => a.name.startsWith("data-")).map(a => `${a.name}=${a.value}`).sort();
  return f.id || data.length ? `${f.tagName}#${f.id}[${data.join(",")}]` : "";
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


// Rebuild `el` from `html` around `keep`, the elements the person is acting in, keeping each of
// them and every element it sits in: everything else in the part is the new markup's, and each kept
// element takes the new markup's attributes and, inside it, the new markup's other children.
//
// Which elements: the field being typed in, and every file input. Replacing the field with a copy,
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
  for (const f of tpl.content.querySelectorAll("input, textarea, select")) {
    const k = rdKey(f);
    if (k) twins.set(k, twins.has(k) ? null : f);
  }
  // Old element to new, and new to old, along each kept element's chain.
  const toNew = new Map(), toOld = new Map();
  for (const f of keep) {
    const twin = twins.get(rdKey(f));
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
  const same = RD_SUBJECT.has(el) && RD_SUBJECT.get(el) === subject;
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
  if (same) for (const f of el.querySelectorAll("input, textarea")) {
    if (!rdTyped(f)) continue;
    const k = rdKey(f);
    if (k && !kept.has(k) && rdValue(f) !== rdDrawnValue(f)) kept.set(k, { drawn: rdDrawnValue(f), now: rdValue(f) });
  }
  const focusKey = same && at && at !== el && el.contains(at) ? rdKey(at) : "";
  const sel = focusKey && typeof at.selectionStart === "number" ? [at.selectionStart, at.selectionEnd, at.selectionDirection] : null;
  // The field being typed in and every file input are never replaced: the part is rebuilt around
  // them (`rdAround`), so the element under the caret, and one a picker will answer, stay on the
  // page through the redraw.
  const typing = focusKey && rdTyped(at) ? at : null;
  const drawnBefore = typing ? rdDrawnValue(typing) : "";
  const keep = same ? [...el.querySelectorAll('input[type="file"]')] : [];
  if (typing) keep.push(typing);
  if (!(keep.length && rdAround(el, keep, html))) el.innerHTML = html;
  for (const [path, top, left] of scrolled) {
    const n = rdAt(el, path);
    if (n) { n.scrollTop = top; n.scrollLeft = left; }
  }
  RD_DRAWN.set(el, key);
  RD_SUBJECT.set(el, subject);
  if (kept.size) {
    for (const f of el.querySelectorAll("input, textarea")) {
      if (f === typing) continue;
      const k = rdTyped(f) && rdKey(f);
      const was = k && kept.get(k);
      // Drawn with what it was drawn with before: the page said nothing new, so the person's stands.
      if (was && rdDrawnValue(f) === was.drawn) f.value = was.now;
    }
  }
  // The field kept through it takes a new value only when the page draws it a new one.
  if (typing && typing.isConnected && rdDrawnValue(typing) !== drawnBefore) typing.value = rdDrawnValue(typing);
  rdWatch(el);
  if (!focusKey || (typing && document.activeElement === typing)) return;
  const back = [...el.querySelectorAll("input, textarea, select, button, a, [tabindex]")].find(f => rdKey(f) === focusKey);
  if (!back) return;
  back.focus({ preventScroll: true });
  if (sel && typeof back.setSelectionRange === "function") {
    try { back.setSelectionRange(sel[0], sel[1], sel[2]); } catch { /* not a text field */ }
  }
}
