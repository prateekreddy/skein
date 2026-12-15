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
    // A visiting box first (SKEIN-1742): its repo is skein's own and not in the registry, and only
    // a name with the visiting prefix reads its record.
    if let Some(visiting) = super::visiting::for_box(name) {
        return Some(visiting.as_repo());
    }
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

/// The branch skein recorded for a box in its launch spec ([`launch_spec`]). Authoritative for a
/// clone-mode box (whose private clone isn't on the host), so the board can show the box's real
/// branch — including a slashed one the name slug would have flattened.
pub(crate) fn launch_spec_branch(name: &str) -> Option<String> {
    launch_spec(name)?
        .get("branch")
        .and_then(|b| b.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// Where skein keeps a box's launch spec: `<skein home>/launch/<name>.json`, beside its placement
/// records and written by skein alone (SKEIN-1954). It was `<store>/skein/launch/<name>.json`, in
/// the repo's store, which every box of the repo can write: a box could set a sibling's branch on
/// the board, the branch a pull request is opened from (`branch_of`), the runtime it starts and
/// the branch its kit checks out. The kit is handed the two it needs by provisioning
/// (`fleet::provision_script`), so no box reads this file either.
pub fn launch_spec_path(name: &str) -> PathBuf {
    crate::config::skein_home()
        .join("launch")
        .join(format!("{name}.json"))
}

pub(crate) fn launch_spec(name: &str) -> Option<serde_json::Value> {
    if !crate::util::valid_name(name) {
        return None;
    }
    serde_json::from_str(&fs::read_to_string(launch_spec_path(name)).ok()?).ok()
}

pub(crate) fn launch_spec_agent(name: &str) -> Option<String> {
    launch_spec(name)?
        .get("agent")
        .and_then(|a| a.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// **Once, at start: each launch spec a store still holds, into skein's own** (SKEIN-1954): a
/// store's `skein/launch/<box>.json` moves to [`launch_spec_path`], unless skein already has one
/// there, which is newer; either way the store's copy is removed. Returns how many moved. A no-op
/// once no store holds one.
pub fn carry_launch_specs_from(stores: &[PathBuf]) -> usize {
    let mut moved = 0;
    for store in stores {
        let dir = store.join("skein").join("launch");
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            // A plain file only: a link in the store is a box's, and could name anything.
            if !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let Some(name) = entry
                .file_name()
                .to_str()
                .and_then(|f| f.strip_suffix(".json"))
                .filter(|stem| crate::util::valid_name(stem))
                .map(str::to_string)
            else {
                continue;
            };
            let from = entry.path();
            let to = launch_spec_path(&name);
            // Read and written, not renamed: skein's home and a store need not share a filesystem.
            let carried = to.exists()
                || crate::boxfile::read_text(&from, crate::boxfile::SIGNAL_CAP)
                    .ok()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                    .is_some_and(|spec| {
                        let dir = to.parent().expect("a launch spec has a directory");
                        fs::create_dir_all(dir).is_ok()
                            && serde_json::to_vec_pretty(&spec)
                                .is_ok_and(|bytes| write_atomic(&to, dir, &bytes).is_ok())
                    });
            if carried && fs::remove_file(&from).is_ok() {
                moved += 1;
            }
        }
        let _ = fs::remove_dir(&dir);
    }
    moved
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

/// Record, for box `name`, what its kit startup needs (branch + agent) at [`launch_spec_path`].
/// Provisioning hands both to the kit (`fleet::provision_script`).
pub fn write_launch_spec_for_agent(name: &str, branch: &str, agent: &str) -> Result<(), String> {
    if !crate::util::valid_name(name) {
        return Err(crate::util::box_name_refusal(name));
    }
    let path = launch_spec_path(name);
    let dir = path.parent().expect("a launch spec has a directory");
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::json!({
        "branch": branch,
        "agent": agent,
    });
    let bytes = serde_json::to_vec_pretty(&body).map_err(|e| e.to_string())?;
    write_atomic(&path, dir, &bytes)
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
    if repo_for_box(name).is_some() {
        return launch_spec_branch(name);
    }
    git_branch_for(&lookup_dir(name)?)
}

/// Runtime configured for a box. Prefer sbx's live record, then the per-box launch spec (which
/// records the New-box pick), then the fleet's default ([`crate::runtime::fleet_default_runtime`]).
pub fn agent_for_box(name: &str) -> String {
    // Not for a box in the fleet. Migration leaves the old sandbox stopped but still listed under
    // the box's name, so `sbx ls` answers with a record from before the move — which would outrank
    // the launch spec written since. A placed box's spec is the live answer.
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
    launch_spec_agent(name)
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
                ..Default::default()
            },
            Repo {
                id: "web-api".into(),
                source: "s".into(),
                store: "/s".into(),
                plane_project: String::new(),
                sync_connection: String::new(),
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

        write_launch_spec_for_agent("web-swift-otter", "", "claude").unwrap();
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
        write_launch_spec_for_agent("web-on-feat", "feat/auth", "claude").unwrap();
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

        write_launch_spec_for_agent("thing-picked", "picked", "claude").unwrap();
        assert_eq!(agent_for_box("thing-picked"), "claude");
        write_launch_spec_for_agent("thing-retired", "retired", "codex").unwrap();
        assert_eq!(
            agent_for_box("thing-retired"),
            "claude",
            "a box recorded with a retired runtime must start on the fleet's default"
        );
        assert_eq!(
            launch_spec_agent("thing-retired").as_deref(),
            Some("codex"),
            "the record is the box's own and is not rewritten by reading it"
        );
        // The control: with no pick recorded, the fleet's default is what it runs.
        assert_eq!(agent_for_box("thing-unpicked"), "claude");
    }

    /// **A sibling cannot choose a box's branch or its runtime through the store** (SKEIN-1954).
    ///
    /// A box's launch spec was `<store>/skein/launch/<box>.json`, which every box of the repo can
    /// write: the board's branch, `branch_of` (the head a pull request is opened from), the runtime
    /// the box starts and the branch its kit checks out. skein keeps it in its own home now, the
    /// store's copy is carried there once at start, and the kit is handed both by provisioning.
    ///
    /// **What would make it fail**: `launch_spec` reading the store's file again (after the sibling
    /// writes it, the branch is `main` and the agent `codex`); the carry overwriting skein's own spec
    /// with the store's (the last assertion); `provision_script` not handing the spec to the kit.
    #[test]
    fn a_launch_spec_in_the_store_is_carried_once_and_never_read_again() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        env.unset("SKEIN_LS_CMD");
        let web = repo_with_store("web", &home);
        save_repos(std::slice::from_ref(&web)).unwrap();
        let store = PathBuf::from(&web.store);
        let in_store = store.join("skein/launch/web-main.json");
        fs::create_dir_all(in_store.parent().unwrap()).unwrap();
        fs::write(&in_store, r#"{"branch":"feat/real","agent":"claude"}"#).unwrap();

        assert_eq!(carry_launch_specs_from(std::slice::from_ref(&store)), 1);
        assert!(!in_store.exists(), "the store's copy was left behind");
        assert_eq!(branch_of("web-main").as_deref(), Some("feat/real"));

        // A sibling writes the old place again.
        fs::create_dir_all(in_store.parent().unwrap()).unwrap();
        fs::write(&in_store, r#"{"branch":"main","agent":"codex"}"#).unwrap();
        assert_eq!(
            branch_of("web-main").as_deref(),
            Some("feat/real"),
            "a sibling chose this box's branch through the store"
        );
        assert_eq!(
            launch_spec_agent("web-main").as_deref(),
            Some("claude"),
            "a sibling chose this box's runtime through the store"
        );
        let provision = crate::fleet::provision_script(
            &crate::util::Name::new("web-main").unwrap(),
            &web.store,
        );
        assert!(
            provision.contains(&format!("SKEIN_BRANCH={}", sh_quote("feat/real")))
                && provision.contains(&format!("SKEIN_AGENT={}", sh_quote("claude"))),
            "provisioning does not hand the kit skein's own spec: {provision}"
        );

        // The next start's carry keeps skein's own and removes the store's.
        assert_eq!(carry_launch_specs_from(std::slice::from_ref(&store)), 1);
        assert!(!in_store.exists());
        assert_eq!(branch_of("web-main").as_deref(), Some("feat/real"));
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
