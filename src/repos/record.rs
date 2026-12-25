//! What one managed repo is: the `Repo` record, which `state::repos` keeps with the one read and
//! the one write of `repos.json`.

pub use crate::state::repos::{Arrival, Move, MoveEnded, MoveTo, Repo, Stage};
