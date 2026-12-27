//! Which repository each GitHub name skein uses is, by GitHub's own number for it, and the names a
//! repository had before: `private/github-names.json`.
//!
//! A name is a label GitHub's owners change, and one given up can be taken by another repository.
//! The number is GitHub's and never changes, so what skein holds under a name follows the number
//! (`gitgate::names`). Everything here is asked of GitHub again when the file is gone.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every key is a name in lower case, as GitHub's names are one whatever their case.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Names {
    /// The number of the repository at each name in use.
    #[serde(default)]
    pub ids: BTreeMap<String, u64>,
    /// The names a repository in use had before.
    #[serde(default)]
    pub former: BTreeMap<String, Former>,
    /// The names in use that GitHub says are another repository's now, the one they were being out
    /// of sight. No token is given for one.
    #[serde(default)]
    pub taken: BTreeMap<String, u64>,
}

/// A name a repository had before.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Former {
    pub id: u64,
    /// What it is called now, as GitHub spells it.
    pub now: String,
    /// Another repository has the name now, so the name no longer means this one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reused: bool,
    /// Everything skein held under it is under [`Former::now`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub carried: bool,
}

pub fn path(home: &Path) -> PathBuf {
    super::home::private(home).join("github-names.json")
}

/// The names on record. A file that cannot be read is none: each is asked of GitHub again.
pub fn read(home: &Path) -> Names {
    crate::util::read_json_or_why::<Names>(&path(home))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Change the names on record. The caller has made `private/`, which only its owner may read.
pub fn update<R>(home: &Path, f: impl FnOnce(&mut Names) -> R) -> Result<R, String> {
    super::locks::update_json_lossy(&path(home), |names: &mut Names| Ok(f(names)))
}

impl Names {
    /// The name the repository called `slug` has now: `slug`, unless it is a name it had before
    /// that no other repository has taken.
    pub fn present(&self, slug: &str) -> String {
        match self.former.get(&slug.to_ascii_lowercase()) {
            Some(before) if !before.reused => before.now.clone(),
            _ => slug.to_string(),
        }
    }

    /// The names that still lead to the repository called `slug` now.
    pub fn before(&self, slug: &str) -> Vec<String> {
        let leads = |f: &Former| !f.reused && f.now.eq_ignore_ascii_case(slug);
        self.former
            .iter()
            .filter(|(_, f)| leads(f))
            .map(|(was, _)| was.clone())
            .collect()
    }
}
