// ---------- Inbox (a placeholder for SKEIN-1587) ----------
//
// The rows of `/api/queue` as the server orders them, one line each. The real Inbox — the list
// beside the selected item, its answers and what led up to it — is guide 1.3.
function renderInbox() {
  const list = document.getElementById("inboxlist");
  const n = NX.queue.length;
  document.getElementById("inboxsub").textContent = n ? `${n} need${n === 1 ? "s" : ""} you` : "";
  if (!n) {
    list.innerHTML = `<div class="note">${NX.queueAt ? "Nothing needs you." : "Reading what needs you…"}</div>`;
    return;
  }
  const since = Date.now() - NX.queueAt;
  list.innerHTML = NX.queue.map(r => `<div class="qrow" data-row="${esc(r.name)}">`
    + `<span class="qtop"><span class="tag">${esc(r.source || r.need || "")}</span>`
    + `<span class="from">${esc([r.name, r.repo].filter(Boolean).join(" · "))}</span>`
    + `<span class="age">${esc(ageNow(r.waiting_secs, since))}</span></span>`
    + `<span>${esc(r.headline || r.state || "")}</span></div>`).join("");
}
