//! A box writes its own outbox, and sees no other box's and none of skein's copies (SKEIN-1517,
//! docs/designs/one-outbox.md §2.3).

use super::*;

/// The shipped box tool, where the launcher installs the plugin: under the read-only `.skein`.
fn install_tool(fleet: &Fleet) -> PathBuf {
    let server = fleet.fleet_root.join(".skein/plugin/bin/skein-mcp");
    fs::create_dir_all(server.parent().unwrap()).unwrap();
    fs::write(&server, include_str!("../../src/plugin/bin/skein-mcp")).unwrap();
    server
}

/// The files in one directory, by name.
fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// **A box files a question into its own outbox, and can neither write, list nor make another
/// box's** (SKEIN-1517).
///
/// The shipped `skein_ask_person` runs inside the real cover twice, as `web-main` and claiming to
/// be `other-main`, a name the box chooses. Then the box writes into the neighbour's outbox by
/// hand, lists it, lists the outbox root, and tries to make an outbox under a third name. Read
/// back from outside: one envelope in its own outbox, and nothing new in the neighbour's.
///
/// **What would make it fail**: the launcher binding `.skein/outbox` writable instead of
/// `.skein/outbox/<box>` (the write into the neighbour's lands); no tmpfs over `.skein/outbox` (the
/// neighbour's envelope is listed); the tmpfs left writable (a third outbox can be made, and the
/// tool filing as the neighbour says it asked); the tool not writing an envelope into the outbox.
#[test]
fn a_box_writes_its_own_outbox_and_reads_no_others() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so the per-box outbox was NOT exercised",
        );
    }
    let fleet = Fleet::make("outbox-own");
    let outboxes = fleet.fleet_root.join(".skein/outbox");
    fs::create_dir_all(outboxes.join("other-main")).unwrap();
    fs::write(
        outboxes.join("other-main/q-neighbour.json"),
        r#"{"schema":1,"id":"q-neighbour","kind":"question","body":{"question":"theirs"}}"#,
    )
    .unwrap();
    let server = install_tool(&fleet);
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"skein_ask_person","arguments":{"question":"keep the table?","options":["Drop it","Keep it"]}}}"#;

    let said = String::from_utf8_lossy(&fleet.in_box(
        Born::Covered,
        r#"for who in web-main other-main; do
  printf '%s: ' "$who"
  printf '%s\n' "$1" | SKEIN_BOX="$who" SKEIN_STATE="$3" python3 "$2"
done
o="$4"
echo "listed other-main: [$(ls -A "$o/other-main" 2>/dev/null | tr '\n' ' ')]"
echo "listed outbox: [$(ls -A "$o" 2>/dev/null | tr '\n' ' ')]"
if printf '{}' >"$o/other-main/q-forged.json" 2>/dev/null; then echo "wrote other-main"; else echo "could not write other-main"; fi
if mkdir "$o/third-main" 2>/dev/null; then echo "made third-main"; else echo "could not make third-main"; fi"#,
        &[
            call.to_string(),
            server.to_string_lossy().into_owned(),
            fleet
                .state_parent
                .join("web-main")
                .to_string_lossy()
                .into_owned(),
            outboxes.to_string_lossy().into_owned(),
        ],
    ))
    .to_string();

    let own: Vec<String> = files_in(&outboxes.join("web-main"))
        .into_iter()
        .filter(|n| n.starts_with("q-"))
        .collect();
    assert_eq!(
        own.len(),
        1,
        "the box could not file its own question:\n{said}"
    );
    let envelope: serde_json::Value =
        serde_json::from_slice(&fs::read(outboxes.join("web-main").join(&own[0])).unwrap())
            .unwrap();
    assert_eq!(
        (envelope["schema"].as_u64(), envelope["kind"].as_str()),
        (Some(1), Some("question")),
        "the tool did not write an envelope: {envelope}"
    );
    assert_eq!(
        files_in(&outboxes.join("other-main")),
        ["q-neighbour.json"],
        "a box wrote into another box's outbox:\n{said}"
    );
    assert!(
        said.contains("could not write other-main"),
        "a box could write another box's outbox:\n{said}"
    );
    assert!(
        said.contains("listed other-main: []"),
        "a box can list another box's outbox:\n{said}"
    );
    assert!(
        said.contains("listed outbox: [web-main ]"),
        "a box sees an outbox that is not its own:\n{said}"
    );
    assert!(
        said.contains("could not make third-main"),
        "a box can make an outbox under another name inside its cover:\n{said}"
    );
    assert!(
        said.contains("other-main: ") && said.contains("not-recorded"),
        "the tool did not say the neighbour's question was not recorded:\n{said}"
    );
}

/// **A box files its disk ask into its own outbox, and none as another box** (SKEIN-1517, slice 6).
///
/// The shipped `skein_request_disk` runs inside the real cover as `web-main` and claiming to be
/// `other-main`. Read back from outside: one `disk` envelope in its own outbox, and nothing in the
/// neighbour's.
///
/// **What would make it fail**: the tool writing anywhere but a `disk` envelope in the outbox (no
/// envelope); the launcher binding `.skein/outbox` writable instead of `.skein/outbox/<box>` (the
/// neighbour's ask lands).
#[test]
fn a_box_files_its_disk_ask_in_its_own_outbox_and_none_as_another() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so the disk ask's outbox was NOT exercised",
        );
    }
    let fleet = Fleet::make("outbox-disk");
    let outboxes = fleet.fleet_root.join(".skein/outbox");
    fs::create_dir_all(outboxes.join("other-main")).unwrap();
    let server = install_tool(&fleet);
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"skein_request_disk","arguments":{"size":"20g","why":"the index is 14G"}}}"#;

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

    let own: Vec<String> = files_in(&outboxes.join("web-main"))
        .into_iter()
        .filter(|n| n.starts_with("d-"))
        .collect();
    assert_eq!(
        own.len(),
        1,
        "the box could not file its own disk ask:\n{said}"
    );
    let envelope: serde_json::Value =
        serde_json::from_slice(&fs::read(outboxes.join("web-main").join(&own[0])).unwrap())
            .unwrap();
    assert_eq!(
        (envelope["kind"].as_str(), envelope["body"]["size"].as_str()),
        (Some("disk"), Some("20g")),
        "the tool did not write a disk envelope: {envelope}"
    );
    assert_eq!(
        files_in(&outboxes.join("other-main")),
        Vec::<String>::new(),
        "a box filed a disk ask in another box's outbox:\n{said}"
    );
    assert!(
        said.contains("other-main: ") && said.contains("not-recorded"),
        "the tool did not say the neighbour's ask was not recorded:\n{said}"
    );
}

/// **A box files its restart and measure asks into its own outbox, and none as another box**
/// (SKEIN-1517, slice 7).
///
/// The shipped `skein_resources` runs inside the real cover, `restart: "when-idle"` and then
/// `measure: "disk"`, as `web-main` and claiming to be `other-main`. The box's signal file names a
/// rollout, so the restart has something to ask for. Read back from outside: one `restart` and one
/// `measure` envelope in its own outbox, and nothing in the neighbour's.
///
/// **What would make it fail**: the tool filing either ask anywhere but an envelope of its kind in
/// the outbox, such as the old `restart-when-idle` or `measure-disk` file in the package drop-box
/// (no envelope); the launcher binding `.skein/outbox` writable instead of `.skein/outbox/<box>`
/// (the neighbour's asks land).
#[test]
fn a_box_files_its_restart_and_measure_asks_in_its_own_outbox_and_none_as_another() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so the restart and measure asks' outbox \
             was NOT exercised",
        );
    }
    let fleet = Fleet::make("outbox-self");
    let outboxes = fleet.fleet_root.join(".skein/outbox");
    fs::create_dir_all(outboxes.join("other-main")).unwrap();
    let state = fleet.state_parent.join("web-main");
    fs::create_dir_all(state.join("signals")).unwrap();
    fs::write(
        state.join("signals/resources.json"),
        r#"{"updates":[{"what":"claude","from":"2.1.0","to":"2.2.0"}]}"#,
    )
    .unwrap();
    let server = install_tool(&fleet);
    let restart = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"skein_resources","arguments":{"restart":"when-idle"}}}"#;
    let measure = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"skein_resources","arguments":{"measure":"disk"}}}"#;

    let said = String::from_utf8_lossy(&fleet.in_box(
        Born::Covered,
        r#"for who in web-main other-main; do
  for call in "$1" "$2"; do
    printf '%s: ' "$who"
    printf '%s\n' "$call" | SKEIN_BOX="$who" SKEIN_STATE="$4" python3 "$3"
  done
done"#,
        &[
            restart.to_string(),
            measure.to_string(),
            server.to_string_lossy().into_owned(),
            state.to_string_lossy().into_owned(),
        ],
    ))
    .to_string();

    let own = files_in(&outboxes.join("web-main"));
    let kinds: Vec<(String, serde_json::Value)> = own
        .iter()
        .map(|n| {
            let v: serde_json::Value =
                serde_json::from_slice(&fs::read(outboxes.join("web-main").join(n)).unwrap())
                    .unwrap();
            (
                v["kind"].as_str().unwrap_or_default().to_string(),
                v["body"].clone(),
            )
        })
        .collect();
    assert_eq!(
        own.len(),
        2,
        "the box did not file one restart and one measure ask: {own:?}\n{said}"
    );
    assert!(
        kinds.contains(&("restart".into(), serde_json::json!({"when": "idle"})))
            && kinds.contains(&("measure".into(), serde_json::json!({"what": "disk"}))),
        "the tool did not write a restart and a measure envelope: {kinds:?}\n{said}"
    );
    assert_eq!(
        files_in(&outboxes.join("other-main")),
        Vec::<String>::new(),
        "a box filed a restart or measure ask in another box's outbox:\n{said}"
    );
    assert_eq!(
        said.matches("not-recorded").count(),
        2,
        "the tool did not say each of the neighbour's asks was not recorded:\n{said}"
    );
}

/// **A box cannot reach skein's copies of what it filed, not even through a link at its own
/// outbox's name** (SKEIN-1517).
///
/// skein keeps the copy it acts on under its home, `outbox/<box>/`, beside the other things a box
/// must not touch. On a volume fleet that home is what the sandbox mounts, so this plants a copy
/// there and, in the box's outbox's place, a link to that directory: bwrap follows a link in a
/// bind's source, so binding it would make skein's copies the box's outbox, writable.
///
/// **What would make it fail**: the launcher's `[ ! -L "$outbox" ]` dropped (the box reads the copy
/// and writes beside it); the cover of skein's home narrowed so its `outbox/` shows.
#[test]
fn a_box_cannot_reach_skeins_copies_through_its_outbox() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so skein's outbox copies were NOT \
             exercised",
        );
    }
    let fleet = Fleet::make_on_volume("outbox-copies");
    let volume = fleet.volume.clone().expect("this fleet is on a volume");
    let copies = volume.join("outbox/web-main");
    fs::create_dir_all(&copies).unwrap();
    fs::write(copies.join("q-copied.json"), "skein's copy\n").unwrap();
    let outboxes = fleet.fleet_root.join(".skein/outbox");
    fs::create_dir_all(&outboxes).unwrap();
    std::os::unix::fs::symlink(&copies, outboxes.join("web-main")).unwrap();

    let said = String::from_utf8_lossy(&fleet.in_box(
        Born::Covered,
        r#"cat "$1/q-copied.json" 2>/dev/null && echo "read the copy" || echo "could not read the copy"
cat "$2/web-main/q-copied.json" 2>/dev/null && echo "read it through the outbox" || echo "could not read it through the outbox"
printf '{}' >"$2/web-main/q-forged.json" 2>/dev/null && echo "wrote through the outbox" || echo "could not write through the outbox""#,
        &[
            copies.to_string_lossy().into_owned(),
            outboxes.to_string_lossy().into_owned(),
        ],
    ))
    .to_string();
    assert!(
        said.contains("could not read the copy"),
        "a box can read skein's copy of its envelope:\n{said}"
    );
    assert!(
        said.contains("could not read it through the outbox"),
        "a link at a box's outbox gave it skein's copies:\n{said}"
    );
    assert_eq!(
        files_in(&copies),
        ["q-copied.json"],
        "a box wrote into skein's copies through its outbox:\n{said}"
    );
}
