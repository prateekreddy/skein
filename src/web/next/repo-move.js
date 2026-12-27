// ---------- Move to another machine (SKEIN-1750, `docs/designs/move-a-repo.md` screen 13) ----------
//
// The dialog a repo page's "Move to another machine…" opens. On the left: To, each paired machine
// (`GET /api/machine/peers`), one that holds no repos or does not answer greyed with why, and
// "Save to a file to carry over"; What goes, ticked, with sizes (`GET /api/repos/<id>/move-plan`),
// the download caches unticked; what never travels, and what is not moved, Docker named; the warning
// when agents are mid-turn or heavy jobs run, read off the box list and `NX.jobs`. On the right, the
// five steps, ticked as `GET /api/repos/<id>/move-progress` reports them. The words are
// cockpit/src/movedlg.mjs's.
//
// **By file** (owner's answer 2): always sealed with a passphrase, typed twice here and once on the
// other machine. `POST /api/repos/<id>/move-to-file` runs `skein send-repo --seal`, which stops the
// boxes, packs the repo and seals it into skein's moves folder; the dialog then offers the file to
// download (`GET /api/repos/<id>/move-file`) and says where it is on this machine. Cancel, until the
// file is whole, stops the command, removes what it wrote and unarchives the repo
// (`POST /api/repos/<id>/move-cancel`). The other machine imports it from Settings, Import a repo
// (`POST /api/repo-imports` with the file's bytes, then `POST /api/repo-imports/<ticket>` with
// `{"passphrase"}`), and its import's code is carried back as the repo page's move rows say.
//
// **Waiting** (owner's answer 3): when agents are mid-turn, "Wait for the agents, then move" is the
// first button and "Move now" the second. The wait is this page's: it starts the move when the box
// list shows no agent of the repo mid-turn and no heavy job of it running, and closing the dialog
// calls the wait off with nothing stopped.
//
// **To a paired machine** (SKEIN-1805): `POST /api/repos/<id>/move-to-machine` asks that machine
// for room first, and its refusal (out of room, the repo already there, Holds repos and boxes off)
// is said here with nothing stopped. Then the server stops and packs the repo, streams it over the
// machine port, and carries the import's code back, which starts it there; the steps tick `send`,
// `check` and `start` as the progress reports them. Cancel works until the whole stream has gone.
const repoMoveEl = () => document.getElementById("rpmovebox");
const repoMoveFresh = id => ({
  id, open: false, plan: null, peers: null, peersUnread: "", protocol: null, to: "", caches: false, pass: "", again: "",
  phase: "choose", progress: null, said: "", busy: false, poll: 0,
});
let MV = repoMoveFresh("");

// The repo page's offer, under Move, for a repo that runs here.
function repoMoveOffer() {
  return `<div class="rpshead rpsub">Move</div><div class="rpset" data-row="moveoffer"><div class="rpsk"><span class="rpsl">Another machine</span>`
    + `<button type="button" class="btn" id="rpmove">Move to another machine…</button></div>`
    + `<span class="rpwhen">Takes its boxes with their work, its shared folder, memories, rules and settings. Never its tokens or logins. Lists what goes and its size before anything stops.</span></div>`;
}
// What of the work a move did not carry, so that it is copied out before the copy here goes: `paths`
// as the server lists them, none said when there are none.
function repoMoveLeftHtml(paths, id) {
  if (!paths || !paths.length) return "";
  return `<div class="rpsaid bad" id="${id}">These did not go with the move, and the only copy of each is here. Copy out what you need before you delete the copy here.`
    + paths.map(p => `<div class="mono rpmvpath">${esc(p)}</div>`).join("") + `</div>`;
}
// On a repo moving by file, the file again: to download, or to see how its writing goes.
function repoMoveFileRow(rec) {
  const to = rec && rec.moving && rec.moving.to;
  // Once the move arrived the file is removed from the moves folder (SKEIN-1806).
  if (!to || !to.file || rec.moving.arrived) return "";
  return `<div class="rpmvbtns"><a class="btn" id="rpmovefile" href="${keyed(`/api/repos/${encodeURIComponent(rec.id)}/move-file`)}" download>Download the sealed file</a>`
    + `<button type="button" class="btn quiet" id="rpmoveshow">How the move goes</button></div>`
    + `<span class="rpwhen">It is at <span class="mono">${esc(to.file)}</span> on this machine.</span>`;
}

// What a restart of skein during its move left, on the repo's page: nothing else says it, since the
// dialog that followed the move is gone.
function repoMoveRestartedRow(rec) {
  const r = repoMoveRestarted(rec);
  if (!r) return "";
  return `<div class="rpsaid" id="rpmvrestarted" aria-live="polite">${esc(r.says)}</div>`
    + (r.open && !rec.moving.to.file ? `<div class="rpmvbtns"><button type="button" class="btn" id="rpmoveshow">How the move goes</button></div>` : "");
}

async function openRepoMove(id, showProgress) {
  // A move that has ended is not what Move to another machine opens on again: it starts afresh.
  const ended = MV.progress && ["done", "failed", "cancelled"].includes(MV.progress.stage);
  if (MV.id !== id || (!showProgress && MV.phase === "running" && ended)) { clearInterval(MV.poll); MV = repoMoveFresh(id); }
  MV.open = true;
  if (showProgress && MV.phase === "choose") MV.phase = "running";
  renderRepoMove();
  if (MV.phase === "running") { repoMovePoll(); return; }
  const [plan, peers] = await Promise.all([
    ask(`/api/repos/${encodeURIComponent(id)}/move-plan`).catch(e => ({ error: e.message })),
    readJson("/api/machine/peers").catch(() => null),
  ]);
  if (MV.id !== id) return;
  MV.plan = plan;
  MV.peers = peers && Array.isArray(peers.peers) ? peers.peers : [];
  MV.peersUnread = peers ? cannotRead(peers.peers_unread) : "";
  MV.protocol = peers ? peers.protocol : null;
  renderRepoMove();
}
function closeRepoMove() {
  // A wait is the page's own, so closing calls it off; a move already running goes on, and the
  // repo page shows it.
  if (MV.phase === "waiting") MV.phase = "choose";
  clearInterval(MV.poll); MV.poll = 0;
  MV.open = false; MV.pass = ""; MV.again = "";
  renderRepoMove();
}

function repoMoveTargetHtml() {
  const rows = moveTargets(MV.peers, MV.protocol, fleetAgo);
  const peers = MV.peers === null ? `<div class="dim">Asking which machines are paired…</div>`
    : rows.length ? rows.map(t => `<label class="mvto${t.ok ? "" : " off"}" data-to="${esc(t.id)}"><input type="radio" name="mvto" value="${esc(t.id)}"${MV.to === t.id ? " checked" : ""}${t.ok ? "" : " disabled"}>`
      + `<span class="mvtn">${esc(t.name)}</span><span class="dim mvts">${esc(t.says)}</span></label>`).join("")
    : MV.peersUnread ? `<div class="rpsaid bad" id="mvpeersunread">${esc(MV.peersUnread)}</div>`
    : `<div class="dim">No machine is paired. Pair one under Settings, Other machines.</div>`;
  return `<div class="mvsec"><div class="lab">To</div>${peers}`
    + `<div class="dim">A machine that is not listed, or not reachable from here?</div>`
    + `<label class="mvto" data-to="file"><input type="radio" name="mvto" value="file"${MV.to === "file" ? " checked" : ""}><span class="mvtn">Save to a file to carry over</span>`
    + `<span class="dim mvts">Sealed with a passphrase you type here and again on the other machine.</span></label></div>`;
}
function repoMoveGoesHtml() {
  // While the repo is measured its rows are drawn already, each size "measuring…", with the boxes
  // this page knows and a line kept for each of the plan's two notes, so the answer fills them in
  // rather than pushing Cancel and Move down under a press (SKEIN-2030).
  const measuring = !MV.plan;
  const unknown = { bytes: 0, size: "measuring…" };
  const p = MV.plan || {
    boxes: (NX.boxes || []).filter(b => b.repo === MV.id).map(b => ({ key: b.name, size: "…" })),
    boxes_total: unknown, shared: unknown, memories: unknown, caches: unknown, total: unknown, total_with_caches: unknown,
    free: null, never_sent: "\u00a0", not_moved: "\u00a0",
  };
  const g = moveGoes(p, MV.caches);
  return `<div class="mvsec" id="mvgoes"${measuring ? ` aria-busy="true"` : ""}><div class="lab">What goes</div>`
    + g.rows.map(r => `<label class="mvgo" data-go="${r.key}"><input type="checkbox"${r.on ? " checked" : ""}${r.fixed ? " disabled" : ` id="mvcaches"`}>`
      + `<span>${esc(r.label)}</span><span class="mono dim mvsz">${esc(r.size)}</span>${r.says ? `<span class="dim mvgs">${esc(r.says)}</span>` : ""}</label>`).join("")
    + `<div id="mvtotal">${measuring ? "Measuring the repo…" : `About ${esc(g.total)} to write${g.free ? `, ${esc(g.free)} free here` : ""}.${g.tight ? " A file is written and then sealed beside it, which needs about twice that free." : ""}`}</div>`
    + `<div id="mvnever">${esc(p.never_sent)}</div>`
    + `<div class="dim" id="mvnotmoved">${esc(p.not_moved)}</div></div>`;
}
function repoMoveStepsHtml() {
  const peer = MV.to && MV.to !== "file" ? moveTargets(MV.peers, MV.protocol, fleetAgo).find(t => t.id === MV.to) : null;
  const stage = MV.progress ? MV.progress.stage : "";
  // A move under way names its machine itself, so the steps read right when the page reopens it.
  const toName = MV.progress && MV.progress.to ? MV.progress.to : peer ? peer.name : "";
  const size = MV.plan && !MV.plan.error ? moveGoes(MV.plan, MV.caches).total : "";
  const steps = moveSteps(toName, stage, size);
  return `<ol class="mvsteps" id="mvsteps">${steps.map((s, i) => `<li data-step="${i + 1}" class="${s.done ? "done" : s.now ? "now" : ""}${s.there ? " there" : ""}">`
    + `<span class="mvtick">${s.done ? "✓" : s.now ? "…" : ""}</span>${esc(s.text)}</li>`).join("")}</ol>`
    + (MV.progress && ["pack", "seal"].includes(stage) ? `<div class="dim" id="mvwritten">Written so far: ${esc(MV.progress.written_size)}</div>` : "")
    + (MV.progress && stage === "send" ? `<div class="dim" id="mvwritten">Sent so far: ${esc(MV.progress.written_size)} of ${esc(MV.progress.bytes_size)}</div>` : "");
}

function renderRepoMove() {
  let el = repoMoveEl();
  if (!MV.open) { if (el) el.remove(); return; }
  if (!el) {
    el = document.createElement("div");
    el.id = "rpmovebox";
    el.className = "rpover";
    document.body.appendChild(el);
  }
  const id = MV.id;
  const p = MV.plan;
  const flight = moveInFlight(NX.boxes, NX.jobs, id, groupOf);
  const file = MV.to === "file";
  const peer = MV.to && !file ? moveTargets(MV.peers, MV.protocol, fleetAgo).find(t => t.id === MV.to) : null;
  const problem = file ? movePassProblem(MV.pass, MV.again) : "";
  let left = "";
  let foot = "";
  if (MV.phase === "choose" || MV.phase === "waiting") {
    if (p && p.error) left = `<div class="rpsaid bad" id="mvrefused">${esc(p.error)}</div>`;
    else {
      left = repoMoveTargetHtml() + repoMoveGoesHtml();
      if (peer) left += `<div class="dim" id="mvpeer">${esc(peer.name)} is asked first whether it has room and does not hold ${esc(id)} already; nothing stops here until it says yes. The copy goes over the link between the two machines, and ${esc(id)} starts there once it is checked.</div>`;
      if (file) left += `<div class="mvsec"><label class="rptype">Passphrase<input type="password" id="mvpass" value="${esc(MV.pass)}" autocomplete="new-password"></label>`
        + `<label class="rptype">The same again<input type="password" id="mvagain" value="${esc(MV.again)}" autocomplete="new-password"></label>`
        + `<div class="dim" id="mvpasssays">${esc(problem || "It is not kept anywhere. Without it the file cannot be opened.")}</div>`
        + `<div class="dim" id="mvifnot">If you do not move it, nothing is stopped and ${esc(id)} stays on this machine as it is.</div></div>`;
      if (flight.says) left += `<div class="rpsaid bad" id="mvflight">${esc(flight.says)}</div>`;
    }
    const ready = p && !p.error && (file ? !problem : !!peer) && !MV.busy;
    if (MV.phase === "waiting") {
      left += `<div class="rpsaid" id="mvwaiting" aria-live="polite">Waiting for ${esc(flight.agents.length ? flight.agents.join(", ") : "the heavy jobs")} to finish. Nothing has stopped yet. Keep this open: closing it calls the wait off.</div>`;
      foot = `<button type="button" class="btn" data-mvd="stopwait">Stop waiting</button>`
        + `<button type="button" class="btn" id="mvnow"${ready ? "" : " disabled"}>Move now</button>`;
    } else if (flight.says) {
      foot = `<button type="button" class="btn" data-mvd="close">Cancel</button>`
        + `<button type="button" class="btn" id="mvnow"${ready ? "" : " disabled"}>Move now</button>`
        + `<button type="button" class="btn primary" id="mvwait"${ready ? "" : " disabled"}>Wait for the agents, then move</button>`;
    } else {
      foot = `<button type="button" class="btn" data-mvd="close">Cancel</button>`
        + `<button type="button" class="btn primary" id="mvgo"${ready ? "" : " disabled"}>${esc(MV.busy ? "Starting…" : peer ? `Move to ${peer.name}` : "Save to a file")}</button>`;
    }
  } else {
    const pr = MV.progress || { stage: "stop" };
    const machine = pr.to || "";
    const running = ["stop", "pack", "seal", "send"].includes(pr.stage);
    const there = ["check", "start"].includes(pr.stage);
    left = `<div class="mvsec"><div class="lab">To</div><div>${machine ? esc(machine) : "A file, sealed with your passphrase"}</div></div>`;
    if (machine && pr.stage === "done") {
      left += `<div class="rpsaid ok" id="mvdone">${esc(pr.said)}</div>` + repoMoveLeftHtml(pr.left, "mvleft");
    } else if (there) {
      left += `<div class="dim" id="mvrunning" aria-live="polite">${esc(MV.said || pr.said || (pr.stage === "check" ? `The whole copy is on ${machine}, which is checking it. Cancel brings ${id} back here, and a copy that lands there stays switched off.` : `${machine} has checked the copy; starting it there.`))}</div>`;
    } else if (pr.stage === "done") {
      left += `<div class="rpsaid ok" id="mvdone">${esc(id)} is packed and sealed, and stays here archived.</div>`
        + `<div class="rpmvbtns"><a class="btn primary" id="mvdownload" href="${keyed(`/api/repos/${encodeURIComponent(id)}/move-file`)}" download>Download the sealed file</a></div>`
        + `<div class="dim">On this machine it is at <span class="mono" id="mvfile">${esc(pr.file)}</span>. It stays there until you remove it.</div>`
        + `<div id="mvnext">On the other machine: Settings, Import a repo, choose the file and type the passphrase. Its import ends with a code: type it on ${esc(id)}'s page here, under Move.</div>` + repoMoveLeftHtml(pr.left, "mvleft");
    } else if (running) {
      left += `<div class="dim" id="mvrunning" aria-live="polite">${esc(MV.said || (machine ? `Nothing has started on ${machine}. Cancel brings it back here.` : "Nothing has left this machine. Cancel brings it back here."))}</div>`;
    } else {
      left += `<div class="rpsaid${pr.stage === "failed" ? " bad" : ""}" id="mvended">${esc(pr.said || pr.stage)}</div>`;
    }
    // A move to a machine that failed before the machine had it whole is still called off here.
    const waits = running || pr.stage === "check";
    const cancellable = waits || (machine && pr.stage === "failed" && /Cancel brings it back here/.test(pr.said || ""));
    foot = cancellable
      ? (waits ? "" : `<button type="button" class="btn" data-mvd="close">Close</button>`)
        + `<button type="button" class="btn" id="mvcancel"${MV.busy ? " disabled" : ""}>${MV.busy ? "Stopping…" : "Cancel"}</button>`
      : `<button type="button" class="btn" data-mvd="close"${there && !pr.said ? " disabled" : ""}>Close</button>`;
  }
  redraw(el, `<div class="rpcard mvcard" role="dialog" aria-label="Move ${esc(id)} to another machine">`
    + `<div class="rpchead"><h2>Move ${esc(id)} to another machine</h2><span class="grow"></span><button type="button" class="btn quiet" data-mvd="close" aria-label="Close">×</button></div>`
    + `<div class="rpcbody mvbody"><div class="mvleft">${left}</div><div class="mvright"><div class="lab">What happens</div>${repoMoveStepsHtml()}</div></div>`
    + `<div class="rpcfoot"><span class="rpsaid bad" id="mvsaid" aria-live="polite">${esc(MV.phase === "choose" ? MV.said : "")}</span><span class="grow"></span>${foot}</div></div>`, id);
}

// Start the move by file. Nothing has stopped until the server answers.
async function repoMoveStart() {
  const id = MV.id;
  const toFile = MV.to === "file";
  if (MV.busy || (toFile && movePassProblem(MV.pass, MV.again))) return;
  MV.busy = true; MV.said = "";
  renderRepoMove();
  try {
    toFile
      ? await ask(`/api/repos/${encodeURIComponent(id)}/move-to-file`, {
        method: "POST", json: { passphrase: MV.pass, with_caches: MV.caches },
      })
      : await ask(`/api/repos/${encodeURIComponent(id)}/move-to-machine`, {
        method: "POST", json: { machine: MV.to, with_caches: MV.caches },
      });
  } catch (e) {
    if (MV.id !== id) return;
    clearInterval(MV.poll); MV.poll = 0;
    MV.busy = false; MV.phase = "choose"; MV.said = `Not started: ${e.message}`;
    renderRepoMove();
    return;
  }
  if (MV.id !== id) return;
  MV.busy = false; MV.pass = ""; MV.again = "";
  const peerName = toFile ? "" : ((moveTargets(MV.peers, MV.protocol, fleetAgo).find(t => t.id === MV.to) || {}).name || "");
  MV.phase = "running"; MV.progress = { stage: "stop", to: peerName };
  renderRepoMove();
  repoMovePoll();
}
// Asked every second while a move runs, and kept so (SKEIN-1938): what the dialog shows of it is
// `written`, the size of the file a child process is writing or of the bundle sent so far, which the
// route reads off the disk or a counter when asked. It grows with every write and nothing tells the
// server so, so there is no write site to name it on the event stream; a stage change would be one,
// but would not move "Written so far".
function repoMovePoll() {
  clearInterval(MV.poll);
  const id = MV.id;
  const tick = async () => {
    let pr = null;
    try { pr = await readJson(`/api/repos/${encodeURIComponent(id)}/move-progress`); } catch { /* asked again */ }
    if (MV.id !== id) return;
    if (pr) MV.progress = pr;
    if (pr && !["stop", "pack", "seal", "send", "check", "start"].includes(pr.stage)) {
      clearInterval(MV.poll); MV.poll = 0; MV.busy = false;
      await Promise.all([loadRepoPage(id), loadBoxes(), loadRepos()]);
    }
    renderRepoMove();
  };
  // On a clock: "Written so far" is a size read off the disk when asked, as the comment above says.
  MV.poll = setInterval(tick, 1000);
  tick();
}
// While waiting: the move starts once nothing of the repo is in flight, read off the box list and
// the jobs. Called when either arrives from the event stream (takeBoxes, loadJobs), and once when
// the wait begins; the stream sends both as they change, so nothing here asks again (SKEIN-1523).
function repoMoveWaitTick() {
  if (MV.phase !== "waiting") return;
  if (moveInFlight(NX.boxes, NX.jobs, MV.id, groupOf).says) { renderRepoMove(); return; }
  // The passphrase was changed while it waited and cannot seal the file: the wait ends and says so,
  // since nothing after this would start the move.
  if (MV.to === "file" && movePassProblem(MV.pass, MV.again)) {
    MV.phase = "choose";
    MV.said = "The agents have finished, and the move did not start: the passphrase is not ready. Nothing was stopped.";
    renderRepoMove();
    return;
  }
  repoMoveStart();
}
async function repoMoveCancel() {
  const id = MV.id;
  if (MV.busy) return;
  MV.busy = true; MV.said = "Stopping the move…";
  renderRepoMove();
  try {
    await ask(`/api/repos/${encodeURIComponent(id)}/move-cancel`, { method: "POST" });
    // A failed move called off has stopped polling; ask again until it reads cancelled.
    if (!MV.poll) repoMovePoll();
  } catch (e) {
    MV.busy = false; MV.said = `Not cancelled: ${e.message}`;
    renderRepoMove();
  }
}

document.addEventListener("click", e => {
  if (e.target.closest("#rpmove")) { openRepoMove(RP.id); return; }
  if (e.target.closest("#rpmoveshow")) { openRepoMove(RP.id, true); return; }
  const over = e.target.closest("#rpmovebox");
  if (!over) return;
  if (e.target.closest('[data-mvd="close"]')) { closeRepoMove(); return; }
  if (e.target.closest('[data-mvd="stopwait"]')) { MV.phase = "choose"; clearInterval(MV.poll); MV.poll = 0; renderRepoMove(); return; }
  if (e.target.closest("#mvgo") || e.target.closest("#mvnow")) { repoMoveStart(); return; }
  if (e.target.closest("#mvwait")) {
    MV.phase = "waiting";
    clearInterval(MV.poll);
    MV.poll = 0;
    renderRepoMove();
    repoMoveWaitTick();
    return;
  }
  if (e.target.closest("#mvcancel")) repoMoveCancel();
});
document.addEventListener("change", e => {
  if (!e.target.closest("#rpmovebox")) return;
  if (e.target.name === "mvto") { MV.to = e.target.value; MV.said = ""; renderRepoMove(); return; }
  if (e.target.id === "mvcaches") { MV.caches = e.target.checked; renderRepoMove(); }
});
document.addEventListener("input", e => {
  if (e.target.id !== "mvpass" && e.target.id !== "mvagain") return;
  if (e.target.id === "mvpass") MV.pass = e.target.value; else MV.again = e.target.value;
  const problem = movePassProblem(MV.pass, MV.again);
  const says = document.getElementById("mvpasssays");
  if (says) says.textContent = problem || "It is not kept anywhere. Without it the file cannot be opened.";
  for (const b of ["mvgo", "mvnow", "mvwait"]) {
    const btn = document.getElementById(b);
    if (btn) btn.disabled = !!problem || MV.busy || !MV.plan || !!MV.plan.error;
  }
});

// ---------- Settings, Import a repo (the other half of a move by file) ----------
// The file goes to the server first, whole (`POST /api/repo-imports`), then the passphrase opens and
// imports it (`POST /api/repo-imports/<ticket>`). A wrong passphrase keeps the file and what was
// typed, so it can be put right and sent again; leaving the page forgets both (`DELETE
// /api/repo-imports/<ticket>`), except while the file is being sent or imported.
const repoImportFresh = () => ({ ticket: "", name: "", busy: "", pass: "", said: "", tone: "", repo: "" });
let RI = repoImportFresh();
function drawRepoImport() {
  const el = document.getElementById("repoimport");
  if (!el) return;
  const chosen = RI.ticket ? `<div id="risent">${esc(RI.name)} is here, waiting for its passphrase.</div>` : "";
  redraw(el, `<div class="phead"><h1>Import a repo from a file</h1></div>`
    + `<div class="note">A repo moved from another machine by file: choose the sealed file it saved, then type the passphrase it was sealed with. `
    + `The repo arrives archived and checked, and nothing of it starts until the machine it left records the code its import ends with.</div>`
    + `<div class="mvsec"><label class="rptype">The sealed file<input type="file" id="rifile"${RI.busy ? " disabled" : ""}></label>${chosen}`
    + (RI.ticket ? `<label class="rptype">Passphrase<input type="password" id="ripass" value="${esc(RI.pass)}" autocomplete="off"${RI.busy ? " readonly" : ""}></label>`
      + `<div class="rpmvbtns"><button type="button" class="btn primary" id="rigo"${RI.busy ? " disabled" : ""}>${esc(RI.busy === "import" ? "Importing…" : "Import")}</button></div>` : "")
    + `<div class="rpsaid${RI.tone ? ` ${RI.tone}` : ""}" id="risaid" aria-live="polite">${esc(RI.busy === "send" ? `Sending ${RI.name} to skein…` : RI.said)}</div>`
    + (RI.repo ? `<div class="rpmvbtns"><button type="button" class="btn" id="riopen" data-repo="${esc(RI.repo)}">Open ${esc(RI.repo)}'s page for its code</button></div>` : "")
    + `<div class="dim" id="riifnot">If you do not import it, nothing of the repo is on this machine, and the machine it left keeps it archived, with its boxes stopped.</div></div>`);
}
async function repoImportForget() {
  if (!RI.ticket) return;
  const t = RI.ticket;
  RI.ticket = "";
  try { await fetch(`/api/repo-imports/${encodeURIComponent(t)}`, { method: "DELETE" }); } catch { /* swept after a day */ }
}
function repoImportLeft() {
  if (RI.busy || !RI.ticket) return;
  repoImportForget();
  RI = repoImportFresh();
  drawRepoImport();
}
async function repoImportSend(file) {
  await repoImportForget();
  RI = { ...repoImportFresh(), name: file.name, busy: "send" };
  drawRepoImport();
  try {
    RI.ticket = (await ask("/api/repo-imports", { method: "POST", headers: { "Content-Type": "application/octet-stream" }, body: file })).ticket;
    RI.busy = "";
  } catch (e) {
    RI.busy = ""; RI.said = `Not sent: ${e.message}`; RI.tone = "bad";
  }
  drawRepoImport();
}
async function repoImportGo() {
  if (!RI.ticket || RI.busy) return;
  if (!RI.pass) { RI.said = "Type the passphrase the file was sealed with."; RI.tone = "bad"; drawRepoImport(); return; }
  RI.busy = "import"; RI.said = ""; RI.tone = "";
  drawRepoImport();
  try {
    const d = await ask(`/api/repo-imports/${encodeURIComponent(RI.ticket)}`, { method: "POST", json: { passphrase: RI.pass } });
    RI = { ...repoImportFresh(), said: d.said || "Imported.", tone: "ok", repo: d.repo || "" };
    loadRepos();
  } catch (e) {
    // Kept for another try only when the passphrase was what failed; the server removed it otherwise.
    if (e.status && !e.message.includes("That passphrase does not open this file")) RI.ticket = "";
    // With the file gone there is nothing left for the passphrase to open.
    if (!RI.ticket) RI.pass = "";
    RI.busy = ""; RI.said = e.message; RI.tone = "bad";
  }
  drawRepoImport();
}
document.addEventListener("change", e => {
  // The file is taken, and the input emptied: `redraw` keeps a file input rather than drawing a new
  // empty one, and the same file chosen again must still be a change.
  if (e.target.id === "rifile" && e.target.files && e.target.files[0]) { const f = e.target.files[0]; e.target.value = ""; repoImportSend(f); }
});
document.addEventListener("input", e => { if (e.target.id === "ripass") RI.pass = e.target.value; });
document.addEventListener("keydown", e => { if (e.key === "Enter" && e.target.id === "ripass") repoImportGo(); });
document.addEventListener("click", e => {
  if (e.target.closest("#rigo")) { repoImportGo(); return; }
  const open = e.target.closest("#riopen");
  if (open) openRepo(open.dataset.repo);
});
