//! The repo list, `repos.json` under the home: what one managed repo is, and the one read and the
//! one write of the file. The lock around a change, the micro-cache and the refusal to write over a
//! list that will not parse are `repos`' (`repos::update_repos`).

use serde::{Deserialize, Serialize};
use std::path::Path;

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
    pub store: String, // host shared store, `repos/<id>/store/data` unless registered with another
    /// The branch a new box of this repo starts from. Empty ⇒ whatever the remote calls its own
    /// default.
    ///
    /// **Per repo** (the owner, 2026-09-27): one fleet-wide value could only be honoured by the repos
    /// whose remote had that branch. It is not trusted on its own —
    /// [`crate::fleet::base_branch`] asks the remote with `ls-remote --symref` and takes this only
    /// if the remote has it.
    /// What reads the resolver is the clone a box comes up on (`fleet::clone_script`). A merge never reads it: it reads the pull request's own base.
    #[serde(default)]
    pub base_branch: String,
    // No `agent` (the owner, 2026-09-27): the runtime is the fleet's default plus a pick per box
    // (`runtime::fleet_default_runtime`).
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
    // No `anthropic_telemetry` (SKEIN-1607): one fleet setting now
    // (`config::Config::anthropic_telemetry`). No `review_queue` (SKEIN-1735): the PR review queue
    // went with the old page.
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
    /// the account its boxes act as on GitHub. `None` for a repo given none yet. Set when a
    /// repo is added with a token, to that token's identity; when one is added with none, to
    /// the one identity that can reach it, if exactly one can (`gitgate::choose_identity`,
    /// SKEIN-1638); and when a token is chosen on its card, to that token's identity. Read by what
    /// chooses a repo's credential: `gitgate::mint_token_from` tries this identity's App first, then
    /// its token ticked for the repo (SKEIN-1600), and a box of this repo is given write access to
    /// another repo only within this identity (`gitgate::token_blocker`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// **The owner said no GitHub identity acts for this repo** (SKEIN-2031). Not the same as
    /// [`Repo::identity`] being `None`, which alone is a repo nobody has chosen for yet, and which
    /// the owner is asked about (`gitgate::identity_questions`). Its boxes are given no GitHub
    /// token and work as any box does. Set and cleared only by the owner's choice for this repo
    /// (`gitgate::put_repo_identity`): adding it again, a token stored for it and a move to another
    /// machine all leave it. An [`Repo::identity`] beside it wins, and a repo that lives only on
    /// this machine never has it, since none is its ordinary state.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_identity: bool,
    /// **Which of its identity's tokens this repo pushes with**, by credential id, when the owner
    /// chose one (SKEIN-1988). A token's ticks are the repos it is allowed for, and several of an
    /// identity's tokens may be allowed for one repo; this picks among them without unticking the
    /// others, so choosing never shrinks what the owner allowed. `None`, or a token no longer
    /// ticked for the repo, is the first one ticked (`gitgate::tokens_ticked_for`). Cleared when the
    /// repo moves to another identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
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
    /// **The boxes of a repo moved here that are still to be started**, those of [`Arrival::start`] not
    /// tried yet: taken over from it as the repo is unarchived, and each taken off once its start
    /// has ended, so a skein that stops in between goes on with the rest ([`start_the_rest`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to_start: Vec<String>,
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
    /// only ever fetched from, never run in (`docs/decisions/a-box-is-covered-not-enumerated.md`).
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
    /// why (`remotejob::send`). Read from the next job on. Set by the repo page's switch, through
    /// `POST /api/repos/<id>/settings` (SKEIN-1800).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jobs_may_leave: bool,
    /// The last move of it from here that was called off, until the next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_ended: Option<MoveEnded>,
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

impl Default for MoveTo {
    fn default() -> Self {
        MoveTo::File(String::new())
    }
}

/// How far a move has come ([`Move::stage`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Its boxes are being stopped, then the repo packed, then by file sealed: the work of `skein
    /// send-repo`, which writes each as it begins it.
    Stop,
    Pack,
    Seal,
    /// To a machine: packed, and on its way there or being checked there ([`Move::whole`]).
    Send,
    /// To a machine: recorded here as arrived, and not yet known to be started there.
    Start,
    /// Nothing more to do here: started there, or the file written for the person to carry.
    Done,
    /// It stopped, and [`Move::said`] says why and what to do.
    Failed,
    /// Called off, which only a [`MoveEnded`] is.
    Cancelled,
}

/// What became of a repo's last move that was called off ([`Repo::move_ended`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveEnded {
    pub to: MoveTo,
    pub said: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restarted: bool,
}

/// A move of a repo to another machine, as its source records it ([`Repo::moving`]): all that is
/// known of it, so whichever skein reads it can take it on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The target confirmed it holds the repo and checked it (`docs/designs/move-a-repo.md` §6): the repo then reads
    /// "moved to", not "moving", and is not unarchived here ([`set_archived`]). Written only by
    /// [`confirm_arrival`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub arrived: bool,
    /// `None` in a move an earlier skein recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
    /// To a paired machine: its fleet id, and the bundle packed for it, by its path here.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub peer: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outgoing: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_caches: bool,
    /// Written before the last of the bundle goes: from then on the machine may have all of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// The person called it off. In one record with [`Move::arrived`], so only one of them is ever
    /// written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel: bool,
    /// skein restarted during it, so its page says how it goes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restarted: bool,
    /// How it ended, or what it waits for.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    /// The `skein send-repo` that packs it: its pid, and the boot and the time it started
    /// (`util::process_now`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<(u32, String, u64)>,
    /// What of the work was not packed, by its path here, so it is only here: named with the move's
    /// result and before the copy here is deleted ([`crate::volume::only_here`]). `None` until a
    /// pack finishes, and in a move packed by a skein that did not write it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Vec<String>>,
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
/// Written through serde rather than derived, and that is the whole point: the day a field's
/// serde default is not Rust's (as `agent` and `review_queue` once were), a `#[derive(Default)]`
/// would hand every fixture a repo that is quietly the opposite of the one it meant.
///
/// Round-tripping the minimal entry means there is no second list of defaults to keep in step with
/// the serde attributes. Drift is not made unlikely here; it is made unrepresentable.
impl Default for Repo {
    fn default() -> Self {
        serde_json::from_value(serde_json::json!({"id": "", "source": "", "store": ""}))
            .expect("a registry entry needs an id, a source and a store, and nothing else")
    }
}

/// The repo list. A file nobody has written is no repos, which is what a fresh install is; a file
/// that cannot be read or parsed, the zero-length one a crash can leave included, is `Err`, naming
/// it. Read through `util::read_settled`, so a file being replaced is read whole.
pub fn read(home: &Path) -> Result<Vec<Repo>, String> {
    let path = super::home::repos(home);
    let text = match crate::util::read_settled(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    serde_json::from_str::<Vec<Repo>>(&text).map_err(|e| format!("parsing {}: {e}", path.display()))
}

/// Whether the import that brought repo `id` here landed whole, by its receipt. Its whole type and its
/// writer are `volume`'s; this is the one field read outside it, by what must know that nothing more
/// of the repo is on its way. No receipt, or one that does not read, is no.
pub fn import_landed(home: &Path, id: &str) -> bool {
    #[derive(Deserialize)]
    struct Receipt {
        complete: bool,
    }
    std::fs::read(super::home::import_receipt(home, id))
        .ok()
        .and_then(|text| serde_json::from_slice::<Receipt>(&text).ok())
        .is_some_and(|receipt| receipt.complete)
}

/// Write the list whole, pretty and atomically, making the home if it is not there. Takes no lock:
/// the caller holds the repo-list lock across its read and this write.
pub fn write(home: &Path, repos: &[Repo]) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("mkdir {}: {e}", home.display()))?;
    let bytes = serde_json::to_vec_pretty(repos).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&super::home::repos(home), home, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// **The list reads back as written; no file is no repos, and a file that will not parse is
    /// not.** `repos::update_repos` refuses on the `Err`, which is what keeps one bad byte from
    /// turning an add into the delete of every other repo (SKEIN-347).
    ///
    /// What would make it fail: `write` not writing where `read` looks, or an unreadable file read
    /// as an empty list.
    #[test]
    fn the_repo_list_reads_back_as_written_and_an_unreadable_one_is_said() {
        let home = crate::testutil::tempdir();
        assert!(read(&home).unwrap().is_empty(), "no file is no repos");
        let repo = Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            store: "/s".into(),
            ..Repo::default()
        };
        write(&home, std::slice::from_ref(&repo)).unwrap();
        let back = read(&home).unwrap();
        assert_eq!(
            back.iter()
                .map(|r| (r.id.as_str(), r.source.as_str()))
                .collect::<Vec<_>>(),
            [("web", "https://github.com/acme/web.git")]
        );
        std::fs::write(super::super::home::repos(&home), "").unwrap();
        let why = read(&home).expect_err("a zero-length file is not an empty list");
        assert!(
            why.contains("repos.json"),
            "the refusal names the file: {why}"
        );
    }
}
