//! The repos skein manages (`~/.skein/repos.json`) and everything derived from one.
//!
//! skein is not single-repo: each box is `<repo-id>-<branch>` and maps back to its repo by
//! id-prefix, longest id winning. This is skein's OWN registration of a repo, and it is what makes
//! "add a repo URL and go" work without the repo shipping anything for skein.
//!
//! ## Layout
//!
//! One file per question, and this one is wiring: every name that resolved as `crate::repos::X`
//! before the split still does, through the `pub use` of each file below, at the visibility it
//! had. Tests sit in a `mod tests` beside the code they test; helpers two files share are in
//! `testkit.rs`.

use crate::config::*;
use crate::kit::ensure_store;
use crate::registry::registry_entry_for_box;
use crate::runtime::*;
use crate::sbx::git_branch_for;
use crate::sbx::lookup_dir;
use crate::tracking::{load_connections, plane_project_id};
use crate::util::valid_name;
use crate::util::*;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

mod add;
mod backwards;
mod boxes;
mod fleetgit;
mod held;
mod kinds;
mod list;
mod local;
mod mirror;
mod moved;
mod record;
mod source;
mod staging;
#[cfg(test)]
mod testkit;
pub mod visiting;

pub use add::*;
pub use backwards::*;
pub use boxes::*;
use fleetgit::*;
use held::*;
pub(crate) use held::{boxes_with_conversations, whose_files};
pub use kinds::*;
pub use list::*;
pub use local::*;
pub use mirror::*;
pub use moved::*;
pub use record::*;
pub use source::*;
pub use staging::*;
