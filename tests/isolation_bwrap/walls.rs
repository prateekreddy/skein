//! What a covered box is told when it runs into the cover: the errors the kernel gives, which are
//! the ones the plugin's wall line keys on (SKEIN-1620).

use super::*;

/// The error phrases `src/plugin/hooks/walls.ts` adds its line for, read from its `WALL_ERRORS`.
fn wall_errors() -> Vec<String> {
    let walls = include_str!("../../src/plugin/hooks/walls.ts");
    let line = walls
        .lines()
        .find(|l| l.starts_with("export const WALL_ERRORS"))
        .expect("walls.ts declares no WALL_ERRORS");
    line.split('\'')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// **Each wall a covered box meets as a path fails with an error the wall line recognises, on a
/// line that names the path** (SKEIN-1620).
///
/// The wall line is added by the plugin from the failed tool's text, and only when one of its
/// errors and one of skein's paths share a line. So the line is worth only as much as the guess
/// about what the kernel says inside a box, and this is where that guess is checked: a write into
/// `.skein`, a read of another box's checkout, and a read of another box's state, each run inside
/// the namespace the launcher builds, with their stderr read back.
///
/// The workshop box, which the cover exempts, reads the same neighbour's checkout, so the error
/// the ordinary box gets is the cover's and not the fixture's.
///
/// What would make it fail: `walls.ts` matching a phrase the kernel does not use (the box would get
/// a bare error and no line), a cover that answers another way (a read-only tmpfs over the boxes
/// gives "Read-only file system" for a read, which nothing here expects), or a cover gone.
#[test]
fn a_covered_box_meets_each_wall_with_an_error_the_wall_line_recognises() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so the errors a box meets at the cover \
             were NOT read",
        );
    }
    let fleet = Fleet::make("walls");
    let errors = wall_errors();
    assert!(
        !errors.is_empty(),
        "no error phrase was read out of walls.ts's WALL_ERRORS"
    );
    let skein_file = fleet.fleet_root.join(".skein/wall-probe");
    let other_checkout = fleet.fleet_root.join("other-main/tree");
    let other_state = fleet.state_parent.join("other-main/conversation.jsonl");
    let probe = r#"
printf 'skein %s\n' "$(touch "$1" 2>&1 >/dev/null)"
printf 'checkout %s\n' "$(ls "$2" 2>&1 >/dev/null)"
printf 'state %s\n' "$(cat "$3" 2>&1 >/dev/null)"
"#;
    let args = [&skein_file, &other_checkout, &other_state]
        .map(|p| p.to_string_lossy().into_owned())
        .to_vec();
    let said = String::from_utf8_lossy(&fleet.in_box(Born::Covered, probe, &args)).to_string();
    let field = |key: &str| {
        said.lines()
            .find_map(|l| l.strip_prefix(&format!("{key} ")))
            .unwrap_or("")
            .to_string()
    };

    for (key, path, kernel) in [
        ("skein", &skein_file, "Read-only file system"),
        ("checkout", &other_checkout, "No such file or directory"),
        ("state", &other_state, "No such file or directory"),
    ] {
        let line = field(key);
        assert!(
            line.contains(kernel),
            "a covered box meeting the {key} wall was not told {kernel:?}:\n{said}"
        );
        assert!(
            errors.iter().any(|e| line.contains(e.as_str())),
            "the {key} wall's error is not one walls.ts adds its line for ({errors:?}), so the \
             box reads a bare error:\n{said}"
        );
        assert!(
            line.contains(path.to_string_lossy().as_ref()),
            "the {key} wall's error does not name the path, so walls.ts cannot tell which wall \
             it is:\n{said}"
        );
    }
    assert!(
        !skein_file.exists(),
        "the covered box wrote into .skein, so the error above is not the wall's"
    );

    let workshop = String::from_utf8_lossy(&fleet.in_box(Born::Workshop, probe, &args)).to_string();
    assert!(
        workshop.lines().any(|l| l == "checkout "),
        "the workshop box cannot list the neighbour's checkout either, so the cover is not what \
         refused the ordinary box:\n{workshop}"
    );
}
