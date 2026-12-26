// ---------- Fleet: what still runs and belongs to no box (SKEIN-2126) ----------
//
// Under Memory on the Fleet page, only when there is something to say (`leftRunning`,
// cockpit/src/leftrunning.mjs). The server looks on a loop of its own, so `/api/health` is asked when
// the event stream says that loop ended a pass, and on no clock here.
const LR = { unowned: null, seen: "", every: 0, asking: "" };

async function leftRunningLooked(list) {
  const pass = leftRunningPass(list, LR.seen);
  if (!pass || LR.asking === pass.ended) return;
  LR.asking = pass.ended;
  const health = await readJson("/api/health").catch(() => null);
  if (LR.asking !== pass.ended) return;   // a later pass is being read
  LR.asking = "";
  if (!health) return;                    // not seen, so the next event asks again
  Object.assign(LR, { unowned: health.unowned, seen: pass.ended, every: pass.every });
  renderFleet();
}

function leftRunningPart() {
  const left = leftRunning(LR.unowned, LR.every);
  if (!left) return "";
  return `<section class="fheavy fleft" id="fleetleft" aria-label="Left running">`
    + `<div class="fhtitle"><span class="fjtitle">Left running</span><span class="dim">${esc(left.note)}</span></div>`
    + left.said.map((s, i) => `<div class="flsaid"><p>${esc(s.text)}</p>`
      + s.offers.map((o, j) => `<div class="floffer"><span class="dim">${esc(o.lead)}</span>`
        + repoCommand(`fleetleft-${i}-${j}`, o.command)
        + (o.warn ? `<span class="flwarn">${esc(o.warn)}</span>` : "") + `</div>`).join("")
      + `</div>`).join("")
    + `</section>`;
}
// "Copied" only once it is; a page with no clipboard selects the command for the person's own copy.
document.getElementById("fleetlist").addEventListener("click", e => {
  const copy = e.target.closest("#fleetleft [data-copy]");
  if (!copy) return;
  const select = () => getSelection().selectAllChildren(copy.previousElementSibling);
  if (!navigator.clipboard?.writeText) { select(); return; }
  navigator.clipboard.writeText(copy.dataset.copy).then(() => { copy.textContent = "Copied"; }, select);
});
