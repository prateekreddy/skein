//! Which build of skein itself is serving, and why: what `release-state` records happened (a new
//! build that never answered, a person's roll back, a doorway put back), the build actually
//! answering and the two release links, and the one line the Update pane is shown, derived from
//! those.
//!
//! **The record is an event log of one entry, not the state.** The doorway writes it when a new
//! build never answers, a person's Roll back writes it, and `bootstrap.sh` writes it when it puts
//! the old doorway back; an install removes it. Nothing removes it when what it says stops being
//! true. A `stopped` record outlives the doorway's retry when the new build answers on the next
//! reload (`start_with_fallback` in `src/server-doorway.py` marks it answered and writes nothing),
//! and the pane read the word and withheld Roll back from a fleet that was serving; and a record's
//! `serving` names whatever its writer believed would serve, which the pane read back as what
//! serves. So what the
//! record keeps that nothing else does is the event: which build failed, the doorway's words for
//! why, and that the roll was a person's. Which build serves, and which one a roll would start, are
//! read where they live: the running binary's stamp and the `current` and `previous` links.
//! [`derive`] shows an event only while those agree with it.

use serde::Serialize;

/// One release a link names: its directory's name and the build it says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    pub name: String,
    pub build: String,
}

/// What the record says happened. Each field is the line of the same name in `release-state`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    /// `rolled-back` (the doorway fell back), `stopped` (neither build answered),
    /// `rolled-back-by-person`, or `doorway-restored`.
    pub state: String,
    /// The release that never answered, the build it says it is, and why, in the doorway's words.
    pub failed: String,
    pub failed_build: String,
    pub failed_why: String,
    /// With `stopped`: why the release before it did not answer either.
    pub previous_why: String,
    /// When it was written, in seconds since the epoch.
    pub at: u64,
}

/// What skein finds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    /// The stamp of the binary answering: `health::BUILD_REVISION` of this process.
    pub running: String,
    /// The release `current` names, which the doorway starts.
    pub current: Option<Linked>,
    /// The release `previous` names, which a roll would start.
    pub previous: Option<Linked>,
}

/// What the Update pane is shown, in the shape it has read since SKEIN-1869 (`cockpit/src/update.mjs`,
/// `updFellBack`, `updRolledBack`, `updDoorwayRestored`). `serving` and `previous` are the links as
/// they are now, never the record's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Shown {
    pub state: String,
    pub failed: String,
    pub failed_build: String,
    pub failed_why: String,
    pub serving: String,
    pub serving_build: String,
    pub previous: String,
    pub previous_build: String,
    pub previous_why: String,
    pub at: u64,
}

/// The one line for skein's own release, or `None` when the record says nothing that is still
/// true of what serves.
///
/// Every event needs the build answering to be the one `current` names: a binary that is not the
/// current release (a server started from somewhere else) is not what the record is about. Then:
///
/// - `rolled-back`: in force while `current` is not the build that failed;
/// - `rolled-back-by-person`: in force while there is a `previous` to roll forward to;
/// - `doorway-restored`: in force while the build serves; only the next install changes it;
/// - `stopped`, or a word this build does not know: never, since a server is answering.
pub fn derive(declared: &Declared, observed: &Observed) -> Option<Shown> {
    let current = observed
        .current
        .as_ref()
        .filter(|c| c.build == observed.running)?;
    let in_force = match declared.state.as_str() {
        "rolled-back" => current.name != declared.failed,
        "rolled-back-by-person" => observed
            .previous
            .as_ref()
            .is_some_and(|p| p.name != current.name),
        "doorway-restored" => true,
        _ => false,
    };
    if !in_force {
        return None;
    }
    let previous = observed
        .previous
        .as_ref()
        .filter(|_| declared.state == "rolled-back-by-person");
    Some(Shown {
        state: declared.state.clone(),
        failed: declared.failed.clone(),
        failed_build: declared.failed_build.clone(),
        failed_why: declared.failed_why.clone(),
        serving: current.name.clone(),
        serving_build: current.build.clone(),
        previous: previous.map(|p| p.name.clone()).unwrap_or_default(),
        previous_build: previous.map(|p| p.build.clone()).unwrap_or_default(),
        previous_why: String::new(),
        at: declared.at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linked(name: &str) -> Option<Linked> {
        Some(Linked {
            name: name.into(),
            build: format!("{name}-build"),
        })
    }

    fn seen(running: &str, current: &str, previous: &str) -> Observed {
        Observed {
            running: format!("{running}-build"),
            current: linked(current),
            previous: linked(previous),
        }
    }

    fn said(state: &str, failed: &str) -> Declared {
        Declared {
            state: state.into(),
            failed: failed.into(),
            failed_build: format!("{failed}-build"),
            failed_why: "it exited with status 1 before answering".into(),
            ..Default::default()
        }
    }

    /// Each event is shown only while the build answering and the links bear it out, and what
    /// serves is always read from them.
    ///
    /// What would make it fail: [`derive`] showing the record's word without the observed facts
    /// (a `stopped` record over a fleet that serves, a fall-back whose failed build answers now, a
    /// record about a build that is not the one answering), or naming what serves from anything
    /// but the `current` link.
    #[test]
    fn a_release_event_is_shown_only_while_what_serves_bears_it_out() {
        let fell = said("rolled-back", "new");
        let shown = derive(&fell, &seen("old", "old", "new")).expect("the fall-back stands");
        assert_eq!(
            (shown.serving.as_str(), shown.serving_build.as_str()),
            ("old", "old-build")
        );
        assert_eq!(shown.failed_why, fell.failed_why);
        assert_eq!(
            derive(&fell, &seen("new", "new", "old")),
            None,
            "the build that failed is serving"
        );
        assert_eq!(
            derive(&fell, &seen("other", "old", "new")),
            None,
            "the build answering is not the current release"
        );
        assert_eq!(
            derive(&said("stopped", "new"), &seen("new", "new", "old")),
            None,
            "a server answers, so the doorway is not stopped"
        );

        let person = said("rolled-back-by-person", "");
        let shown = derive(&person, &seen("old", "old", "new")).expect("the roll back stands");
        assert_eq!(
            (shown.serving.as_str(), shown.previous.as_str()),
            ("old", "new")
        );
        let mut alone = seen("old", "old", "");
        alone.previous = None;
        assert_eq!(derive(&person, &alone), None, "nothing to roll forward to");

        let restored = said("doorway-restored", "");
        assert_eq!(
            derive(&restored, &seen("new", "new", "old")).map(|s| s.serving),
            Some("new".to_string())
        );
    }
}
