//! From a box to its repo and back: which repo a box belongs to, what a box is called, and the
//! launch spec that records a box's branch and agent.

use super::*;

/// The repo a box belongs to: the one recorded when it was made ([`crate::fleet::record_repo`]),
/// else — for a box made before that record existed — the registered repo whose id is the
/// box-name prefix (`<id>-<name>`), longest id first.
///
/// **This one function is the whole compatibility story for short names** (rebuild 0.3). The key
/// a box is filed under is still `<repo id>-<name>`, so for every box that predates the record the
/// prefix gives the same answer it always did; the record only decides where the prefix would be
/// wrong — a box `api-x` of repo `web` is keyed `web-api-x`, which the prefix hands to `web-api`.
/// A recorded repo that is no longer registered is no repo, never a prefix guess.
pub fn repo_for_box(name: &str) -> Option<Repo> {
    let repos = load_repos();
    if repos.is_empty() {
        return None;
    }
    if let Some(id) = crate::fleet::recorded_repo(name) {
        return repos.into_iter().find(|r| r.id == id);
    }
    repos
        .into_iter()
        .filter(|r| name == r.id || name.starts_with(&format!("{}-", r.id)))
        .max_by_key(|r| r.id.len())
}

/// Is this box on the fleet's peer network — [`Repo::peer_messaging`] for the repo it belongs to?
///
/// The one question `fleet::session_script` asks to decide `SKEIN_BOX_PEERS`, shaped like
/// `fleet::box_is_privileged` so the answer lives beside the field rather than in the launcher's
/// caller. **The launcher is the enforcement point and this is only the input to it**: a value
/// read anywhere inside a box is advisory, because a box owns its own `settings.json`.
///
/// A box belonging to no registered repo is ON, which is the ship default rather than a fallback
/// chosen for safety. The alternative is the failure this whole switch exists to prevent, one
/// level up: a box that is quietly off the network its peers believe it is on.
pub fn box_is_on_the_peer_network(name: &str) -> bool {
    repo_for_box(name).map(|r| r.peer_messaging).unwrap_or(true)
}

/// May Claude Code's built-in `telemetry` plugin run in this box — [`Repo::anthropic_telemetry`]
/// for the repo it belongs to?
///
/// The question `fleet::session_script` asks to decide `SKEIN_BOX_TELEMETRY`, beside
/// [`box_is_on_the_peer_network`] for the same reason. A box belonging to no registered repo runs
/// without it, which is the ship default: there is no repo whose switch could have said yes.
pub fn box_allows_the_telemetry_plugin(name: &str) -> bool {
    repo_for_box(name)
        .map(|r| r.anthropic_telemetry)
        .unwrap_or(false)
}

/// The branch skein recorded for a box in its repo's launch spec (`<store>/skein/launch/<name>.json`).
/// Host-readable and authoritative for a clone-mode box (whose private clone isn't on the host), so
/// the board can show the box's real branch — including a slashed one the name slug would have flattened.
pub(crate) fn launch_spec_branch(repo: &Repo, name: &str) -> Option<String> {
    launch_spec(repo, name)?
        .get("branch")
        .and_then(|b| b.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

pub(crate) fn launch_spec(repo: &Repo, name: &str) -> Option<serde_json::Value> {
    let p = Path::new(&repo.store)
        .join("skein")
        .join("launch")
        .join(format!("{name}.json"));
    serde_json::from_str(&fs::read_to_string(p).ok()?).ok()
}

pub(crate) fn launch_spec_agent(repo: &Repo, name: &str) -> Option<String> {
    launch_spec(repo, name)?
        .get("agent")
        .and_then(|a| a.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// The key an OLD page derives for a box from a repo and a branch: `<repo-id>-<branch-slug>`.
///
/// **Not how skein names a box any more** (rebuild 0.3): a box has a short name of its own and its
/// key is [`crate::fleet::box_key`]. This stays only because the pages that still build a name from
/// a branch (`cockpit/src/naming.mjs`'s `boxNameFor`, held equal to this by a test in
/// `src/cockpit.rs`) have not moved yet, and nothing on the server reads a branch back out of a
/// name: the function that did is gone (SKEIN-1649).
pub fn box_name(repo_id: &str, branch: &str) -> String {
    format!("{}-{}", repo_id, slug(branch))
}

// ───────────────────────────── kit / store provisioning ─────────────────────────────

/// Record, for box `name`, what its kit startup needs (branch + agent) at
/// `<store>/skein/launch/<name>.json`. The kit finds this file (the store is mounted) and checks out
/// the branch — our env-free channel into the box, since `sbx run --env` is unconfirmed.
pub(crate) fn write_launch_spec_for_agent(
    name: &str,
    branch: &str,
    repo: &Repo,
    agent: &str,
) -> Result<(), String> {
    let dir = Path::new(&repo.store).join("skein").join("launch");
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::json!({
        "branch": branch,
        "agent": agent,
    });
    let bytes = serde_json::to_vec_pretty(&body).map_err(|e| e.to_string())?;
    write_atomic(&dir.join(format!("{name}.json")), &dir, &bytes)
}

/// The box's current branch from its project registry, with launch branch only as a fallback.
///
/// `None` when neither knows. A box is made on its repo's base branch with no branch in its launch
/// spec, so until its probe has recorded a prompt there is nothing to say — and nothing is read out
/// of its name, which no longer encodes one.
pub fn branch_of(name: &str) -> Option<String> {
    // SAME cascade as the board (load_views): live registry → launch spec → host git.
    // This feeds *write* actions (gh pr create/merge --head), where the old registry-else-host-git
    // shortcut was dangerous: for a clone-mode box, `lookup_dir` is the SHARED host clone (often
    // sitting on master) — a missing registry branch meant creating/merging a PR for master, not
    // the box's real branch. The board never made that mistake; now the actions can't either.
    if let Some(branch) = registry_entry_for_box(name)
        .map(|box_| box_.branch)
        .filter(|branch| !branch.is_empty() && branch != "?")
    {
        return Some(branch);
    }
    // A box of a registered repo stops here, with or without an answer. `lookup_dir` for it is the
    // shared host clone, whose branch is somebody else's — the reason the comment above exists —
    // and the name-slug step that used to stand between was a guess shaped like an answer.
    if let Some(rp) = repo_for_box(name) {
        return launch_spec_branch(&rp, name);
    }
    git_branch_for(&lookup_dir(name)?)
}

/// Runtime configured for a box. Prefer sbx's live record, then the per-box launch spec (which
/// records the New-box pick), then the fleet's default ([`crate::runtime::fleet_default_runtime`]).
pub fn agent_for_box(name: &str) -> String {
    // Not for a box in the fleet. Migration leaves the old sandbox stopped but still listed under
    // the box's name, so `sbx ls` answers with a record from before the move — which would outrank
    // the launch spec a later takeover wrote. A placed box's spec is the live answer.
    if crate::place::shared_record(name).is_none() {
        if let Some(agent) = fleet_boxes()
            .and_then(|boxes| boxes.into_iter().find(|b| b.name == name))
            .map(|b| b.agent)
            .filter(|a| valid_runtime(a))
        {
            return agent;
        }
    }
    // Filtered like the live record above: a spec can name a runtime this build no longer has (a
    // box created as Codex, SKEIN-1511). Such a box still starts, on the fleet's default, and its
    // spec is left as written.
    repo_for_box(name)
        .and_then(|repo| launch_spec_agent(&repo, name))
        .filter(|a| valid_runtime(a))
        .unwrap_or_else(crate::runtime::fleet_default_runtime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    #[test]
    fn repo_for_box_matches_longest_id_prefix() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let repos = vec![
            Repo {
                id: "web".into(),
                source: "s".into(),
                store: "/s".into(),
                plane_project: String::new(),
                sync_connection: String::new(),
                review_queue: true,
                ..Default::default()
            },
            Repo {
                id: "web-api".into(),
                source: "s".into(),
                store: "/s".into(),
                plane_project: String::new(),
                sync_connection: String::new(),
                review_queue: true,
                ..Default::default()
            },
        ];
        save_repos(&repos).unwrap();
        // longest matching id wins, so "web-api-feat-x" is web-api/feat-x, not web/api-feat-x.
        let r = repo_for_box("web-api-feat-x").unwrap();
        assert_eq!(r.id, "web-api");
        let r2 = repo_for_box("web-login").unwrap();
        assert_eq!(r2.id, "web");
        assert!(repo_for_box("other-x").is_none());
    }

    fn repo_with_store(id: &str, home: &std::path::Path) -> Repo {
        let store = home.join("stores").join(id).join(".claude");
        fs::create_dir_all(&store).unwrap();
        Repo {
            id: id.into(),
            source: format!("https://example.com/{id}.git"),
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        }
    }

    /// **A box belongs to the repo it was made in, whatever its key's prefix says** (SKEIN-1649).
    ///
    /// Repos `web` and `web-api`, and a box `api-x` made in `web`: its key is `web-api-x`, which the
    /// longest-prefix rule hands to `web-api`. Recorded as `web`, it is `web`'s — the clone, the
    /// store, the mounts and the git scope all ask this function. A box with no record keeps the
    /// prefix's answer, which is every box made before the record existed. A record naming a repo
    /// that is no longer registered is no repo, not the prefix's guess at another one.
    ///
    /// What would make it fail: `repo_for_box` ignoring the record (`web-api-x` is then
    /// `web-api`); dropping the prefix fallback (`web-api-old` is then no repo); or falling back to
    /// the prefix when the recorded repo is gone (`web-gone-y` is then `web`).
    #[test]
    fn a_recorded_repo_outranks_the_name_prefix_and_the_prefix_answers_only_without_one() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        save_repos(&[
            repo_with_store("web", &home),
            repo_with_store("web-api", &home),
        ])
        .unwrap();

        crate::fleet::record_repo("web-api-x", "web").unwrap();
        assert_eq!(
            repo_for_box("web-api-x").map(|r| r.id).as_deref(),
            Some("web"),
            "a box recorded as web's was read by its name's prefix"
        );
        assert_eq!(
            repo_for_box("web-api-old").map(|r| r.id).as_deref(),
            Some("web-api"),
            "a box with no record must keep the prefix's answer"
        );
        crate::fleet::record_repo("web-gone-y", "gone").unwrap();
        assert_eq!(
            repo_for_box("web-gone-y").map(|r| r.id),
            None,
            "a box recorded in a repo that is no longer registered was handed to another one"
        );
    }

    /// **A box made on its repo's base branch has no branch until its probe records one, and none
    /// is read out of its name** (SKEIN-1584, SKEIN-1649).
    ///
    /// The create route writes the launch spec with an empty branch, and a box is called whatever
    /// it was called, so `web-login` is a box named `login`, not a box on `login`. `branch_of`
    /// feeds `gh pr create --head`, so an invented branch there is a pull request for a branch
    /// nobody made.
    ///
    /// What would make it fail: the name-slug step coming back (`web-swift-otter` is then on
    /// `swift-otter`, `web-login` on `login`), or ignoring a spec branch that is there (the
    /// control).
    #[test]
    fn a_box_made_on_the_base_branch_has_no_branch_and_none_is_read_from_its_name() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        // An empty registry of its own, so no other fixture's `sandboxes.json` answers first.
        let reg = home.join("sandboxes.json");
        fs::write(&reg, "{}").unwrap();
        env.set("SKEIN_REGISTRY", &reg);
        env.unset("SKEIN_SHARED");
        let web = repo_with_store("web", &home);
        save_repos(std::slice::from_ref(&web)).unwrap();

        write_launch_spec_for_agent("web-swift-otter", "", &web, "claude").unwrap();
        assert_eq!(
            branch_of("web-swift-otter"),
            None,
            "a base-branch box was given a branch"
        );
        assert_eq!(
            branch_of("web-login"),
            None,
            "a box with no spec was given the branch its name spells"
        );
        // The control: a branch the spec does record is the answer.
        write_launch_spec_for_agent("web-on-feat", "feat/auth", &web, "claude").unwrap();
        assert_eq!(branch_of("web-on-feat").as_deref(), Some("feat/auth"));
    }

    /// **A box nobody picked a runtime for runs the fleet's Default agent, whatever an old repo
    /// record says** (the owner, 2026-09-27: one fleet default plus a per-box pick).
    ///
    /// The record is written as an older skein wrote it, with the repo's own `agent` key, which
    /// used to be copied from the default at add time and then outrank it for good.
    ///
    /// What would make it fail: `Repo` refusing a key it no longer has (`deny_unknown_fields`), so
    /// an old `repos.json` stops parsing and every repo vanishes (`the old record still reads`); or
    /// the fallback being the built-in `claude` rather than the setting, which is what the old
    /// per-repo copy amounted to (`the fleet's default decides`).
    #[test]
    fn a_box_with_no_pick_runs_the_fleets_default_agent_not_an_old_repo_copy() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        // Both pinned before anything resolves a path (SKEIN-1213), and no `sbx ls` override, so
        // the live-record branch reads nothing and the repo record is what answers.
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        env.unset("SKEIN_LS_CMD");
        let store = home.join("st").join(".claude");
        fs::create_dir_all(&store).unwrap();
        fs::write(
            home.join("repos.json"),
            serde_json::json!([{
                "id": "thing",
                "source": "https://example.com/thing.git",
                "store": store.to_string_lossy(),
                "agent": "claude",
            }])
            .to_string(),
        )
        .unwrap();
        crate::testutil::switch_on(|c| c.default_agent = "claude".into());

        assert_eq!(
            load_repos()
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["thing"],
            "the old record still reads"
        );
        // No pick recorded for this box, so it runs whatever the fleet's default is.
        assert_eq!(
            agent_for_box("thing-feat-x"),
            "claude",
            "the fleet's default decides"
        );
    }

    /// **A box runs its own pick, not the fleet's default** (the owner, 2026-09-27: one fleet
    /// default plus a per-box pick). `agent_for_box` is what every reconnect, resume and transcript
    /// read asks (`sandbox::attach_argv`, `reopen_agent_session`, `transcript`), so a box's
    /// recorded pick has to answer here. **A pick this build has no adapter for answers the fleet's
    /// default instead** (SKEIN-1511): live boxes were created as Codex, and each must still start.
    ///
    /// What would make it fail: `agent_for_box` answering the fleet default without reading the
    /// box's launch spec (planted by the coordinator; every other lib test stayed green), or
    /// returning a retired runtime's name, which `sandbox::attach_argv_as` cannot start.
    #[test]
    fn a_box_with_its_own_pick_runs_it_over_the_fleets_default() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        // Both pinned before anything resolves a path (SKEIN-1213), and no `sbx ls` override, so
        // the live-record branch reads nothing and the launch spec is what answers.
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        env.unset("SKEIN_LS_CMD");
        let store = home.join("st").join(".claude");
        fs::create_dir_all(&store).unwrap();
        save_repos(&[Repo {
            id: "thing".into(),
            source: "https://example.com/thing.git".into(),
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        }])
        .unwrap();
        crate::testutil::switch_on(|c| c.default_agent = "claude".into());
        let repo = &load_repos()[0];

        write_launch_spec_for_agent("thing-picked", "picked", repo, "claude").unwrap();
        assert_eq!(agent_for_box("thing-picked"), "claude");
        write_launch_spec_for_agent("thing-retired", "retired", repo, "codex").unwrap();
        assert_eq!(
            agent_for_box("thing-retired"),
            "claude",
            "a box recorded with a retired runtime must start on the fleet's default"
        );
        assert_eq!(
            launch_spec_agent(repo, "thing-retired").as_deref(),
            Some("codex"),
            "the record is the box's own and is not rewritten by reading it"
        );
        // The control: with no pick recorded, the fleet's default is what it runs.
        assert_eq!(agent_for_box("thing-unpicked"), "claude");
    }

    #[test]
    fn slug_and_box_name_handle_slashes() {
        assert_eq!(slug("feat/auth"), "feat-auth");
        assert_eq!(slug("feat/auth/v2"), "feat-auth-v2");
        assert_eq!(slug("user@host~weird"), "user-host-weird");
        assert_eq!(slug("keep.dots_and-dashes"), "keep.dots_and-dashes");
        assert_eq!(slug("/leading/and/trailing/"), "leading-and-trailing");
        assert_eq!(box_name("thing", "feat/auth"), "thing-feat-auth");
    }
}
