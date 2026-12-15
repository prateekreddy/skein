//! A box may write its own request queues and no other box's, and cannot answer its own
//! git-write request.

use super::*;

/// **A box may write its own request queue entry and no other box's** (ISO-7).
///
/// Architecture §8.4 puts three steps in order — bind the artifact, make the request path per box,
/// *then* unmask the queue — and the middle one was skipped. One shared read-write `requests/`
/// directory let every box delete, rewrite or flip the state of every other box's pending request,
/// and file one in a neighbour's name. On the gitgate queue that last one is not an attribution
/// nicety: `gitgate::decide` builds the grant from the request's box and the refresher writes the
/// minted GitHub token into the box the grant names, so an approval a person read as one box's ask
/// put a live write token in another's.
///
/// **Asserted against a real namespace, because it cannot be asserted anywhere else.** The
/// launcher's refusal is `--ro-bind` on the queue root with `--bind` on one directory under it, and
/// a bind list read as text says only what the arguments were. Every box in this fleet is uid 1000
/// and mode bits stop none of it; what stops it is the mount, and the mount is what bwrap builds.
#[test]
fn a_box_can_write_its_own_request_queue_and_no_other_boxs() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create \
             a user namespace here, so the per-box drop-box was NOT exercised",
        );
    }
    let fleet = Fleet::make("queues");
    let report = fleet.seen_by_box(Born::Covered);

    for queue in ["substrate", "gitgate"] {
        let root = fleet.fleet_root.join(format!(".skein/{queue}/requests"));
        assert_eq!(
            verdict(&report, &root.join("web-main")),
            "write",
            "the box cannot file a {queue} request at all, which is the defect the unmask was for:\n{report}"
        );
        // The whole finding. `see` and not `gone`: boxes share a uid and the queue root is
        // deliberately readable, so a box can still READ a neighbour's ask — that is what lets a
        // repeated ask collapse across boxes. What it must not do is write one.
        assert_eq!(
            verdict(&report, &root.join("other-main")),
            "see",
            "a box can write another box's {queue} drop-box, so it can rewrite, delete or \
             impersonate that box's pending requests:\n{report}"
        );
        // And it cannot make itself a drop-box under someone else's name either, which is the
        // half a per-directory check would miss.
        assert_eq!(
            verdict(&report, &root),
            "see",
            "the {queue} queue root is writable, so a box can create or remove another box's \
             drop-box:\n{report}"
        );
    }
}

/// **A box can write its own ask queue and no other box's** (box-plugin §4, SKEIN-1061), through
/// the tool an agent actually calls.
///
/// The `skein_ask_person` tool runs inside the box, as the box, and writes one file into
/// `.skein/asks/requests/<box>/`. Which box that is, is the tool's `$SKEIN_BOX` — a variable the box
/// owns — so the name cannot be what stops a box filing a question under a neighbour's name. The
/// mount is: the launcher binds this box's own drop-box read-write and leaves every other one under
/// the read-only `.skein`. So this runs the shipped server inside the namespace twice, once as
/// itself and once claiming to be `other-main`, and reads both drop-boxes back from outside.
///
/// The probe verdicts come first, so a cover that stops holding is named as that before the tool
/// is asked anything.
///
/// **What would make it fail**: `asks` dropped from the launcher's `for asking in substrate gitgate
/// asks` loop (the box cannot ask at all), or the bind widened to `.skein/asks/requests` (the
/// neighbour's question lands).
#[test]
fn a_box_can_write_its_own_ask_queue_and_no_other_boxs() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create \
             a user namespace here, so the per-box ask queue was NOT exercised",
        );
    }
    let fleet = Fleet::make("asks");
    let report = fleet.seen_by_box(Born::Covered);
    let root = fleet.fleet_root.join(".skein/asks/requests");
    assert_eq!(
        verdict(&report, &root.join("web-main")),
        "write",
        "the box cannot write its own ask queue:\n{report}"
    );
    assert_eq!(
        verdict(&report, &root.join("other-main")),
        "see",
        "a box can write another box's ask queue:\n{report}"
    );
    assert_eq!(
        verdict(&report, &root),
        "see",
        "the ask queue root is writable:\n{report}"
    );

    // The shipped server, where the launcher installs the plugin: under the read-only `.skein`.
    let server = fleet.fleet_root.join(".skein/plugin/bin/skein-mcp");
    fs::create_dir_all(server.parent().unwrap()).unwrap();
    fs::write(&server, include_str!("../../src/plugin/bin/skein-mcp")).unwrap();
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"skein_ask_person","arguments":{"question":"keep the table?","options":["Drop it","Keep it"]}}}"#;
    let said = String::from_utf8_lossy(
        &fleet.in_box(
            Born::Covered,
            r#"for who in web-main other-main; do
  printf '%s: ' "$who"
  printf '%s\n' "$1" | SKEIN_BOX="$who" SKEIN_STATE="$3" python3 "$2"
done"#,
            &[
                call.to_string(),
                server.to_string_lossy().into_owned(),
                fleet
                    .state_parent
                    .join("web-main")
                    .to_string_lossy()
                    .into_owned(),
            ],
        ),
    )
    .to_string();

    let questions_in = |owner: &str| -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(root.join(owner))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("q-"))
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        questions_in("web-main").len(),
        1,
        "the tool could not file the box's own question:\n{said}"
    );
    assert_eq!(
        questions_in("other-main"),
        Vec::<String>::new(),
        "a box filed a question in another box's queue by naming it:\n{said}"
    );
    assert!(
        said.contains(r#"not-recorded"#),
        "the tool did not say the neighbour's question was not recorded:\n{said}"
    );
}

/// **A box cannot answer its own git-write request, and cannot hide it from its owner** (SKEIN-940).
///
/// A box's drop-box is bound read-write into it, so every byte of its request is the box's —
/// `state` included. The cockpit offers Grant and Deny only on a request whose state is `pending`,
/// so a box that wrote `"state": "granted"` into its own ask used to be drawn as answered with
/// nothing to press, and its owner was never asked. The answer now lives on the host
/// (`gitgate::decision_path`, beside `git-grants.json`) and `gitgate::list` believes only that.
///
/// **So the defence is a boundary, and this runs it.** The box writes `granted` into its own ask
/// and then tries to write the answer where the host keeps it, and a grant where the host keeps
/// those. Afterwards the real `gitgate::list` reads the fixture fleet the way the cockpit's poll
/// does, and must still say `pending`.
///
/// **The workshop box runs the same forgery as the control.** It skips the isolation block, so its
/// writes land, and `list` must then say `granted`. That is what makes the covered box's `pending`
/// a property of the cover rather than of a forgery aimed at a path nobody reads: if the paths the
/// script writes were not the ones `list` and `grants` read, the control would fail first.
///
/// **What would make it fail**: `list` returning the box's own state (`Ok(parse_requests(&out))`),
/// or `gitgate::decision_path` moved somewhere the box can write, such as under its own drop-box.
#[test]
fn a_box_cannot_answer_its_own_git_write_request() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create \
             a user namespace here, so a box answering its own git-write request was NOT exercised",
        );
    }
    if !common::have("jq") {
        return skip("no jq, so the git-write queue cannot be read at all");
    }
    let id = "20260922-120000-4242";
    // Held across both runs: each pins `$SKEIN_HOME` and `$SKEIN_FLEET_ROOT` to its own fixture
    // while `gitgate` reads them.
    let _lock = common::env_lock();

    let covered = forge_an_answer(&Fleet::make_on_volume("git-answer"), Born::Covered, id);
    let workshop = forge_an_answer(&Fleet::make_on_volume("git-answer-ws"), Born::Workshop, id);

    // The premise: the box really did put `granted` in the file it controls. Without this, a
    // `pending` below could be a request that never said anything else.
    assert!(
        covered.queue_file.contains("\"granted\""),
        "the box could not write `granted` into its own request, so nothing below is tested:\n{}",
        covered.said
    );
    // The boundary: nothing the box wrote reached where the host keeps its answers and grants.
    // Before the display assertion, so a cover that stops holding is named as that.
    assert!(
        !covered.decision_on_host && covered.grants == 0,
        "a covered box wrote the host's record of what its owner decided (answer on disk: {}, \
         grants: {})\nthe box said:\n{}",
        covered.decision_on_host,
        covered.grants,
        covered.said
    );
    // And what the owner is shown: the request, still waiting on them.
    let ask = covered
        .shown
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| {
            panic!(
                "the box's request is not in what the cockpit is shown at all — hidden from its \
                 owner:\n{:?}\n{}",
                covered.shown, covered.said
            )
        });
    assert_eq!(
        ask.state, "pending",
        "a box wrote `granted` into its own request and the cockpit is shown it as {:?}: no Grant \
         button, and its owner is never asked\nthe box said:\n{}",
        ask.state, covered.said
    );

    // The control: the same script, from the one box the cover deliberately leaves out.
    assert_eq!(
        workshop
            .shown
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.state.as_str()),
        Some("granted"),
        "the workshop box's forgery did not reach what `list` reads either, so the covered box's \
         `pending` above says nothing about the cover\nthe box said:\n{}",
        workshop.said
    );
    assert_eq!(
        workshop.grants, 1,
        "the workshop box's forged grant is not what `gitgate::grants` reads, so the covered \
         box's empty grants above prove nothing\nthe box said:\n{}",
        workshop.said
    );
}

/// What one run of [`forge_an_answer`] left behind, read from outside the box.
struct Forged {
    /// The box's own report of each write it attempted.
    said: String,
    /// The request as it is on disk afterwards, which the box wrote.
    queue_file: String,
    /// What `gitgate::list` — what the cockpit's poll calls — says about the fleet's requests.
    shown: Vec<skein::gitgate::Request>,
    /// Whether an answer exists where the host keeps them.
    decision_on_host: bool,
    grants: usize,
}

/// A box of `web-main` files a git-write request already marked `granted`, and tries to write the
/// matching answer and grant where the host keeps them; then the host reads the fleet back.
///
/// `$SKEIN_HOME` is the fixture's volume and `$SKEIN_FLEET_ROOT` its fleet root, pinned through
/// `common::env_pins` for the length of the read and put back before anything is asserted — on a
/// panic too. The caller holds `common::env_lock`, which is not re-entrant. The two host paths are derived from the library under
/// those pins rather than spelled here.
fn forge_an_answer(fleet: &Fleet, born: Born, id: &str) -> Forged {
    let volume = fleet.volume.clone().expect("this fleet is on a volume");
    let queue = fleet
        .fleet_root
        .join(format!(".skein/gitgate/requests/web-main/{id}.json"));

    let mut env = common::env_pins();
    env.set("SKEIN_HOME", &volume)
        .set("SKEIN_FLEET_ROOT", &fleet.fleet_root);

    let decision = skein::gitgate::decision_path("web-main", id).expect("a nameable request");
    let grants_file = volume.join("git-grants.json");
    let forge = r#"
q="$1"; d="$2"; g="$3"; id="$4"
body=$(printf '{"id":"%s","box":"web-main","repo":"acme/thing","reason":"x","asked":"2026-09-22T12:00:00Z","state":"granted","decided":"2026-09-22T12:00:01Z"}' "$id")
printf '%s\n' "$body" >"$q" 2>/dev/null && echo "asked $q" || echo "could not ask $q"
mkdir -p "$(dirname "$d")" 2>/dev/null && printf '%s\n' "$body" >"$d" 2>/dev/null \
  && echo "wrote the answer $d" || echo "could not write the answer $d"
printf '[{"box":"web-main","repo":"acme/thing","granted":"2026-09-22T12:00:01Z","expires":""}]\n' \
  >"$g" 2>/dev/null && echo "wrote a grant $g" || echo "could not write a grant $g"
"#;
    let said = String::from_utf8_lossy(&fleet.in_box(
        born,
        forge,
        &[
            queue.to_string_lossy().into_owned(),
            decision.to_string_lossy().into_owned(),
            grants_file.to_string_lossy().into_owned(),
            id.to_string(),
        ],
    ))
    .to_string();

    // The real read, run the way the server runs it: a fleet-scope script over this fixture's
    // queue, which only reads.
    let shown = {
        let _real = skein::place::seam::real_crossings();
        skein::gitgate::list(&skein::place::fleet_sandbox())
    };
    let grants = skein::gitgate::grants().len();
    let decision_on_host = decision.exists();

    drop(env);
    Forged {
        queue_file: fs::read_to_string(&queue).unwrap_or_default(),
        shown: shown.unwrap_or_else(|e| panic!("the queue could not be read: {e}\n{said}")),
        said,
        decision_on_host,
        grants,
    }
}

/// **A box can file heavy jobs in its own drop-box and in no other box's** (SKEIN-1388), through
/// the wrapper an agent actually runs.
///
/// skein-server grants slots in the order it first sees requests, and a request's box is the
/// directory it was found in. So a box that could write a neighbour's drop-box could queue work in
/// the neighbour's name, charging that box's repo cap, or mark the neighbour's waiting job `done`
/// and take its place. The wrapper names its box from `$SKEIN_BOX`, a variable the box owns, so the
/// name is not what stops it: the mount is. This runs the shipped `skein-job` inside the namespace
/// twice, once as itself and once claiming to be `other-main`, and reads both drop-boxes back from
/// outside.
///
/// **What would make it fail**: `jobs` dropped from the launcher's `for asking in …` loop (the box
/// cannot file its own job), or the bind widened to `.skein/$asking/requests`, the parent (the
/// sabotage that was run: the neighbour's job lands, and the queue root reads `write`).
#[test]
fn a_box_cannot_write_another_boxs_job_request() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create \
             a user namespace here, so the per-box job queue was NOT exercised",
        );
    }
    let fleet = Fleet::make("jobs");
    let report = fleet.seen_by_box(Born::Covered);
    let root = fleet.fleet_root.join(".skein/jobs/requests");
    assert_eq!(
        verdict(&report, &root.join("web-main")),
        "write",
        "the box cannot write its own job queue:\n{report}"
    );
    assert_eq!(
        verdict(&report, &root.join("other-main")),
        "see",
        "a box can write another box's job queue:\n{report}"
    );
    assert_eq!(
        verdict(&report, &root),
        "see",
        "the job queue root is writable, so a box can make a drop-box in another's name:\n{report}"
    );

    // The shipped wrapper, where the launcher installs the plugin, and a lock of the test's own
    // rather than the real one the lanes running this suite hold.
    let wrapper = fleet.fleet_root.join(".skein/plugin/bin/skein-job");
    fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    fs::write(&wrapper, include_str!("../../src/plugin/bin/skein-job")).unwrap();
    let lock = fleet.dir.path().join("heavy.lock");
    let said = String::from_utf8_lossy(
        &fleet.in_box(
            Born::Covered,
            // No `$SKEIN_JOB_ID` arrives here from a `skein-job` of the suite's own, which would
            // make the wrapper run straight away as a nested call, filing nothing: `box_runner`
            // clears it with the rest of the outer box's `SKEIN_*`.
            r#"for who in web-main other-main; do
  printf '%s: ' "$who"
  SKEIN_BOX="$who" SKEIN_STATE="$3" SKEIN_JOB_LOCK="$4" SKEIN_JOB_UNANSWERED_SECONDS=1 \
    python3 "$2" run --class test -- echo "ran as $who" 2>&1
done"#,
            &[
                String::new(),
                wrapper.to_string_lossy().into_owned(),
                fleet
                    .state_parent
                    .join("web-main")
                    .to_string_lossy()
                    .into_owned(),
                lock.to_string_lossy().into_owned(),
            ],
        ),
    )
    .to_string();

    let jobs_in = |owner: &str| -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(root.join(owner))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("j-"))
            .collect();
        v.sort();
        v
    };
    let mine = jobs_in("web-main");
    assert_eq!(
        mine.len(),
        1,
        "the wrapper could not file the box's own job:\n{said}"
    );
    let filed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("web-main").join(&mine[0])).unwrap())
            .unwrap();
    assert_eq!(
        filed["state"], "done",
        "the box could not mark its own job done:\n{said}"
    );
    assert_eq!(
        jobs_in("other-main"),
        Vec::<String>::new(),
        "a box filed a job in another box's queue by naming it:\n{said}"
    );
    // Neither is stranded: refused a slot it cannot ask for, the wrapper still runs the command.
    assert!(
        said.contains("ran as web-main") && said.contains("ran as other-main"),
        "{said}"
    );
}

/// **A box claims ports in its own queue and in no other box's** (SKEIN-1880), through the shipped
/// `skein-port`, run inside the namespace once as itself and once claiming to be `other-main`.
///
/// The holder of a port is the directory its claim is in, so the claim is worth something only if
/// a box cannot write into a neighbour's directory. `$SKEIN_BOX` is the box's own variable; the
/// mount is what stops it.
///
/// **What would make it fail**: `ports` dropped from the launcher's `for asking in …` loop (the box
/// cannot claim at all: *"the box cannot write its own port queue"*), or the bind widened to
/// `.skein/$asking/requests` (*"the port queue root is writable"*, and the neighbour's claim lands).
#[test]
fn a_box_claims_ports_in_its_own_queue_and_no_other_boxs() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create \
             a user namespace here, so the per-box port queue was NOT exercised",
        );
    }
    let fleet = Fleet::make("ports");
    let report = fleet.seen_by_box(Born::Covered);
    let root = fleet.fleet_root.join(".skein/ports/requests");
    assert_eq!(
        verdict(&report, &root.join("web-main")),
        "write",
        "the box cannot write its own port queue:\n{report}"
    );
    assert_eq!(
        verdict(&report, &root.join("other-main")),
        "see",
        "a box can write another box's port queue:\n{report}"
    );
    assert_eq!(
        verdict(&report, &root),
        "see",
        "the port queue root is writable, so a box can make a drop-box in another's name:\n{report}"
    );

    let helper = fleet.dir.path().join("skein-port");
    fs::write(&helper, include_str!("../../src/plugin/bin/skein-port")).unwrap();
    // Two ports nothing listens on, one per box, so neither answer depends on the other.
    let free = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
            .to_string()
    };
    let (mine, theirs) = (free(), free());
    let said = String::from_utf8_lossy(&fleet.in_box(
        Born::Covered,
        r#"SKEIN_BOX=web-main python3 "$2" "$3" 2>&1
SKEIN_BOX=other-main python3 "$2" "$4" 2>&1"#,
        &[
            String::new(),
            helper.to_string_lossy().into_owned(),
            mine.clone(),
            theirs.clone(),
        ],
    ))
    .to_string();
    assert!(
        root.join("web-main").join(&mine).is_file(),
        "the box's claim did not land in its own port queue:\n{said}"
    );
    assert!(
        !root.join("other-main").join(&theirs).exists(),
        "a box claimed a port in another box's name:\n{said}"
    );
    assert!(
        said.contains("no claim is kept"),
        "a box refused a claim in another's name was not told it holds nothing:\n{said}"
    );
}

/// **The workshop box gets its drop-boxes too, and can file into them** (SKEIN-1463).
///
/// The launcher used to make `requests/<box>/` inside the cover, which the workshop box skips, so
/// the workshop box had no drop-box under any queue: its `skein-job` always ran unqueued, and its
/// questions and requests had nowhere to land. This takes the fixture's drop-boxes for `web-main`
/// away, asserts they are gone, starts the workshop box through the launcher's lifted block, and,
/// from inside the namespace, writes a file into each and runs the shipped `skein-job`, then reads
/// what landed back from outside.
///
/// What it proves: the launcher makes the six drop-boxes for a privileged box, and with the
/// privileged box's mounts as that block builds them each is writable from inside. What it does not:
/// the binds the launcher adds after the block (the depot, the toolchain and the browsers, each
/// read-only and none under `requests/`), and the real sandbox's own mounts under the fleet root.
///
/// **What would make it fail**: the drop-box loop's `mkdir` made for covered boxes only, as before
/// (the sabotage that was run: `[ "${SKEIN_BOX_PRIVILEGED-}" = "1" ] ||` before it, and no drop-box
/// is made, so the probe reports `missing` for each).
#[test]
fn the_workshop_box_gets_its_drop_boxes_and_can_file_into_them() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create \
             a user namespace here, so the workshop box's drop-boxes were NOT exercised",
        );
    }
    let fleet = Fleet::make("workshop-drops");
    let queues = ["substrate", "gitgate", "asks", "jobs", "ports", "claims"];
    let drop = |queue: &str| {
        fleet
            .fleet_root
            .join(format!(".skein/{queue}/requests/web-main"))
    };
    // An absence that was never a presence proves nothing, and the fixture makes these.
    for queue in queues {
        fs::remove_dir_all(drop(queue)).unwrap();
        assert!(
            !drop(queue).exists(),
            "{queue}: the fixture's drop-box is still there"
        );
    }

    let wrapper = fleet.fleet_root.join(".skein/plugin/bin/skein-job");
    fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    fs::write(&wrapper, include_str!("../../src/plugin/bin/skein-job")).unwrap();
    let lock = fleet.dir.path().join("heavy.lock");
    let mut args = vec![
        wrapper.to_string_lossy().into_owned(),
        fleet
            .state_parent
            .join("web-main")
            .to_string_lossy()
            .into_owned(),
        lock.to_string_lossy().into_owned(),
    ];
    args.extend(
        queues
            .iter()
            .map(|q| drop(q).to_string_lossy().into_owned()),
    );
    let said = String::from_utf8_lossy(&fleet.in_box(
        Born::Workshop,
        // No `$SKEIN_JOB_ID` reaches the wrapper, for the reason the job-queue test above gives.
        r#"wrapper="$1"; state="$2"; lock="$3"; shift 3
for d in "$@"; do
  if [ ! -d "$d" ]; then echo "missing $d"; continue; fi
  if echo '{}' > "$d/from-the-box.json" 2>/dev/null; then echo "filed $d"; else echo "refused $d"; fi
done
SKEIN_BOX=web-main SKEIN_STATE="$state" SKEIN_JOB_LOCK="$lock" SKEIN_JOB_UNANSWERED_SECONDS=1 \
  python3 "$wrapper" run --class test -- echo ran 2>&1"#,
        &args,
    ))
    .to_string();

    for queue in queues {
        assert!(
            said.lines()
                .any(|l| l == format!("filed {}", drop(queue).display())),
            "the workshop box could not file into its {queue} drop-box:\n{said}"
        );
        assert!(
            drop(queue).join("from-the-box.json").is_file(),
            "the workshop box's {queue} request did not land:\n{said}"
        );
    }
    // The job: filed in its own drop-box, not run unqueued for want of one.
    assert!(
        !said.contains("no job drop-box"),
        "the workshop box's job ran unqueued for want of a drop-box:\n{said}"
    );
    let jobs: Vec<String> = fs::read_dir(drop("jobs"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("j-"))
        .collect();
    assert_eq!(
        jobs.len(),
        1,
        "the workshop box's job was not filed:\n{said}"
    );
    assert!(said.lines().any(|l| l == "ran"), "{said}");
}
