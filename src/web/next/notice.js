// ---------- Notices (SKEIN-1651) ----------
//
// Something the page has to say that outlives the view it happened in: a box deleted with
// something left for the person to do, said after the box's view is gone. A notice is drawn above
// whichever place is showing and stays until it is closed; it is never a browser alert, which
// blocks the page and leaves nothing to read afterwards. Lost on a reload, like the rest of what
// the page was told and did not store.
//
// The strip is made here rather than written into the shell, so a page with nothing to say has
// no element for it.
const notices = [];
let noticeSeq = 0;
function notice(text, tone) {
  if (!text) return;
  notices.push({ id: ++noticeSeq, text: String(text), tone: tone || "" });
  renderNotices();
}
function closeNotice(id) {
  const i = notices.findIndex(n => n.id === id);
  if (i < 0) return;
  notices.splice(i, 1);
  renderNotices();
}
function renderNotices() {
  let el = document.getElementById("notices");
  if (!notices.length) { if (el) el.remove(); return; }
  if (!el) {
    el = document.createElement("div");
    el.id = "notices";
    el.setAttribute("role", "status");
    el.setAttribute("aria-label", "Notices");
    el.addEventListener("click", e => {
      const b = e.target.closest("button[data-notice]");
      if (b) closeNotice(Number(b.dataset.notice));
    });
    document.getElementById("main").insertBefore(el, document.getElementById("view"));
  }
  el.innerHTML = notices.map(n => `<div class="notice${n.tone ? ` ${n.tone}` : ""}" data-notice="${n.id}">`
    + `<span class="ntext">${esc(n.text)}</span>`
    + `<button type="button" class="btn quiet" data-notice="${n.id}" aria-label="Close this notice">Close</button></div>`).join("");
}

// ---------- the host terminal's floor (SKEIN-1944) ----------
// Where a delete or a stored key's removal used to be pressed: what it is, said plainly, and the
// request to send from the Mac instead, whole and copyable (cockpit/src/hostfloor.mjs builds it).
// The page never sends these: the server refuses them to the cockpit's credential.
function hostFloorHtml(what, line) {
  return `<div class="hostfloor" data-hostfloor><div class="hfsays">${esc(hostSays(what))}</div>`
    + `<span class="hfcmd"><span class="mono">${esc(line)}</span>`
    + `<button type="button" class="btn quiet" data-hostcopy="${esc(line)}">Copy</button></span></div>`;
}
document.addEventListener("click", e => {
  const copy = e.target.closest("[data-hostcopy]");
  if (!copy) return;
  try { navigator.clipboard?.writeText(copy.dataset.hostcopy).catch(() => {}); } catch { /* a convenience */ }
  copy.textContent = "Copied";
});
