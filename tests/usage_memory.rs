//! How much memory reading the fleet's usage takes, counted at the allocator (SKEIN-2179).
//!
//! `skein-server` reads it every hour with nobody asking, and what one reading allocates is what
//! the server goes on holding: the C allocator keeps most of what is freed. So the peak of one
//! reading is what is measured, and not what is left after it, which was always next to nothing.
//!
//! One test in this file, because the count is of the whole process.

mod common;

use common::{env_lock, env_pins, Scratch};
use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The system allocator, counting the bytes in use and the most there have been.
struct Counting;

static IN_USE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is the system allocator's own, with its arguments unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = IN_USE.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(now, Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Relaxed);
        System.dealloc(at, layout)
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// What `work` returned, and the most bytes that were in use at once during it beyond those in use
/// before.
fn peak_of<T>(work: impl FnOnce() -> T) -> (T, usize) {
    let before = IN_USE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let out = work();
    (out, PEAK.load(Relaxed).saturating_sub(before))
}

const BOXES: usize = 20;
const TRANSCRIPTS: usize = 5;
const REQUESTS: usize = 400;

/// **A reading holds one box's requests, not the fleet's.** Twenty boxes of two thousand requests
/// each, read from nothing and then again with nothing changed, each in less memory than the stored
/// digests of those requests take on disk.
///
/// What would make it fail: the digests read, kept or written whole, or the turns of every box held
/// until the last is read. With all of them, as before SKEIN-2179, a reading with nothing changed
/// took ten times the store's size and more.
#[test]
fn a_usage_reading_does_not_hold_every_request_the_fleet_made() {
    let _env = env_lock();
    let home = Scratch::temp("skein-usage-memory");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", home.path())
        .set("SKEIN_FLEET_ROOT", home.path().join("no-fleet-here"));
    let mut request = 0;
    for b in 0..BOXES {
        let projects = home.path().join(format!(
            "boxes/memory-fixture-{b}/claude-projects/a-project"
        ));
        std::fs::create_dir_all(&projects).unwrap();
        for t in 0..TRANSCRIPTS {
            let mut body = String::new();
            for _ in 0..REQUESTS {
                request += 1;
                writeln!(
                    body,
                    r#"{{"type":"assistant","timestamp":"2026-09-0{}T12:00:00.000Z","requestId":"req-{request}","message":{{"id":"msg-{request}","model":"claude-opus-5","content":[],"usage":{{"input_tokens":10,"output_tokens":{request},"cache_read_input_tokens":123456,"cache_creation_input_tokens":0}}}}}}"#,
                    t + 1
                )
                .unwrap();
            }
            std::fs::write(projects.join(format!("session-{t}.jsonl")), body).unwrap();
        }
    }

    let (cold, cold_peak) = peak_of(|| skein::usage::refresh().unwrap());
    let (warm, warm_peak) = peak_of(|| skein::usage::refresh().unwrap());
    let store = std::fs::metadata(home.path().join("usage-digests.json"))
        .unwrap()
        .len() as usize;
    eprintln!("usage-memory: {request} requests, {store} bytes stored; a first reading peaked at {cold_peak} bytes, one with nothing changed at {warm_peak}");

    let counted = |r: &skein::usage::UsageReport| r.cells.iter().map(|c| c.turns).sum::<u64>();
    assert_eq!(counted(&cold), request, "the first reading is short");
    assert_eq!(counted(&warm), request, "the second reading is short");
    // The first also holds a transcript's 1 MiB read buffer.
    assert!(
        cold_peak < store + (1 << 20),
        "a first reading held {cold_peak} bytes at once, for a store of {store}"
    );
    assert!(
        warm_peak < store,
        "a reading with nothing changed held {warm_peak} bytes at once, for a store of {store}"
    );
}
