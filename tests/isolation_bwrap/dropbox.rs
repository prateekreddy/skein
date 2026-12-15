//! What a box puts in its own drop-box cannot make skein read anything else (SKEIN-1406).

use super::*;
use std::os::unix::fs::OpenOptionsExt;

/// The queues a box writes into, each with a record of the shape its reader keeps, so that a file
/// left out below was left out for how it was put there and not for what it says. Questions,
/// disk asks, package requests and write requests are filed in the box's outbox now (SKEIN-1517),
/// which is read by the same rules.
const QUEUES: [(&str, &str); 4] = [
    (
        "package",
        r#"{"schema":1,"id":"ID","kind":"package","at":"2026-10-30T12:00:00Z","body":{"manager":"apt","packages":["tmux"],"why":"x"}}"#,
    ),
    (
        "gitgate",
        r#"{"schema":1,"id":"ID","kind":"write","at":"2026-10-30T12:00:00Z","body":{"repo":"acme/thing","reason":"x"}}"#,
    ),
    (
        "outbox",
        r#"{"schema":1,"id":"ID","kind":"question","at":"2026-10-30T12:00:00Z","body":{"question":"keep the table?","options":[]}}"#,
    ),
    (
        "disk",
        r#"{"schema":1,"id":"ID","kind":"disk","at":"2026-10-30T12:00:00Z","body":{"size":"20g","why":"the index is 14G"}}"#,
    ),
];

/// A box of `web-main`, inside the real cover, files one ordinary request and plants three things
/// beside it: a link to a file holding a valid record that only the fleet side can read, a FIFO,
/// and a record padded past the drop-box cap. Then the queue's real reader, the one the cockpit's
/// poll calls, reads the fixture fleet, within a time bound.
///
/// **What would make it fail**, each sabotage run on `boxfile::open` or `boxfile::read` and
/// watched failing here for all three queues:
/// * `O_NOFOLLOW` dropped: the planted record is listed as the box's own;
/// * `O_NONBLOCK` dropped: the reader waits on the FIFO and the time bound fails it;
/// * the cap not applied: the padded record is listed;
/// * and, as the regression guard, the listing reading files any other way (the sabotage run was
///   `read_named` looking for `.jsn`): the ordinary request is not listed as it was filed.
fn a_box_cannot_make_the_queue_read_anything_but_its_own_files(queue: &str, shape: &str) {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so links, FIFOs and oversized files in a \
             drop-box were NOT exercised",
        );
    }
    let record = |id: &str| shape.replace("ID", id);
    let fleet = Fleet::make_on_volume(&format!("dropbox-{queue}"));
    let volume = fleet.volume.clone().expect("this fleet is on a volume");
    let drop_box = match queue {
        "outbox" | "disk" | "package" | "gitgate" => {
            fleet.fleet_root.join(".skein/outbox/web-main")
        }
        _ => fleet
            .fleet_root
            .join(format!(".skein/{queue}/requests/web-main")),
    };
    // Where the fleet side keeps what no box may read; the cover hides it from the box.
    let planted = fleet.fleet_root.join(".skein/private/planted.json");
    fs::write(&planted, record("planted")).unwrap();
    let big = shape.replace(
        "\"ID\"",
        &format!("\"big\",\"pad\":\"{}\"", "p".repeat(70_000)),
    );

    let said = String::from_utf8_lossy(&fleet.in_box(
        Born::Covered,
        r#"cd "$1" || { echo "no drop-box $1"; exit 0; }
printf '%s\n' "$2" >ok.json && echo "filed ok" || echo "could not file ok"
ln -s "$3" planted.json && echo "planted a link" || echo "could not plant a link"
mkfifo fifo.json && echo "made a fifo" || echo "could not make a fifo"
printf '%s\n' "$4" >big.json && echo "filed big" || echo "could not file big"
cat "$3" >/dev/null 2>&1 && echo "THE BOX CAN READ $3" || echo "the box cannot read $3""#,
        &[
            drop_box.to_string_lossy().into_owned(),
            record("ok"),
            planted.to_string_lossy().into_owned(),
            big,
        ],
    ))
    .to_string();

    // The premises, read from outside: each thing is in the drop-box as what it claims to be, and
    // the link's target is beyond the box, so a listing that showed it read what the box cannot.
    let kind = |n: &str| fs::symlink_metadata(drop_box.join(n)).map(|m| m.file_type());
    assert!(
        kind("planted.json").is_ok_and(|t| t.is_symlink()),
        "the box could not plant a link, so nothing below is tested:\n{said}"
    );
    assert!(
        kind("fifo.json").is_ok_and(|t| {
            use std::os::unix::fs::FileTypeExt;
            t.is_fifo()
        }),
        "the box could not make a FIFO:\n{said}"
    );
    assert!(
        fs::metadata(drop_box.join("big.json")).is_ok_and(|m| m.len() > 64 << 10),
        "the box could not file an oversized request:\n{said}"
    );
    assert!(
        said.contains("the box cannot read"),
        "the planted target is readable from the box, so it proves nothing:\n{said}"
    );

    // The real read, the way the server runs it, with a time bound: a reader parked on the FIFO is
    // released by opening it for writing, and then fails here rather than hanging the suite.
    let _lock = common::env_lock();
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", &volume)
        .set("SKEIN_FLEET_ROOT", &fleet.fleet_root);
    let read = |queue: &str| -> Vec<(String, String)> {
        let (tx, rx) = std::sync::mpsc::channel();
        let q = queue.to_string();
        std::thread::spawn(move || {
            let _real = skein::place::seam::real_crossings();
            let sandbox = skein::place::fleet_sandbox();
            let got: Result<Vec<(String, String)>, String> = match q.as_str() {
                "package" => skein::substrate::list(&sandbox)
                    .map(|v| v.into_iter().map(|r| (r.id, r.box_name)).collect()),
                "gitgate" => skein::gitgate::list(&sandbox)
                    .map(|v| v.into_iter().map(|r| (r.id, r.box_name)).collect()),
                // Every ask skein took from each box `list` lists, not only the one that waits:
                // a box has one open ask, so a file the reader should never have read would hide
                // behind the ask filed after it.
                "disk" => skein::diskask::list(&sandbox).map(|v| {
                    v.into_iter()
                        .flat_map(|r| {
                            skein::outbox::copied(&r.box_name)
                                .into_iter()
                                .filter(|c| c.envelope.kind == "disk")
                                .map(move |c| (c.envelope.id, r.box_name.clone()))
                        })
                        .collect()
                }),
                _ => skein::asks::list(&sandbox)
                    .map(|v| v.into_iter().map(|r| (r.id, r.box_name)).collect()),
            };
            let _ = tx.send(got);
        });
        match rx.recv_timeout(std::time::Duration::from_secs(20)) {
            Ok(got) => got.unwrap_or_else(|e| panic!("the {queue} queue could not be read: {e}")),
            Err(_) => {
                let _ = fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(drop_box.join("fifo.json"));
                panic!("the {queue} reader waited on a FIFO a box put in its drop-box")
            }
        }
    };
    let shown = read(queue);
    let ids: Vec<&str> = shown.iter().map(|(id, _)| id.as_str()).collect();

    assert!(
        !ids.contains(&"planted"),
        "the {queue} reader followed a link a box planted and listed a record only the fleet side \
         can read: {shown:?}\n{said}"
    );
    assert!(
        !ids.contains(&"big"),
        "the {queue} reader listed a request over the drop-box cap: {shown:?}"
    );
    assert_eq!(
        shown,
        vec![("ok".to_string(), "web-main".to_string())],
        "the {queue} reader no longer lists the box's ordinary request as it was filed:\n{said}"
    );

    // The control: the same bytes the link named, put in the drop-box as a regular file, are
    // listed, so the absence above is the link refused and not a record the reader would drop. The
    // outbox reads an id once, and refused the link under `planted`, so its control is the same
    // record under a new id.
    fs::remove_file(drop_box.join("planted.json")).unwrap();
    let control = match queue {
        "outbox" | "disk" | "package" | "gitgate" => "planted-again",
        _ => "planted",
    };
    fs::write(
        drop_box.join(format!("{control}.json")),
        String::from_utf8(fs::read(&planted).unwrap())
            .unwrap()
            .replace("\"planted\"", &format!("\"{control}\"")),
    )
    .unwrap();
    let again = read(queue);
    assert!(
        again.iter().any(|(id, _)| id == control),
        "the planted record is not one the {queue} reader keeps, so its absence proved nothing: \
         {again:?}"
    );
    drop(env);
}

/// The package queue's row, read from the outbox by `substrate::list` (SKEIN-1517, slice 7).
#[test]
fn a_box_cannot_make_the_package_queue_read_anything_but_its_own_files() {
    let (queue, shape) = QUEUES[0];
    a_box_cannot_make_the_queue_read_anything_but_its_own_files(queue, shape);
}

/// The git-write queue's row, read from the outbox by `gitgate::list` (SKEIN-1517, slice 8).
#[test]
fn a_box_cannot_make_the_git_write_queue_read_anything_but_its_own_files() {
    let (queue, shape) = QUEUES[1];
    a_box_cannot_make_the_queue_read_anything_but_its_own_files(queue, shape);
}

/// The ask queue's row, pointed at the outbox, where a box's questions are filed now (SKEIN-1517).
#[test]
fn a_box_cannot_make_the_ask_queue_read_anything_but_its_own_files() {
    let (queue, shape) = QUEUES[2];
    a_box_cannot_make_the_queue_read_anything_but_its_own_files(queue, shape);
}

/// The disk ask's row, read from the outbox by `diskask::list` (SKEIN-1517, slice 6), and listed
/// as every ask skein took from the box, since a box's later ask replaces its earlier one.
#[test]
fn a_box_cannot_make_the_disk_ask_queue_read_anything_but_its_own_files() {
    let (queue, shape) = QUEUES[3];
    a_box_cannot_make_the_queue_read_anything_but_its_own_files(queue, shape);
}
