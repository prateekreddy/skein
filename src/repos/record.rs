//! What one managed repo is: the `Repo` record, what an entry with only an id, a source and a
//! store parses as, and the reviewer engine's ceiling and why it will not act on a repo.

use super::*;

/// One managed repo: a **mirror** on the volume and a **store** every box of it reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Repo {
    pub id: String,
    /// The remote this repo lives at. **Always a git URL** — a local path is refused at
    /// registration (see [`add_repo`]), because skein runs inside the fleet sandbox and no checkout
    /// on the host is reachable from there. Empty for a repo with no remote at all
    /// ([`Repo::machine_only`]).
    ///
    /// There was a `source_tree` beside this, the user's own checkout, kept for the one question a
    /// mirror cannot answer: what a project keeps OUT of git. In the fleet that answer was already
    /// unreachable — the step that copied them warned on every launch that they had not arrived —
    /// so the field and its machinery are gone rather than left as a thing that only ever
    /// apologised.
    pub source: String,
    pub store: String, // host shared store, `repos/<id>/store/data` unless the old `--store` chose one
    /// The branch a new box of this repo starts from. Empty ⇒ whatever the remote calls its own
    /// default.
    ///
    /// **Per repo** (the owner, 2026-09-27): it used to be one fleet-wide value, honoured only by
    /// the repos whose remote had that branch. It is still not trusted on its own —
    /// [`crate::fleet::base_branch`] asks the remote with `ls-remote --symref` and takes this only
    /// if the remote has it, and `diff::diff_base_refs` leads its ladder with `origin/<value>`.
    /// What reads the resolver is the clone a box comes up on (`fleet::clone_script`). A merge never reads it: it reads the pull request's own base.
    #[serde(default)]
    pub base_branch: String,
    // No `agent` (the owner, 2026-09-27). A repo's own runtime was copied from the fleet default at
    // add time, could not be edited afterwards, and outranked the default for every box of the repo.
    // The runtime is the fleet's default plus a pick per box (`runtime::fleet_default_runtime`). An old
    // `repos.json` that still carries the key reads fine: serde skips a field it does not know.
    /// The Plane project this repo's work is tracked in — a project URL or a bare uuid, kept
    /// verbatim so the cockpit can link to the board. Per-repo because a project is what an agent
    /// token binds to; empty ⇒ this repo's boxes get a tracker token with no default project, and
    /// must name a project on every call.
    #[serde(default)]
    pub plane_project: String,
    /// Which [`SyncConnection`] this repo's boxes claim work through, by id. Empty ⇒ not tracked.
    /// A *selection*, not a URL: a gateway and the personal token that mints tokens at it are one
    /// thing, and a repo pointed at gateway B while the host holds only gateway A's token is a
    /// setting that can only be right by accident. Per-repo because a gateway is a backlog — two
    /// products in different Plane instances cannot share a claim namespace.
    #[serde(default)]
    pub sync_connection: String,
    /// **The gateway this repo's work was tracked at on the machine it was moved from, while no
    /// connection here is for it** (SKEIN-1751, `docs/designs/move-a-repo.md` "On the target"):
    /// the import uses a connection with the same gateway when this machine has one, and keeps the
    /// gateway here when it has none, so the repo's page can offer to connect one. Cleared when a
    /// connection is chosen for the repo ([`set_repo_settings`]). Empty for every repo that was not
    /// moved here, and for one whose tracker was matched.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tracker_gateway: String,
    // No `anthropic_telemetry` (SKEIN-1607). Whether Claude Code's telemetry plugin runs is one
    // fleet setting now (`config::Config::anthropic_telemetry`); an old `repos.json` that still
    // carries the key reads fine and drops it on its next write.
    /// Does this repo have a review queue, and may the badge poll it?
    ///
    /// **On by default**, and separate from whether summaries are allowed: this is about *this*
    /// repo, not about AI. A repo you have registered only to run boxes in — a fork, a scratch
    /// clone, somebody else's project you read — has pull requests that are none of your business,
    /// and polling it every few minutes to say so would spend `gh` calls to produce a zero.
    ///
    /// A repo with no GitHub remote is skipped whether or not this is set: it cannot have a queue.
    ///
    /// **A repo registered now starts OFF** (see `add`), and the serde default stays TRUE on
    /// purpose: the two answer different questions. Absent from the file means the repo predates
    /// the field, when every queue was on — so reading it as off would switch off a queue somebody
    /// has been using, on upgrade, without being asked. What a new repo starts as is a choice about
    /// spending; what an old file means is a fact about the past.
    #[serde(default = "crate::config::default_true")]
    pub review_queue: bool,
    /// **What kinds of project this repo is, as the owner chose them** (rust, node, python, go;
    /// `kinds::KINDS`), which decide which of the repo's shared caches its boxes are pointed at
    /// (SKEIN-1373, the owner's decision of 2026-11-06).
    ///
    /// `None`, the field absent, is "never chosen", and each box reads the kinds off its own
    /// checkout as it starts (`kinds::kinds_in_dir`). `Some([])` is a repo the owner has said needs
    /// none of the caches, which is a different answer and is honoured: which is why this is an `Option`. Kept here, in skein's record, and never in the repo's own files,
    /// which a box can change. Read at launch, so a change reaches a box at its next start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<String>>,
    /// **Which GitHub identity this repo belongs to**, by id (`gitgate::Identity`, SKEIN-1599):
    /// the account its boxes act as on GitHub. `None` for a repo given none yet. Set by the
    /// one-time move to identities from the token that served the repo (`gitgate::migrate_identities`);
    /// when a repo is added with a token, to that token's identity; when one is added with none, to
    /// the one identity that can reach it, if exactly one can (`gitgate::choose_identity`,
    /// SKEIN-1638); and when a token is chosen on its card, to that token's identity. Read by what
    /// chooses a repo's credential: `gitgate::mint_token_from` tries this identity's App first, then
    /// its token ticked for the repo (SKEIN-1600), and a box of this repo is given write access to
    /// another repo only within this identity (`gitgate::token_blocker`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// The identities, by id, that could all reach this repo when it was added with none, so skein
    /// did not choose between them and the owner is asked (`gitgate::identity_questions`). Empty
    /// once it has an identity, and for a repo that was not asked about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub identity_candidates: Vec<String>,
    /// Why this repo has no identity, in a sentence, when skein looked for one at add and did not
    /// choose: none reached it, GitHub could not be asked, or several reached it. Empty once it has
    /// an identity.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub identity_note: String,
    /// **A machine-only repo's identity is for reading only** (SKEIN-1605, plan 2.8). Such a repo
    /// has no GitHub side of its own, so its [`Repo::identity`] is the owner's choice on its page
    /// rather than whichever identity reaches it, and it is one of three: none (`identity` is
    /// `None`), in full (`identity` set, this false: its boxes read, use `gh`, commit as it and may
    /// be granted write access to that identity's repos, as a GitHub repo's boxes may), or for
    /// reading only (both set: the identity's read tokens and its committer, and no write access
    /// to anything, so the Inbox refuses its boxes' asks with that reason,
    /// `gitgate::grant_identity`). Never set on a repo with a remote, whose identity is the one
    /// that reaches it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub identity_reads_only: bool,
    /// **Put away by the owner, and kept** (SKEIN-1657, plan 2.7): the safe step beside Remove.
    /// Everything stays — the registration, the mirror, the store, every box's checkout, branch
    /// and conversation — and nothing of the repo runs: archiving stops its boxes
    /// ([`archive_repo`]), no box of it starts while this is set ([`refuse_if_archived`]), the
    /// /next rail leaves it out, and its boxes hold no GitHub token: archiving takes out what was
    /// placed and nothing is placed while this is set (`gitgate::refresh_tokens`, SKEIN-1667).
    ///
    /// **It is still the boxes' repo.** [`repo_for_box`] answers with it as before, so an archived
    /// repo's box keeps its cover, its store and its name; what changes is only whether it may run.
    /// Absent is not archived, which is every repo registered before the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// **Where this repo is going, or went, when it is moved to another machine**
    /// (`docs/designs/move-a-repo.md` §2). Written in the same update as [`Repo::archived`] when a
    /// move begins ([`archive_for_move`]), so nothing of the repo can start between the two: the
    /// flag is what every start reads, and this says why the repo is archived and what the page
    /// shows instead of **Unarchive**. `None` is a repo that is not being moved, which is every repo
    /// registered before the field; unarchiving clears a move that has not arrived
    /// ([`set_archived`]), which is how a move is called off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<Move>,
    /// **This repo was moved here from another machine and is not yet confirmed there**
    /// (`docs/designs/move-a-repo.md` §6). Written by the import with the row, archived, once every
    /// unit is in place and the copy checked; cleared when the machine it left has recorded the
    /// arrival and this one is told so ([`finish_arrival`]). While it is set the repo cannot be
    /// unarchived by hand ([`set_archived`]), so it never runs here while the machine it left could
    /// still call the move off and run it there. `None` is every repo that was not moved here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<Arrival>,
    /// **This repo lives only on this machine** (SKEIN-1660, plan 2.6): it has no remote
    /// anywhere else. Where another repo's boxes push to GitHub, this one's push to its **master
    /// copy**, a bare repository skein made itself at [`master_path`]
    /// ([`add_machine_only_repo`]) and binds into the repo's boxes. `source` is empty.
    ///
    /// The master copy stands where a remote stands, and the rest is as for any repo: the mirror
    /// at [`mirror_path`] is a mirror of it, refreshed at each box start ([`fetch_mirror`]), and
    /// is what a new box is cloned from and what skein reads the repo's files out of. Two
    /// repositories and not one because the repo's boxes can write the master copy, its config
    /// included, and skein runs git only in a repository no box can write: the master copy is
    /// only ever fetched from, never run in (`docs/architecture.md` §9.1).
    ///
    /// Not the local-path repo skein once had. That one's `source` named a checkout on the
    /// person's own disk, which skein read at every box start and which is not reachable from
    /// inside the fleet. This names no path a person chose: the master copy is under skein's own
    /// home, and what it started from (nothing, an uploaded folder, a copy of a remote) was read
    /// once, when the repo was added.
    ///
    /// Its owner is asked no identity question, and its boxes are given no GitHub token until the
    /// owner gives it an identity on its page ([`Repo::identity_reads_only`] says what each choice
    /// gives them, `gitgate::refresh_tokens` places it): [`repo_origin_url`] answers the
    /// master copy's path for it, from this record and not from any repository's config. Absent
    /// is a repo with a remote, which is every repo registered before the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub machine_only: bool,
    /// **Where a machine-only repo's history was copied from**, once, when it was added
    /// ([`LocalStart::Copy`], SKEIN-1674): the URL as it was given, with any user name or password
    /// in it left out ([`url_without_userinfo`]). Shown where the repo's details are, the repo page
    /// and its card, because nothing else says it: the master copy keeps no remote, so nothing in
    /// it leads back there, and nothing is ever fetched from it again.
    ///
    /// A record and not a link. Empty for every other repo, for one started empty or from a folder,
    /// and for one added back over the master copy it kept, whose first add is not this one's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub copied_from: String,
    /// **Heavy jobs may run on other machines** (SKEIN-1743, `docs/designs/jobs-on-another-machine.md`):
    /// whether a job of this repo's boxes may be sent to a paired machine with `skein-job run
    /// --on`. Off for every repo until the owner turns it on; off, such a job runs here and says
    /// why (`remotejob::send`). Read from the next job on. The repo page's switch for it is
    /// build item 7.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jobs_may_leave: bool,
}

/// Where a repo's move is taking it ([`Repo::moving`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveTo {
    /// A paired machine, by the name it is shown under.
    Machine(String),
    /// A file to carry over by hand, by its path here: the machine it reaches is not known.
    File(String),
}

/// A move of a repo to another machine, as its source records it ([`Repo::moving`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    pub to: MoveTo,
    /// When the move began, RFC 3339.
    pub at: String,
    /// The boxes that were running when the move began, which the target starts on arrival and
    /// no others (owner, 2026-12-11). Kept as first written when the same move is asked again,
    /// since by then the first attempt has stopped them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub running: Vec<String>,
    /// The id of the bundle the move was packed into: the SHA-256 of its manifest frame, in hex.
    /// The target's check ends by naming its first characters ([`arrival_code`]), and only that
    /// code records the arrival here ([`confirm_arrival`]). Empty until a pack finishes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bundle: String,
    /// The target confirmed it holds the repo and checked it (design §6): the repo then reads
    /// "moved to", not "moving", and is not unarchived here ([`set_archived`]). Written only by
    /// [`confirm_arrival`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub arrived: bool,
}

/// A repo moved here, checked, and waiting for the machine it left to record that
/// ([`Repo::arrival`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arrival {
    /// The id of the bundle it came in ([`Move::bundle`] on the machine it left).
    pub bundle: String,
    /// When the copy here was checked, RFC 3339.
    pub checked_at: String,
    /// The boxes to start once the arrival is confirmed: those running there when the move
    /// began ([`Move::running`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub start: Vec<String>,
}

/// **What a registry entry with nothing but an id, a source and a store parses as** — and
/// therefore what a fixture that has no opinion should inherit.
///
/// Written through serde rather than derived, and that is the whole point. `Repo`'s defaults are
/// not Rust's: `agent` is `default_agent()`, `review_queue` is TRUE because absent means a file
/// written when every queue was on, A
/// `#[derive(Default)]` would hand every fixture an empty agent and a switched-off queue, so
/// tests would inherit a repo that is quietly the opposite of the one they meant.
///
/// Round-tripping the minimal entry means there is no second list of defaults to keep in step with
/// the serde attributes. Drift is not made unlikely here; it is made unrepresentable.
impl Default for Repo {
    fn default() -> Self {
        serde_json::from_value(serde_json::json!({"id": "", "source": "", "store": ""}))
            .expect("a registry entry needs an id, a source and a store, and nothing else")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repo registered now does not start polling GitHub, and an older file that never wrote the
    /// field keeps the queue it has been running with.
    ///
    /// The two are deliberately different answers, and conflating them is how an upgrade turns off
    /// something somebody was watching: what a NEW repo starts as is a choice about spending, and
    /// what an ABSENT field means is a fact about a file written when every queue was on.
    #[test]
    fn a_new_repo_starts_without_a_queue_and_an_old_file_keeps_its_own() {
        let old: Repo = serde_json::from_value(serde_json::json!({
            "id": "written-before-the-field",
            "source": "https://github.com/acme/thing.git",
            "source_tree": "",
            "store": "",
        }))
        .unwrap();
        assert!(
            old.review_queue,
            "an upgrade switched off a queue that had been running, without asking"
        );

        let explicit: Repo = serde_json::from_value(serde_json::json!({
            "id": "said-so",
            "source": "https://github.com/acme/thing.git",
            "source_tree": "",
            "store": "",
            "review_queue": false,
        }))
        .unwrap();
        assert!(!explicit.review_queue, "a deliberate off was not honoured");
    }

    /// **A repo registered before archiving existed is not archived, and an unarchived repo writes
    /// nothing for it** (SKEIN-1657). What fails it: the serde default flipped (every old repo
    /// refuses to start its boxes), or `skip_serializing_if` dropped (every repos.json grows a line).
    #[test]
    fn a_repo_is_archived_only_when_it_says_so() {
        let old: Repo = serde_json::from_value(serde_json::json!({
            "id": "old", "source": "https://github.com/acme/thing.git", "store": "",
        }))
        .unwrap();
        assert!(!old.archived);
        assert!(serde_json::to_value(&old)
            .unwrap()
            .get("archived")
            .is_none());
        let put_away = Repo {
            archived: true,
            ..old
        };
        let back: Repo = serde_json::from_value(serde_json::to_value(&put_away).unwrap()).unwrap();
        assert!(back.archived);
    }

    /// **A `repos.json` that still carries the peer switch is read, and the switch is dropped**
    /// (SKEIN-1618).
    ///
    /// `peer_messaging` was a per-repo field until the owner retired it on 2026-12-09: every box
    /// is on the peer network now. Files written before that still have the key, some of them
    /// `false`. Such a file must go on loading, or one retired key would cost the fleet its whole
    /// repo list, and what is written back must not carry it, or the file would go on saying
    /// something no code reads.
    ///
    /// **What would make this fail:** `#[serde(deny_unknown_fields)]` on [`Repo`] (the old file
    /// stops parsing), or the field coming back.
    #[test]
    fn a_repos_json_that_still_carries_the_peer_switch_is_read_and_the_switch_is_dropped() {
        let from_before: Repo = serde_json::from_str(
            r#"{"id":"web","source":"git@x:web","store":"/s","peer_messaging":false}"#,
        )
        .expect("a repos.json entry written before the switch was retired no longer parses");
        assert_eq!(from_before.id, "web");
        let written = serde_json::to_value(&from_before).unwrap();
        assert!(
            written.get("peer_messaging").is_none(),
            "the retired switch is written back into repos.json: {written}"
        );
    }

    /// **A `repos.json` that still carries the per-repo telemetry switch is read, and the switch
    /// is dropped** (SKEIN-1607).
    ///
    /// `anthropic_telemetry` was a per-repo field until the owner's product review made it one
    /// fleet setting (`config::Config::anthropic_telemetry`). Files written before still have the
    /// key, `true` where someone hand-edited it on. Such a file must go on loading, or one retired
    /// key would cost the fleet its whole repo list, and what is written back must not carry it.
    ///
    /// **What would make this fail:** `#[serde(deny_unknown_fields)]` on [`Repo`] (the old file
    /// stops parsing), or the field coming back.
    #[test]
    fn a_repos_json_that_still_carries_the_telemetry_switch_is_read_and_the_switch_is_dropped() {
        let from_before: Repo = serde_json::from_str(
            r#"{"id":"web","source":"git@x:web","store":"/s","anthropic_telemetry":true}"#,
        )
        .expect("a repos.json entry written before the switch went fleet-wide no longer parses");
        assert_eq!(from_before.id, "web");
        let written = serde_json::to_value(&from_before).unwrap();
        assert!(
            written.get("anthropic_telemetry").is_none(),
            "the retired switch is written back into repos.json: {written}"
        );
    }
}
