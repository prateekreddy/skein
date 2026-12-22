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
// - **An open menu stays open.** A `<select>` with focus may have its list open, and nothing put
//   back after a rebuild reopens it, so a part holding the focused `<select>` is redrawn when the
//   focus leaves it, with the last markup asked for. Not once a choice is made in it: a choice
//   closes the list, and the page's answer to it is drawn at once.
// - **Focus and the caret stay in the field.** The field that had focus has it again, with the
//   same selection.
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


const RD_SUBJECT = new WeakMap();
const RD_LATER = new WeakMap();
// Whether anything but `redraw` changed the part since it last drew it: a close that empties it,
// a drag's marks on a tab, a button a handler disabled in place. Such a part no longer holds what
// was drawn, so it is drawn again even when the markup asked for is the same. Not a change: an age
// saying itself again (`tickAges`), and a part inside it that `redraw` draws on its own.
const RD_WATCH = new WeakMap();
const RD_TOUCHED = new WeakSet();
// Whether a change the observer saw is one of the part's own, not an age or a part inside it.
function rdOwnChange(el, r) {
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
  if (same && at && at.tagName === "SELECT" && el.contains(at) && rdValue(at) === rdDrawnValue(at)) {
    const waiting = RD_LATER.has(el);
    RD_LATER.set(el, [html, subject]);
    if (!waiting) at.addEventListener("blur", () => {
      const later = RD_LATER.get(el);
      RD_LATER.delete(el);
      if (later) redraw(el, ...later);
    }, { once: true });
    return;
  }
  RD_LATER.delete(el);
  // What the person typed, and where they are, before the part is rebuilt.
  const kept = new Map();
  if (same) for (const f of el.querySelectorAll("input, textarea")) {
    if (!rdTyped(f)) continue;
    const k = rdKey(f);
    if (k && !kept.has(k) && rdValue(f) !== rdDrawnValue(f)) kept.set(k, { drawn: rdDrawnValue(f), now: rdValue(f) });
  }
  const focusKey = same && at && at !== el && el.contains(at) ? rdKey(at) : "";
  const sel = focusKey && typeof at.selectionStart === "number" ? [at.selectionStart, at.selectionEnd, at.selectionDirection] : null;
  el.innerHTML = html;
  RD_DRAWN.set(el, key);
  RD_SUBJECT.set(el, subject);
  if (kept.size) {
    for (const f of el.querySelectorAll("input, textarea")) {
      const k = rdTyped(f) && rdKey(f);
      const was = k && kept.get(k);
      // Drawn with what it was drawn with before: the page said nothing new, so the person's stands.
      if (was && rdDrawnValue(f) === was.drawn) f.value = was.now;
    }
  }
  rdWatch(el);
  if (!focusKey) return;
  const back = [...el.querySelectorAll("input, textarea, select, button, a, [tabindex]")].find(f => rdKey(f) === focusKey);
  if (!back) return;
  back.focus({ preventScroll: true });
  if (sel && typeof back.setSelectionRange === "function") {
    try { back.setSelectionRange(sel[0], sel[1], sel[2]); } catch { /* not a text field */ }
  }
}
