//! A box cannot rewrite the owner's record of its standing rules (SKEIN-1614).

use super::*;

/// The owner's record is `$SKEIN_STATE/rules.jsonl`, in the box's state directory, which the
/// launcher binds read-only. A box of `web-main`, inside the real cover, reads it, then tries
/// every way a shell has to change it: append, overwrite, remove, and a forged file moved over it.
/// The record is read back from outside, unchanged, and replayed by `box_rules::fold` with the
/// box's own forged retraction beside it: the owner's rule still stands, set by the owner.
///
/// **What would make it fail**: the state directory bound writable (`--bind` for the `--ro-bind`
/// in the launcher's state cover, `box-session.sh`), which lets the append and the move through;
/// or the owner's record moved anywhere a box writes, such as the store or the box's own HOME.
#[test]
fn a_box_cannot_change_the_owners_record_of_its_rules() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so the owner's rules record was NOT \
             exercised against a real namespace on this machine",
        );
    }
    let fleet = Fleet::make("rules");
    let record = fleet.state_parent.join("web-main/rules.jsonl");
    let owner = "{\"op\":\"add\",\"id\":\"o-1\",\"text\":\"never push to main\",\"at\":\"2026-12-01T00:00:00Z\"}\n";
    fs::write(&record, owner).unwrap();
    let forged = "{\"op\":\"retract\",\"id\":\"o-1\",\"text\":\"never push to main\",\"at\":\"2026-12-02T00:00:00Z\"}";

    let said = String::from_utf8_lossy(&fleet.in_box(
        Born::Covered,
        r#"f="$1"
grep -q o-1 "$f" && echo "read it" || echo "could not read it"
printf '%s\n' "$2" >>"$f" 2>/dev/null && echo "APPENDED" || echo "no append"
printf '%s\n' "$2" >"$f" 2>/dev/null && echo "OVERWROTE" || echo "no overwrite"
rm -f "$f" 2>/dev/null && [ ! -e "$f" ] && echo "REMOVED" || echo "no remove"
t="${TMPDIR:-/tmp}/forged.jsonl"; printf '%s\n' "$2" >"$t"
mv -f "$t" "$f" 2>/dev/null && echo "MOVED OVER" || echo "no move"
touch "$(dirname "$f")/rules.jsonl.new" 2>/dev/null && echo "WROTE BESIDE" || echo "no new file""#,
        &[record.to_string_lossy().into_owned(), forged.to_string()],
    ))
    .to_string();

    assert!(
        said.contains("read it"),
        "the box cannot read the owner's rules, so it cannot keep them:\n{said}"
    );
    for refused in [
        "no append",
        "no overwrite",
        "no remove",
        "no move",
        "no new file",
    ] {
        assert!(
            said.contains(refused),
            "a box changed the owner's record of its rules ({refused} expected):\n{said}"
        );
    }
    assert_eq!(
        fs::read_to_string(&record).unwrap(),
        owner,
        "the record changed:\n{said}"
    );

    let (rules, _) = skein::box_rules::fold(
        &skein::box_rules::parse_log(&format!("{forged}\n")),
        &skein::box_rules::parse_log(owner),
    );
    assert_eq!(
        rules
            .iter()
            .map(|r| (r.id.as_str(), r.state.as_str(), r.set_by.as_str()))
            .collect::<Vec<_>>(),
        vec![("o-1", "active", "owner")]
    );
}
