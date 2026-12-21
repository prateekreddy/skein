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

// The GitHub identity row of a repo on GitHub: the identity it acts as, or the pick when it has none.
function repoGithubIdentityRow(rec) {
  const ask = repoIdentityAsk(rec, RP.ids || []);
  if (!ask) {
    return repoSettingRow("identity", "GitHub identity", `<span class="mono">${esc(rec.identity || "none")}</span>`,
      `<span class="rphint dim">Chosen under Settings → GitHub identities, in the Identity column beside this repo.</span>`);
  }
  const says = `<span class="rphint bad" id="rpgidsays">${esc(ask.says)}</span>`;
  if (!RP.ids) return repoSettingRow("identity", "GitHub identity", `<span class="dim">asking which identities there are…</span>`, says);
  if (!ask.choices.length) return repoSettingRow("identity", "GitHub identity", `<span class="dim" id="rpgidnone">${esc(ask.none)}</span>`, says);
  const pick = `<select id="rpgid" aria-label="GitHub identity its boxes act as"><option value="" selected>None yet</option>`
    + ask.choices.map(c => `<option value="${esc(c.id)}">${esc(c.label)}</option>`).join("") + `</select>`;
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
    if (e.target.id === "rpgid" && e.target.value) saveRepoSetting("identity", { identity: e.target.value });
  });
  repoEl.addEventListener("click", e => {
    const use = e.target.closest("[data-tracker-use]");
    if (use) { saveRepoSetting("sync_connection", { sync_connection: use.dataset.trackerUse }); return; }
    if (e.target.closest("#rptrackopen")) { NX.setting = "tracking"; go("settings"); }
  });
}
