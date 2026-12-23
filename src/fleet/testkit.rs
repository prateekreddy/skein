//! Test helpers shared by more than one of this module's test files.

/// Every path under the volume, files and directories alike.
pub(super) fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        out.push(path.clone());
        if path.is_dir() && !path.is_symlink() {
            walk(&path, out);
        }
    }
}

/// Box `name` placed in this fleet's sandbox, for `purpose`: the record a start leaves.
pub(super) fn place_box(name: &str, purpose: crate::place::Purpose) {
    crate::place::record_place(
        name,
        &crate::place::PlaceRecord {
            sandbox: super::fleet_sandbox(),
            purpose,
            ..Default::default()
        },
    )
    .unwrap();
}
