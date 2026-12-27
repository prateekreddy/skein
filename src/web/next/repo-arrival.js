// ---------- a repo's identity and tracker, asked on its page (SKEIN-1751) ----------
//
// `docs/designs/move-a-repo.md` "On the target": a repo moved here is given the one identity here
// that reaches it and the connection here for the gateway it was tracked at. When skein could not
// settle either, the repo's page asks: its GitHub identity row offers a pick, saying why there is
// none (`repoIdentityAsk`), and its work tracking row says where it was tracked and offers the
// connection here for that gateway, or Settings → Work tracking to add one (`repoTrackerOffer`).
// Both are saved through the repo's settings route (`POST /api/repos/<id>/settings` with
// `{"identity"}` or `{"sync_connection"}`), as the rows around them are; the identities come from
// `GET /api/fleet/git-grants`, read by `loadRepoPage` into `RP.ids`.

// The GitHub identity row of a repo that has a remote: the identity it acts as, with No identity a press
// away, or the pick when it has none, whether not chosen yet or none on purpose (SKEIN-2031), or
// when the one it has no longer exists (`repoGone`).
function repoGone(rec) {
  return rec && !rec.machine_only && RP.ids ? idnRepoGone(rec, RP.ids) : null;
}
function repoGithubIdentityRow(rec) {
  // Its remote is somewhere else, where no GitHub identity reaches, whatever its record says.
  if (!rec.slug) return `<div class="rpset" data-row="identity"><div class="rpsk"><span class="rpsl">GitHub identity</span><span class="dim">Not needed</span></div>`
    + `<span class="rpwhen" id="rpgidsays">This repo is not on GitHub, so its boxes get no GitHub token.</span></div>`;
  const gone = repoGone(rec);
  if (rec.identity && !gone) {
    return repoSettingRow("identity", "GitHub identity", `<span class="mono">${esc(rec.identity)}</span><button type="button" class="btn quiet" id="rpgidoff">Use no identity</button>`,
      RP.idsUnread ? `<span class="rphint bad" id="rpgidsays">${esc(RP.idsUnread)}</span>`
        : `<span class="rphint dim">Another is chosen under Settings → GitHub identities, in the Identity column beside this repo. With none, its boxes get no GitHub token.</span>`);
  }
  const none = !!rec.no_identity;
  const ask = repoIdentityAsk({ ...rec, identity: "", no_identity: false }, RP.ids || []);
  const says = RP.idsUnread
    ? `<span class="rphint bad" id="rpgidsays">${esc(RP.idsUnread)}</span>`
    : gone
    ? `<span class="rphint bad" id="rpgidsays">${esc(gone.says)}</span>`
    : none
    ? `<span class="rphint dim" id="rpgidsays">Its boxes get no GitHub token. They run and commit as usual, as the fleet's committer. Pick an identity to give them one.</span>`
    : `<span class="rphint wait" id="rpgidsays">${esc(`${ask.says} ${ask.stops}`)}</span>`;
  // One height before the identities are read, after, and with none to pick, so nothing below moves
  // under a press.
  const first = !RP.ids ? `<option value="" selected>${RP.idsUnread ? (none ? "No identity" : "Not chosen yet") : "Reading…"}</option>` : gone ? `<option value="" selected>${esc(gone.short)}</option>` : none ? "" : `<option value="" selected>Not chosen yet</option>`;
  const pick = `<select id="${RP.ids ? "rpgid" : "rpgidreading"}" aria-label="GitHub identity its boxes act as"${RP.ids ? "" : " disabled"}>${first}`
    + ask.choices.map(c => `<option value="${esc(c.id)}">${esc(c.label)}</option>`).join("")
    + `<option value="${IDN_NONE}"${none && RP.ids ? " selected" : ""}>No identity</option></select>`;
  return repoSettingRow("identity", "GitHub identity", pick, says);
}

// Under the work tracking row: where a repo moved here was tracked, and the press that connects it.
function repoTrackerOfferLine() {
  const o = repoTrackerOffer(RP.rec, RP.sync);
  if (!o) return "";
  return `<span class="rphint" id="rptrackoffer">${esc(o.says)}</span>`
    + (o.use
      ? `<button type="button" class="btn" data-tracker-use="${esc(o.use.id)}">${esc(o.use.button)}</button>`
      : `<button type="button" class="btn" id="rptrackopen">Open Work tracking</button>`);
}

if (repoEl) {
  repoEl.addEventListener("change", e => {
    if (e.target.id === "rpgid" && e.target.value) saveRepoSetting("identity", { identity: e.target.value === IDN_NONE ? "" : e.target.value }, [e.target]);
  });
  repoEl.addEventListener("click", e => {
    const use = e.target.closest("[data-tracker-use]");
    if (use) { saveRepoSetting("sync_connection", { sync_connection: use.dataset.trackerUse }); return; }
    if (e.target.closest("#rpgidoff")) { saveRepoSetting("identity", { identity: "" }); return; }
    if (e.target.closest("#rptrackopen")) go("settings", "tracking");
  });
}
