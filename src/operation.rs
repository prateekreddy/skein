//! What acting on a box makes wrong: the row each lifecycle operation declares, which
//! `fleet::performing` and `fleet::settle` read.
//!
//! An Operation (docs/decisions/five-nouns-replace-the-primitives.md) is an idempotent intent with a
//! check. None is built as a value: a start checks and acts in one place
//! (`fleet::ensure_box_session`), and there is no reconciler to hand one to.

/// **A box's lifecycle**: the Operations whose desired state is a box running, stopped or gone, and
/// what each one's doer makes wrong (SKEIN-1893).
///
/// docs/decisions/five-nouns-replace-the-primitives.md makes launching a box an Operation whose check is "the box's tmux server is alive" (docs/decisions/the-volume-is-the-only-thing-that-persists.md), and
/// the code behaves like one: a start adopts the checkout and the live session it finds, so
/// starting twice is not doing it twice, and `fleet::ensure_box_session` is that check followed by
/// the doer. Stopping and destroying are the same box's other desired states (docs/decisions/five-nouns-replace-the-primitives.md), destroying of
/// class `destructive`. What each one declares is what its doer disturbs, and `fleet::performing` and
/// `fleet::settle` read that, so dropping a gate from a row is a doer that stops settling it.
///
/// The cockpit watches a start through `act::begin`'s registry, which keeps the transcript of
/// whatever long command a surface asked for. That registry does not make the start an Act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxLifecycle {
    /// Bringing a box up: `fleet::start_box`, the cockpit's create, a restart's second half.
    Start,
    /// Ending every process in a box and keeping its tree: `sandbox::stop_box`, a restart's first
    /// half, and the end of a session nothing can enter before its relaunch.
    Stop,
    /// Removing a box and its tree. Destructive.
    Destroy,
    /// Starting a session again from a box's own tree: `fleet::ensure_box_session`, when the tmux
    /// server is gone and the tree is there.
    Relaunch,
}

impl crate::signal::Disturbs for BoxLifecycle {
    fn disturbs(self) -> &'static [crate::signal::Remembered] {
        use crate::signal::Remembered::*;
        match self {
            // A box that was not there is there now: the sweep has not seen it, and its tree is
            // new on the disk.
            BoxLifecycle::Start => &[BoxLiveness, BoxDisk],
            // Its tmux server is its liveness. The tree stays, so the disk figure is still right.
            BoxLifecycle::Stop => &[BoxLiveness],
            // The tree is gone, so the `du` figures charge space to a box that is not there and hide
            // the room that just came back.
            BoxLifecycle::Destroy => &[BoxLiveness, BoxDisk],
            // A new server over the same tree: only the sweep is wrong.
            BoxLifecycle::Relaunch => &[BoxLiveness],
        }
    }
}
