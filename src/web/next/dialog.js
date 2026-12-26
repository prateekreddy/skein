// ---------- the dialog layer: what every popup does as a dialog (SKEIN-1773) ----------
//
// The page has seven popups over it: the palette (`#pal`), Add a repo (`#addrepo`), the mailbox
// reader (`#mailbox`), a repo's Remove (`#rprmbox`), its Move (`#rpmovebox`), Bring it back and Delete the
// copy here once it has moved (`#rpmvbox`), and the agent's sign-in (`#loginterm`). Each says how it opens, how it draws and how it closes; this file does the rest,
// once, so a popup added later gets it by being named in `DLG_LIST` rather than by its author
// remembering five things: patched one popup at a time, each patch covers only what its author
// was looking at.
//
// * **Watched, not called.** Each popup's own open and close end in the DOM changing — `#pal`'s
//   `open` class, the overlays' `hidden`, `#rprmbox` made and removed — so the layer follows the DOM
//   with a MutationObserver instead of trusting every path to make a call.
// * **A click outside closes it only when both the press and the release are on the backdrop**, with
//   the primary button (SKEIN-1246). A `click`'s target is the nearest element holding both ends, so a
//   drag from a field out of the card "clicks" the backdrop, and a press on the backdrop that ends
//   inside is a click there too. A right click opens a menu and a middle click pastes on Linux;
//   neither is "dismiss this".
// * **Escape closes the popup on top** and no listener after this one sees the key, so the page's
//   keys behind it never move. Not the sign-in's: Escape there is a key the agent in it needs, and
//   that popup closes by its Close alone, as it does on a click outside.
// * **The page's keys stand still while one is open.** `dlgOpen()` is what boot.js, the Inbox and
//   the transcript search ask, so "/" does not reach the rail filter behind a popup.
// * **Focus goes in, stays in, survives a redraw, and comes back.** In, to the first field (or the
//   close button, or the card), unless the opener already put it inside. Tab and Shift+Tab cycle
//   inside the popup. A popup redrawn by `innerHTML` (Remove when its repo page re-reads, the
//   mailbox every five seconds) replaces the element that had the focus; the one standing in its
//   place, by id or by position, gets it back with its caret. On close, the focus returns to where
//   it was before the popup opened, unless something has taken it since.
// * **The card is a named modal dialog**: `aria-modal="true"`, set here at every draw, since each
//   popup draws its card anew.

// [overlay id, its close for Escape and a click outside — null for one that closes itself only].
const DLG_LIST = [
  ["pal", () => closePalette()],
  ["addrepo", () => closeAddRepo()],
  ["mailbox", () => closeMailboxReader()],
  ["rprmbox", () => closeRepoRemove()],
  ["rpmovebox", () => closeRepoMove()],
  ["rpmvbox", () => closeRepoMoveBox()],
  ["loginterm", null],
];
const DLG_CLOSE = new Map(DLG_LIST);
const DLG_FOCUSABLE = "input:not([type=hidden]):not([disabled]), select:not([disabled]), textarea:not([disabled]), "
  + "button:not([disabled]), a[href], summary, [tabindex]:not([tabindex='-1'])";
const DLG_FIELD = "input:not([type=hidden]):not([type=checkbox]):not([type=radio]):not([disabled]), select:not([disabled]), textarea:not([disabled])";
const dlgStack = [];               // the open overlays, the one on top last
const dlgReturn = new Map();       // overlay id -> the element the focus was on before it opened
const dlgHad = new Map();          // overlay id -> { el, id, at, start, end }: what had the focus inside it
let dlgPressed = null;             // the backdrop a primary press landed on, until its release
let dlgLastOutside = null;         // the last element focused outside every popup

const dlgShown = el => el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden";
function dlgIsOpen(el) {
  if (!el || !el.isConnected) return false;
  return el.id === "pal" ? el.classList.contains("open") : !el.hidden;
}
function dlgOpen() { return DLG_LIST.some(([id]) => dlgIsOpen(document.getElementById(id))); }
function dlgTop() {
  for (let i = dlgStack.length - 1; i >= 0; i--) {
    const el = document.getElementById(dlgStack[i]);
    if (dlgIsOpen(el)) return el;
  }
  return null;
}
function dlgCard(ov) {
  const card = ov.querySelector("[role=dialog]");
  if (!card) return null;
  if (card.getAttribute("aria-modal") !== "true") card.setAttribute("aria-modal", "true");
  if (!card.hasAttribute("tabindex")) card.setAttribute("tabindex", "-1");
  return card;
}
const dlgItems = ov => [...ov.querySelectorAll(DLG_FOCUSABLE)].filter(dlgShown);
function dlgFocusIn(ov) {
  const card = dlgCard(ov);
  const first = [...ov.querySelectorAll(DLG_FIELD)].find(dlgShown)
    || [...ov.querySelectorAll('button[aria-label="Close"]')].find(dlgShown) || dlgItems(ov)[0] || card;
  if (first) try { first.focus({ preventScroll: true }); } catch { /* detached */ }
}
// After a redraw: the element that had the focus is gone and nothing has it now, so the one in its
// place does — the same id, or failing that the same place in the popup's tab order.
function dlgKeepFocus(ov) {
  const had = dlgHad.get(ov.id);
  if (!had || had.el.isConnected) return;
  const now = document.activeElement;
  if (now && now !== document.body && now.isConnected) return;
  const again = (had.id && ov.querySelector(`#${CSS.escape(had.id)}`)) || (had.at >= 0 && dlgItems(ov)[had.at]);
  if (!again || !dlgShown(again)) return;
  try { again.focus({ preventScroll: true }); } catch { return; }
  if (had.start != null) try { again.setSelectionRange(had.start, had.end); } catch { /* not a text field */ }
  dlgNote(again);
}
function dlgNote(el) {
  const ov = DLG_LIST.map(([id]) => document.getElementById(id)).find(o => o && o.contains(el));
  if (!ov) { if (el && el !== document.body) dlgLastOutside = el; return; }
  let start = null, end = null;
  try { start = el.selectionStart; end = el.selectionEnd; } catch { /* not a text field */ }
  dlgHad.set(ov.id, { el, id: el.id, at: dlgItems(ov).indexOf(el), start, end });
}
document.addEventListener("focusin", e => dlgNote(e.target), true);
// The caret moves without a focus event; it is read again on each key and click inside a popup.
document.addEventListener("keyup", e => { if (dlgTop()?.contains(e.target)) dlgNote(e.target); }, true);
document.addEventListener("mouseup", e => { if (dlgTop()?.contains(document.activeElement)) dlgNote(document.activeElement); }, true);

function dlgChanged() {
  for (const [id] of DLG_LIST) {
    const el = document.getElementById(id);
    const open = dlgIsOpen(el);
    const at = dlgStack.indexOf(id);
    if (open && at < 0) {
      dlgStack.push(id);
      dlgReturn.set(id, dlgLastOutside);
      // What an opener focused inside before this ran (Remove's name field) is kept: it is the
      // focus the next redraw has to put back.
      if (!el.contains(dlgHad.get(id)?.el)) dlgHad.delete(id);
      dlgCard(el);
      if (!el.contains(document.activeElement)) dlgFocusIn(el);
    } else if (open) {
      dlgCard(el);
      dlgKeepFocus(el);
    } else if (at >= 0) {
      dlgStack.splice(at, 1);
      dlgHad.delete(id);
      let back = dlgReturn.get(id);
      dlgReturn.delete(id);
      // Redrawn while the popup was open (Remove's button, when its repo page re-read): the element
      // standing in its place, by id.
      if (back && !back.isConnected && back.id) back = document.getElementById(back.id);
      const now = document.activeElement;
      if ((!now || now === document.body || (el && el.contains(now))) && back && back.isConnected && dlgShown(back)) {
        try { back.focus({ preventScroll: true }); } catch { /* gone */ }
      }
    }
  }
}
// The static overlays are watched for their open state and their redraws; A repo's three are
// made on open, so the body's own children are watched for them, each from when it appears. The
// sign-in's insides are a terminal, whose redraws are its own, so only its `hidden` is watched.
const dlgObserver = new MutationObserver(dlgChanged);
function dlgWatch(el) {
  if (!el || el.dlgWatched) return;
  el.dlgWatched = true;
  dlgObserver.observe(el, el.id === "loginterm"
    ? { attributes: true, attributeFilter: ["hidden", "class"] }
    : { attributes: true, attributeFilter: ["hidden", "class"], childList: true, subtree: true });
}
for (const [id] of DLG_LIST) dlgWatch(document.getElementById(id));
new MutationObserver(() => { for (const [id] of DLG_LIST) dlgWatch(document.getElementById(id)); dlgChanged(); })
  .observe(document.body, { childList: true });

// A click outside: the press and the release both on the backdrop, with the primary button.
function dlgBackdrop(t) {
  return t && t.id && DLG_CLOSE.get(t.id) && dlgIsOpen(t) && t === dlgTop() ? t : null;
}
document.addEventListener("mousedown", e => { dlgPressed = e.button === 0 ? dlgBackdrop(e.target) : null; }, true);
document.addEventListener("mouseup", e => {
  const ov = dlgPressed;
  dlgPressed = null;
  if (ov && e.button === 0 && e.target === ov && dlgIsOpen(ov)) DLG_CLOSE.get(ov.id)();
}, true);

// First in the capture phase at the window, so a popup's Escape and Tab are the popup's wherever the
// focus is — a field inside it, the page behind it, or nothing.
window.addEventListener("keydown", e => {
  const top = dlgTop();
  if (!top) return;
  if (e.key === "Escape" && !e.isComposing) {
    const close = DLG_CLOSE.get(top.id);
    if (!close) return;
    e.preventDefault(); e.stopPropagation();
    close();
  } else if (e.key === "Tab" && !e.altKey && !e.ctrlKey && !e.metaKey && !e.target.closest?.(".xterm")) {
    const items = dlgItems(top);
    const i = items.indexOf(document.activeElement);
    if (!items.length) { e.preventDefault(); return; }
    if (i < 0) { e.preventDefault(); items[e.shiftKey ? items.length - 1 : 0].focus(); }
    else if (!e.shiftKey && i === items.length - 1) { e.preventDefault(); items[0].focus(); }
    else if (e.shiftKey && i === 0) { e.preventDefault(); items[items.length - 1].focus(); }
  }
}, true);
