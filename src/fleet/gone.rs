//! **What each remover removes, for each state a box's name can be in**, held as the table below and
//! read off the acts themselves over a scratch home and fleet root.

use crate::state::belongs::{self, Deleted, Whose};
use crate::state::starts::Starting;
use crate::testutil::{env_lock, env_pins, tempdir};
use crate::util::Name;
use std::fs;
use std::path::{Path, PathBuf};

const BOX: &str = "web-main";

/// A state, then what goes of all skein keeps for the box when it is deleted, when a box is made
/// under its name, and when the server starts.
const REMOVED: &str = "
nothing of it is left | deleted: all | made: all | server start: all
its directory | deleted: - | made: - | server start: -
a placement record alone | deleted: - | made: - | server start: -
a placement that does not parse | deleted: - | made: - | server start: -
a placement in another sandbox | deleted: - | made: - | server start: -
a start under way | deleted: - | made: - | server start: -
a start under way, directory made | deleted: - | made: - | server start: -
an empty directory | deleted: all | made: all | server start: -
a failed first start | deleted: all | made: all | server start: -
its settings | deleted: all | made: all but home/declared/{} | server start: its tokens
its launch spec | deleted: all | made: all but home/launch/{}.json | server start: its tokens
its repo moving away | deleted: all | made: all | server start: -
its repo landing | deleted: all | made: all | server start: -
its repo landed and removed since | deleted: all | made: all | server start: all
the repo list unreadable | deleted: all | made: all | server start: -
no box to be seen | deleted: all | made: all | server start: -
no fleet root, a box placed | deleted: all | made: all | server start: -
the fleet root unreadable | deleted: - | made: - | server start: -
the placements unreadable | deleted: - | made: - | server start: -
";

/// There from the moment a box is asked for, and after a delete that could not remove them: each is
/// a state of its own.
const ASKED_FOR: [&str; 2] = ["home/declared/{}", "home/launch/{}.json"];

const TOKENS: [&str; 2] = ["home/boxes/{}/git-tokens", "home/private/ghbroker/boxes/{}"];

fn put(at: &Path, text: &str) {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(at, text).unwrap();
}

/// The repo list, whatever `text` is.
fn repo_list(home: &Path, text: &str) {
    // state-paths: to write one no `state::repos` would, which it then cannot read
    put(&crate::state::home::repos(home), text);
}

/// The repo list, with `more` in repo `web`'s row.
fn repos(home: &Path, more: serde_json::Value) {
    let mut row = serde_json::json!({ "id": "web", "source": "/nowhere/web.git", "store": "" });
    let fields = row.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    let list = serde_json::json!([row]);
    repo_list(home, &list.to_string());
}

fn place(home: &Path, name: &str, sandbox: &str) {
    let record = serde_json::json!({ "sandbox": sandbox, "ns_pid": 0, "home": "", "tree": "" });
    put(
        &crate::state::places::record(home, name),
        &record.to_string(),
    );
}

/// A start of the box in another process that is running: the one that runs this test.
fn starting(home: &Path) {
    let pid = u64::from(std::os::unix::process::parent_id());
    let (boot, start) = crate::util::process_now(pid).unzip();
    let record = Starting {
        pid: Some(pid),
        boot,
        start,
        ..Default::default()
    };
    assert!(record.runs(), "the start does not read as running");
    put(&crate::state::starts::starting(home, BOX), &record.render());
}

type Arrange = fn(&Path, &Path);

/// Each state, made in a home and a fleet root that has the box `web-other`.
const STATES: &[(&str, Arrange)] = &[
    ("nothing of it is left", |_, _| {}),
    ("its directory", |_, fleet| {
        put(&fleet.join(BOX).join("tree/f"), "")
    }),
    ("a placement record alone", |home, _| {
        place(home, BOX, "skein-fleet")
    }),
    ("a placement that does not parse", |home, _| {
        put(&crate::state::places::record(home, BOX), "{")
    }),
    ("a placement in another sandbox", |home, _| {
        place(home, BOX, "another")
    }),
    ("a start under way", |home, _| starting(home)),
    ("a start under way, directory made", |home, fleet| {
        starting(home);
        fs::create_dir_all(fleet.join(BOX)).unwrap();
    }),
    ("an empty directory", |_, fleet| {
        fs::create_dir_all(fleet.join(BOX)).unwrap()
    }),
    ("a failed first start", |home, _| {
        put(&crate::state::starts::failure(home, BOX), "no")
    }),
    ("its settings", |home, _| {
        put(
            &crate::state::declared::of_box(home, BOX).join("privileged"),
            "1",
        )
    }),
    ("its launch spec", |home, _| {
        // state-paths: that there is one is all that is asked of it
        put(&crate::state::home::launch_spec(home, BOX), "{}")
    }),
    ("its repo moving away", |home, _| {
        let to = serde_json::json!({ "machine": "mac-studio" });
        let moving = serde_json::json!({ "to": to, "at": "2026-12-11T10:00:00Z" });
        repos(home, serde_json::json!({ "moving": moving }));
    }),
    ("its repo landing", |home, _| {
        repo_list(home, "[]");
        put(&crate::state::home::import_receipt(home, "web"), "{}");
    }),
    ("its repo landed and removed since", |home, _| {
        repo_list(home, "[]");
        let receipt = crate::state::home::import_receipt(home, "web");
        put(&receipt, "{\"complete\": true}");
    }),
    ("the repo list unreadable", |home, _| repo_list(home, "[{")),
    ("no box to be seen", |_, fleet| {
        fs::rename(fleet.join("web-other"), fleet.join(".was-other")).unwrap()
    }),
    ("no fleet root, a box placed", |home, fleet| {
        fs::rename(fleet, fleet.with_extension("away")).unwrap();
        place(home, "web-other", "skein-fleet");
    }),
    ("the fleet root unreadable", |_, fleet| {
        fs::rename(fleet, fleet.with_extension("away")).unwrap();
        fs::write(fleet, "").unwrap();
    }),
    ("the placements unreadable", |home, _| {
        put(&crate::state::places::dir(home), "")
    }),
];

type Way = fn(&Name) -> Result<(), String>;

const WAYS: [(&str, Way); 3] = [
    ("deleted", |name| super::forget_departed_box(name).map(drop)),
    ("made", |name| super::disk::begin_new_box(name)),
    ("server start", |_| super::sweep_departed_boxes().map(drop)),
];

/// What `way` removes of a box in the state `arrange` makes: `all`, `-`, `its tokens`, or all but
/// what is named.
fn removed(arrange: Arrange, way: Way) -> String {
    let dir = tempdir();
    let (home, fleet) = (dir.join("home"), dir.join("fleet"));
    let mut env = env_pins();
    env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &fleet);
    repos(&home, serde_json::json!({}));
    put(&fleet.join("web-other/tree/f"), "");
    let grants = crate::state::access::grants_path(&home);
    let grant = serde_json::json!([{ "box": BOX, "repo": "o/x", "granted": "", "expires": "" }]);
    put(&grants, &grant.to_string());
    let talk = crate::state::boxes::projects(&home, BOX).join("talk.jsonl");
    put(&talk, "{}");

    let rows: Vec<(&str, PathBuf)> = belongs::of(Whose::Box)
        .filter(|row| !matches!(row.on_delete, Deleted::By(_) | Deleted::Kept(_)))
        .map(|row| (row.path, belongs::at(&home, &fleet, row, BOX)))
        .collect();
    for (_, at) in rows.iter().filter(|(path, _)| !ASKED_FOR.contains(path)) {
        match at.extension().is_some() || at.ends_with("tracking") {
            true => put(at, "{}"),
            false => put(&at.join("1.json"), "{}"),
        }
    }
    arrange(&home, &fleet);
    let there = |at: &PathBuf| fs::symlink_metadata(at).is_ok();
    let before: Vec<_> = rows.iter().filter(|(_, at)| there(at)).collect();

    let _ = way(&Name::new(BOX).unwrap());
    let mut left: Vec<&str> = (before.iter())
        .filter(|(_, at)| there(at))
        .map(|(path, _)| *path)
        .collect();
    if fs::read_to_string(&grants).unwrap().contains(BOX) {
        left.push("its grants");
    }
    assert!(talk.exists(), "the conversation went");
    match left.len() {
        0 => "all".into(),
        n if n == before.len() + 1 => "-".into(),
        _ if (before.iter()).all(|(path, _)| TOKENS.contains(path) != left.contains(path)) => {
            "its tokens".into()
        }
        _ => format!("all but {}", left.join(" ")),
    }
}

/// **Each way a box goes removes what the table of `state::belongs` says, and nothing unless the box
/// is gone.**
///
/// What would make it fail: a state read as gone that is not, or as here that is; or a row that one
/// of the three ways leaves, the tests' made-up one among them.
#[test]
fn each_way_a_box_goes_removes_what_the_table_says() {
    let _lock = env_lock();
    let row = |(state, arrange): &(&str, Arrange)| {
        let cells = WAYS.map(|(way, act)| format!("{way}: {}", removed(*arrange, act)));
        format!("{state} | {}", cells.join(" | "))
    };
    let found: Vec<String> = STATES.iter().map(row).collect();
    let found = found.join("\n");
    assert_eq!(found, REMOVED.trim(), "\n{found}\n");
}

/// **A box somebody holds is passed over by the server's start, and no box is made under its name**:
/// it may be on its way, with nothing yet to say so.
///
/// What would make it fail: either act not taking `state::locks::box_start`.
#[test]
fn nothing_of_a_held_box_is_removed_and_none_is_made_in_its_place() {
    let _lock = env_lock();
    let dir = tempdir();
    let (home, fleet) = (dir.join("home"), dir.join("fleet"));
    let mut env = env_pins();
    env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &fleet);
    repos(&home, serde_json::json!({}));
    put(&fleet.join("web-other/tree/f"), "");
    let given = crate::state::home::decisions_of(&home, "gitgate", BOX).join("r1.json");
    put(&given, "{}");

    let held = crate::state::locks::take(&crate::state::locks::box_start(&home, BOX)).unwrap();
    let said = super::sweep_departed_boxes().unwrap();
    assert!(
        said.is_empty() && given.exists(),
        "removed while held: {said:?}"
    );
    match super::admit_new_box(BOX, "web") {
        Err(super::Refused::Taken(why)) => {
            assert!(why.contains("being started or deleted"), "{why}")
        }
        other => panic!("a box was made while its name was held: {other:?}"),
    }
    assert!(given.exists(), "the refused create removed something");

    drop(held);
    super::sweep_departed_boxes().unwrap();
    assert!(!given.exists(), "nobody holds it, and what it left stayed");
    super::admit_new_box(BOX, "web").expect("the name is free");
}

/// **The server's start finds a gone box by any one thing it left**, whichever row of the table that
/// is: a delete that failed may leave only one.
///
/// What would make it fail: a row whose directory is not looked in for names.
#[test]
fn at_start_a_gone_box_is_found_by_any_one_thing_it_left() {
    let _lock = env_lock();
    let rows = || belongs::of(Whose::Box).filter(|row| row.on_delete == Deleted::Goes);
    assert!(rows().any(|row| row.path == "home/made-up/{}"));
    for row in rows() {
        let dir = tempdir();
        let (home, fleet) = (dir.join("home"), dir.join("fleet"));
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &fleet);
        repos(&home, serde_json::json!({}));
        put(&fleet.join("web-other/tree/f"), "");
        let [left, others] = [BOX, "web-other"].map(|name| belongs::at(&home, &fleet, row, name));
        put(&left, "{}");
        put(&others, "{}");
        let said = super::sweep_departed_boxes().unwrap();
        assert!(!left.exists() && others.exists(), "{}: {said:?}", row.path);
    }
}
