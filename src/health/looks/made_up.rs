//! A check of nothing, to show that its record is all a check needs to be in the report, the Inbox
//! and `skein doctor`. A test build alone has it.

use super::*;

/// What the look finds, for this thread; it holds until a test says otherwise.
type Finds = std::cell::RefCell<Box<dyn Fn() -> Found>>;
thread_local! {
    pub(crate) static FINDS: Finds =
        std::cell::RefCell::new(Box::new(|| HealthCheck::satisfied("the tide is out").into()));
}

pub(super) const LOOK: Look = Look {
    name: "tide-check",
    keeps: "whether the tide is out",
    every: minutes(1),
    old: minutes(5),
    on: &[],
    answers: &[counted(200, "tide", "tide")],
    look: || FINDS.with_borrow(|finds| finds()),
};
