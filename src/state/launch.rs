//! A box's launch spec, `launch/<name>.json` under the home: the branch it was started on and the
//! agent it runs, written by skein alone when the box is made (SKEIN-1954). Its type, and the one
//! read and the one write of the file; what reads each field is `repos`' `launch_spec_branch` and
//! `launch_spec_agent`.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// What a launch spec holds. Empty fields are what a box made on its repo's base branch, or with no
/// agent named, was written with, and read the same as absent ones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchSpec {
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub agent: String,
}

/// Box `name`'s launch spec, or `None` for a name that is not a box's, a file not there, or one
/// that does not parse.
pub fn read(home: &Path, name: &str) -> Option<LaunchSpec> {
    if !crate::util::valid_name(name) {
        return None;
    }
    let text = std::fs::read_to_string(super::home::launch_spec(home, name)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write box `name`'s launch spec whole, pretty and atomically, making `launch/` if it is not
/// there. Refuses a name that is not a box's, in `util::box_name_refusal`'s words.
pub fn write(home: &Path, name: &str, spec: &LaunchSpec) -> Result<(), String> {
    if !crate::util::valid_name(name) {
        return Err(crate::util::box_name_refusal(name));
    }
    let path = super::home::launch_spec(home, name);
    let dir = path.parent().expect("a launch spec has a directory");
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let bytes = serde_json::to_vec_pretty(spec).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&path, dir, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A launch spec reads back as written, and a name that is not a box's is neither read nor
    /// written.** The board's branch, the kit's checkout and a box's runtime all come from these
    /// two fields.
    ///
    /// What would make it fail: `write` dropping a field or writing where `read` does not look, or a
    /// name with a separator reaching the path.
    #[test]
    fn a_launch_spec_reads_back_as_written_and_only_for_a_box_name() {
        let home = crate::testutil::tempdir();
        assert_eq!(read(&home, "web-main"), None);
        let spec = LaunchSpec {
            branch: "feat/x".into(),
            agent: "claude".into(),
        };
        write(&home, "web-main", &spec).unwrap();
        assert_eq!(read(&home, "web-main"), Some(spec.clone()));
        assert!(write(&home, "../web", &spec).is_err());
        assert_eq!(read(&home, "../web"), None);
        std::fs::write(super::super::home::launch_spec(&home, "web-main"), "{}").unwrap();
        assert_eq!(
            read(&home, "web-main"),
            Some(LaunchSpec::default()),
            "a spec with neither field is a box made on the base with no agent named"
        );
    }
}
