// ---------- Fleet (a placeholder for SKEIN-1587) ----------
//
// Every box from `/api/boxes`, one line each, and the count of heavy jobs. The real page — usage
// per box, machines, the jobs list — is guide 1.8.
function renderFleet() {
  const list = document.getElementById("fleetlist");
  const jobs = NX.jobs && Array.isArray(NX.jobs.jobs) ? NX.jobs.jobs.length : 0;
  document.getElementById("fleetsub").textContent =
    `${NX.boxes.length} box${NX.boxes.length === 1 ? "" : "es"} · ${jobs} heavy job${jobs === 1 ? "" : "s"}`;
  if (!NX.boxes.length) {
    list.innerHTML = `<div class="note">${NX.boxesAt ? "No boxes yet." : "Reading the fleet…"}</div>`;
    return;
  }
  const rows = [...NX.boxes].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  list.innerHTML = rows.map(b => `<div class="frow">`
    + `<div style="min-width:0;display:flex;flex-direction:column;gap:1px"><button type="button" class="fn" data-box="${esc(b.name)}"><span class="dot ${railDot(b.state, groupOf)}"></span>${esc(b.name)}</button>`
    + `<span class="fw">${esc([b.repo, b.branch].filter(Boolean).join(" · "))}</span></div>`
    + `<div style="min-width:0;display:flex;flex-direction:column;gap:1px"><span style="font-size:12px;font-weight:600">${esc(labelOf(b.state))}</span>`
    + `<span class="fs">${esc(b.task || b.headline || "")}</span></div>`
    + `<span class="fa">${esc(b.age || "")}</span></div>`).join("");
}
document.getElementById("fleetlist").addEventListener("click", e => {
  const b = e.target.closest("[data-box]");
  if (b) openBox(b.dataset.box);
});
