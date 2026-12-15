//! Is skein's own environment sound? One report the cockpit and `skein doctor` both render, so a
//! misconfiguration is diagnosed in one place rather than guessed at from a failure downstream.
//!
//! ## Layout
//!
//! One file per question, and this one is wiring: every name that resolved as `crate::health::X`
//! before the split still does, through the `pub use` of each file below, at the visibility it
//! had. Tests sit in a `mod tests` beside the code they test; helpers two files share are in
//! `testkit.rs`.

use crate::board::load_views;
use crate::registry::load_registry;
use crate::repos::load_repos;
use crate::runtime::*;
use crate::sbx::{fleet_boxes, fleet_degraded};
use crate::util::*;
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

#[cfg(test)]
mod advice;
mod agent;
mod check;
mod disk;
mod prompts;
mod reach;
mod repair;
mod report;
mod sandbox;
#[cfg(test)]
mod testkit;
mod token;
mod volume;

pub use agent::*;
pub use check::*;
pub use disk::*;
pub use prompts::*;
pub(crate) use reach::*;
pub use repair::*;
pub use report::*;
pub use sandbox::*;
pub use token::*;
