//! **What a box's row says for the reports it left, as a table** (SKEIN-2109): which reports are
//! there, whether they can be read and whose they are, how old, and whether the box is up, against
//! the row's state, headline, health and since. Where two reports say different things, the case
//! is which of them wins, so an order of precedence that moves fails here by name.
//!
//! Read through `board::load_views`, which every surface shows, so the table does not name how the
//! reports are read. A report's times are written as seconds before the board was read (`<-60>`),
//! and the answers give them back the same way.
//!
//! What would make a case fail is that answer changing. The two reports of a hook having run
//! (`hook-log.jsonl`, `turn.json`) where the file is a link to nothing are not here: the readers
//! disagreed about it (`signals::reports`' own test).

mod common;

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use common::{env_pins, Scratch};
use serde_json::{json, Value};
use skein::reports::{
    box_reports_dir, BOOT, DIFF, ENGINE, HOOK_LOG, JOURNAL, LAUNCH, REGISTRY, SESSION, TASK, TURN,
};
use std::fs;
use std::path::Path;
use Box_::{Lost, Stopped, Up};

const FLEET: &str = "table-fleet";

/// Whether the box is up: skein can also not tell.
#[derive(Clone, Copy, PartialEq)]
enum Box_ {
    Up,
    Stopped,
    Lost,
}

/// One file of a box's reports.
#[derive(Clone)]
enum What {
    Says(Value),
    Text(String),
    /// A link to a file that says this.
    Link(Value),
    Fifo,
    /// Larger than a report may be, and otherwise this.
    Huge(Value),
    /// Its time, seconds ago; its words are nobody's to read.
    Touched(i64),
}
use What::{Fifo, Huge, Link, Says, Text, Touched};
type Report = (&'static str, What);

fn ago(secs: i64) -> String {
    format!("<-{secs}>")
}

fn turn(status: &str, at: i64) -> Report {
    (
        TURN,
        Says(json!({"box": "<me>", "status": status, "ts": ago(at)})),
    )
}
fn engine(state: &str, at: i64, seen: i64) -> Report {
    let says = json!({"box": "<me>", "from": "mod", "shape": "attention-1", "session": "s1",
                      "state": state, "at": ago(at), "seen": ago(seen)});
    (ENGINE, Says(says))
}
fn launch(event: &str, at: i64) -> Report {
    let says = json!({"box": "<me>", "from": "launch", "agent": "claude", "event": event,
                      "ts": ago(at)});
    (LAUNCH, Says(says))
}
fn said(last: &str) -> Report {
    let says = json!({"box": "<me>", "kind": "stop", "lastMessage": last, "prompt": "",
                      "ts": ago(300)});
    (SESSION, Says(says))
}
fn asked(prompt: &str) -> Report {
    said("Reading the schema.").with(json!({"kind": "notification", "prompt": prompt}))
}
fn task(what: &str) -> Report {
    (TASK, Says(json!({"box": "<me>", "task": what})))
}
fn journal(last: &str) -> Report {
    (JOURNAL, Text(format!("did one / next: older\n{last}\n")))
}
fn boot(says: Value) -> Report {
    (BOOT, Says(says))
}
fn hook(at: i64) -> Report {
    (HOOK_LOG, Touched(at))
}
fn entry(seen: i64) -> Report {
    (
        REGISTRY,
        Says(json!({"branch": "topic", "lastSeen": ago(seen)})),
    )
}

trait Change {
    /// The same report with these fields over its own; a null takes the field away.
    fn with(self, fields: Value) -> Self;
    fn of_another(self) -> Self;
    fn of_nobody(self) -> Self;
    fn as_(self, how: fn(Value) -> What) -> Self;
}
impl Change for Report {
    fn with(self, fields: Value) -> Report {
        let (file, Says(mut v)) = self else {
            panic!("no fields to change")
        };
        for (key, value) in fields.as_object().unwrap() {
            v[key] = value.clone();
        }
        v.as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
        (file, Says(v))
    }
    fn of_another(self) -> Report {
        self.with(json!({"box": "tbl-other"}))
    }
    fn of_nobody(self) -> Report {
        self.with(json!({"box": null}))
    }
    fn as_(self, how: fn(Value) -> What) -> Report {
        match self {
            (file, Says(v)) => (file, how(v)),
            _ => panic!("no words to hide"),
        }
    }
}

/// `(the case, which is the box's name after "tbl-", whether the box is up, its reports, its row)`.
type Case = (&'static str, Box_, Vec<Report>, &'static str);

fn table() -> Vec<Case> {
    let limit = |at: &str| json!({"limit": {"kind": "five_hour", "mark": 100, "resetsAt": at}});
    let env = |sandboxed: i64, ignore: i64| {
        json!({"env": {"CLAUDE_CODE_SANDBOXED": sandboxed,
                       "CLAUDE_CODE_IGNORE_PERSISTED_TRUST": ignore}})
    };
    let old_hooks = || boot(json!({"probe_revision": "old"}));
    let t = || turn("waiting", 600);
    vec![
        // Nothing, and what the box's entry alone says.
        ("nothing", Up, vec![], "live 3 | from edge | hooks never | engine unknown"),
        ("nothing-stopped", Stopped, vec![], "stale 5 | from edge | engine stale"),
        ("nothing-lost", Lost, vec![], "unknown 5 | from edge | engine unknown"),
        ("entry-now", Lost, vec![entry(30)], "live 3 | from edge | engine unknown"),
        ("entry-idle", Lost, vec![entry(600)], "idle 4 | from edge | engine unknown"),
        ("entry-old", Lost, vec![entry(9000)], "unknown 5 | from edge | engine unknown"),
        ("entry-up", Up, vec![entry(9000)], "live 3 | from edge | hooks never | engine unknown"),
        // The hook edge alone.
        ("edge-waiting", Up, vec![t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("edge-working", Up, vec![turn("working", 600)], "working 3 | from edge | mod absent | engine unknown"),
        ("edge-working-old", Up, vec![turn("working", 3000)], "live 3 | from edge | mod absent | engine unknown"),
        ("edge-compacting-old", Up, vec![turn("compacting", 3000)], "live 3 | from edge | mod absent | engine unknown"),
        ("edge-waiting-old", Up, vec![turn("waiting", 9000)], "waiting 1 | from edge | since -9000s | mod absent | engine unknown"),
        ("edge-blocked", Up, vec![turn("blocked", 600), asked("Run the migration?")], "needs-input 0 | from edge | since -600s | says Run the migration? | mod absent | pause NeedsInput | last Reading the schema. | engine unknown"),
        ("edge-no-time", Up, vec![turn("working", 0).with(json!({"ts": null}))], "working 3 | from edge | engine unknown"),
        ("edge-no-status", Up, vec![t().with(json!({"status": " ", "detail": "logout"}))], "live 3 | from edge | engine unknown"),
        ("edge-error", Up, vec![turn("error", 600).with(json!({"detail": "API error: rate limit"})), said("Half done.")], "error 0 | from edge | since -600s | says API error: rate limit. Its turn stopped there, and it is waiting at its prompt: tell it to carry on in the box's terminal. | mod absent | engine unknown"),
        ("edge-error-bare", Up, vec![turn("error", 600)], "error 0 | from edge | since -600s | says Its turn stopped on an error, and it is waiting at its prompt: tell it to carry on in the box's terminal. | mod absent | engine unknown"),
        ("edge-ended", Up, vec![turn("ended", 600).with(json!({"detail": "session ended: logout"}))], "ended 4 | from edge | says session ended: logout. Its session has ended: open the box's terminal to start it again. | engine unknown"),
        ("edge-stopped", Stopped, vec![t(), said("All green.")], "stale 5 | from edge | says All green. | pause Statement | engine stale"),
        ("edge-lost", Lost, vec![t(), said("All green."), entry(9000)], "waiting 1 | from edge | since -600s | says All green. | pause Statement | last All green. | finish -300s | engine unknown"),
        ("edge-of-another", Up, vec![t().of_another()], "live 3 | from edge | hooks misfiled | engine unknown"),
        ("edge-of-nobody", Up, vec![t().of_nobody()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("edge-torn", Up, vec![(TURN, Text("{\"status\":\"wai".into()))], "live 3 | from edge | engine unknown"),
        ("edge-link", Up, vec![t().as_(Link)], "live 3 | from edge | engine unknown"),
        ("edge-fifo", Up, vec![(TURN, Fifo)], "live 3 | from edge | engine unknown"),
        ("edge-huge", Up, vec![t().as_(Huge)], "live 3 | from edge | engine unknown"),
        // The engine over the edge.
        ("engine-working", Up, vec![engine("working", 500, 5), t()], "working 3 | from engine | since -500s | beat -5s | engine working"),
        ("engine-asks-over-edge", Up, vec![engine("permission", 500, 5), turn("working", 60)], "needs-input 0 | from engine | since -500s | asks permission | pause NeedsInput | beat -5s | engine blocked"),
        ("engine-question", Up, vec![engine("question", 500, 5)], "needs-input 0 | from engine | since -500s | hooks never | asks question | pause NeedsInput | beat -5s | engine blocked"),
        ("engine-compacting", Up, vec![engine("compacting", 500, 5), t()], "compacting 3 | from engine | since -500s | beat -5s | engine compacting"),
        ("engine-refused", Up, vec![engine("refused", 500, 5), said("I cannot.")], "waiting 1 | from engine | since -500s | says The model refused the last turn. Reword it and try again. | hooks never | pause Statement | last I cannot. | finish -300s | beat -5s | engine waiting"),
        ("engine-loaded", Up, vec![engine("loaded", 500, 5)], "waiting 1 | from engine | since -500s | hooks never | beat -5s | engine waiting"),
        ("engine-error", Up, vec![engine("error", 500, 5), turn("error", 490).with(json!({"detail": "API error: overloaded"}))], "error 0 | from engine | since -500s | says API error: overloaded. Its turn stopped there, and it is waiting at its prompt: tell it to carry on in the box's terminal. | beat -5s | engine error"),
        ("engine-limit", Up, vec![engine("error", 500, 5).with(limit("<+7200>")), turn("error", 490).with(json!({"detail": "API error: rate limit"}))], "error 0 | from engine | since -500s | says Stopped at its 5-hour usage limit, which resets at <+7200>. It needs nothing from you until then. | beat -5s | engine error"),
        ("engine-limit-past", Up, vec![engine("error", 500, 5).with(limit("<-60>"))], "error 0 | from engine | since -500s | says Its turn stopped on an error, and it is waiting at its prompt: tell it to carry on in the box's terminal. | hooks never | beat -5s | engine error"),
        ("engine-ended", Up, vec![engine("ended", 500, 5)], "ended 4 | from engine | says Its session has ended: open the box's terminal to start it again. | hooks never | beat -5s | engine ended"),
        ("engine-agents", Up, vec![engine("waiting", 500, 5).with(json!({"turn": {"complete": true, "asks": 0, "subagents": 3}})), said("Started three.")], "working 3 | from engine | since -500s | says 3 agents working | hooks never | beat -5s | engine waiting | turn true/0/3"),
        ("engine-no-agents", Up, vec![engine("waiting", 500, 5).with(json!({"turn": {"complete": true, "asks": 0, "subagents": 0}, "watchers": [{"kind": "shell", "what": "npm run\tdev"}]})), said("All green.")], "waiting 1 | from engine | since -500s | says All green. | hooks never | pause Statement | last All green. | finish -300s | beat -5s | engine waiting | turn true/0/0 | holds shell: npm run dev"),
        ("engine-prompt", Up, vec![engine("working", 500, 5).with(json!({"prompt": "Fix the parser\nand more"}))], "working 3 | from engine | since -500s | says Fix the parser | task Fix the parser | hooks never | beat -5s | engine working"),
        ("engine-prompt-task", Up, vec![engine("working", 500, 5).with(json!({"prompt": "Fix the parser"})), task("Running the tests")], "working 3 | from engine | since -500s | says Running the tests | task Running the tests | hooks never | beat -5s | engine working"),
        ("engine-newer-word", Up, vec![engine("dreaming", 500, 5), t()], "waiting 1 | from edge | since -600s | beat -5s | engine unknown"),
        ("engine-newer-shape", Up, vec![engine("working", 500, 5).with(json!({"shape": "attention-2"})), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("engine-stale", Up, vec![engine("working", 500, 300), t()], "not-reporting 4 | from engine | mod stale | beat -300s | engine not-reporting"),
        ("engine-stale-prompt", Up, vec![engine("working", 500, 300).with(json!({"prompt": "Fix the parser", "watchers": [{"kind": "shell", "what": "npm run dev"}], "turn": {"complete": true, "asks": 0, "subagents": 0}}))], "not-reporting 4 | from engine | hooks never | mod stale | beat -300s | engine not-reporting"),
        ("engine-stale-ended", Up, vec![engine("ended", 500, 300), t()], "ended 4 | from engine | says Its session has ended: open the box's terminal to start it again. | mod stale | beat -300s | engine ended"),
        ("engine-stale-refused", Up, vec![engine("refused", 500, 300)], "not-reporting 4 | from engine | hooks never | mod stale | beat -300s | engine not-reporting"),
        ("engine-of-another", Up, vec![engine("working", 500, 5).of_another(), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("engine-of-nobody", Up, vec![engine("working", 500, 5).of_nobody(), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("engine-torn", Up, vec![(ENGINE, Text("{\"box\":\"tbl".into())), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("engine-link", Up, vec![engine("working", 500, 5).as_(Link), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("engine-huge", Up, vec![engine("working", 500, 5).as_(Huge), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("engine-stopped", Stopped, vec![engine("working", 500, 5)], "stale 5 | from engine | beat -5s | engine stale"),
        ("engine-lost", Lost, vec![engine("working", 500, 5)], "working 3 | from engine | since -500s | beat -5s | engine unknown"),
        // The launch shell over both, unless something was written after it.
        ("exited", Up, vec![launch("exited", 200).with(json!({"code": 1})), engine("working", 500, 205), turn("working", 300)], "ended 4 | from launcher | says claude exited with status 1. Its session is a shell now: read the error there, then stop and start the box. | beat -205s | engine not-reporting"),
        ("exited-well", Up, vec![launch("exited", 200).with(json!({"code": 0})), turn("ended", 300).with(json!({"detail": "logout"}))], "ended 4 | from launcher | says claude exited, and its session with it. Open the box's terminal to start it again. | engine unknown"),
        ("exited-then-beat", Up, vec![launch("exited", 200).with(json!({"code": 1})), engine("working", 150, 5)], "working 3 | from engine | since -150s | hooks never | beat -5s | engine working"),
        ("exited-then-quiet", Up, vec![launch("exited", 900).with(json!({"code": 1})), engine("working", 500, 300)], "not-reporting 4 | from engine | hooks never | mod stale | beat -300s | engine not-reporting"),
        ("exited-then-edge", Up, vec![launch("exited", 200).with(json!({"code": 1})), turn("waiting", 100)], "waiting 1 | from edge | since -100s | mod absent | engine unknown"),
        ("exited-then-old-edge", Up, vec![launch("exited", 9000).with(json!({"code": 1})), turn("working", 3000)], "live 3 | from edge | mod absent | engine unknown"),
        ("exited-no-code", Up, vec![launch("exited", 200), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("exited-codex", Up, vec![launch("exited", 200).with(json!({"code": 1, "agent": "codex"})), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("exited-of-another", Up, vec![launch("exited", 200).with(json!({"code": 1})).of_another(), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("exited-of-nobody", Up, vec![launch("exited", 200).with(json!({"code": 1})).of_nobody(), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("exited-link", Up, vec![launch("exited", 200).with(json!({"code": 1})).as_(Link), t()], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("missing", Up, vec![launch("missing", 200).with(json!({"cli": "claude", "waited": 20}))], "ended 4 | from launcher | says claude never started: skein looked for the claude command in this box for 20 s and did not find it. If it was being installed, stop and start the box to try again; if not, install and sign in to claude from the box's shell, or create a box for an agent this sandbox has. | hooks never | engine unknown"),
        ("closed", Up, vec![launch("closed", 200), t()], "ended 4 | from launcher | says claude is not running: its session was closed while it ran. Open the box's terminal to start it again. | engine unknown"),
        ("stopped", Stopped, vec![launch("stopped", 200).with(json!({"by": "cockpit"})), engine("waiting", 500, 210), said("All green.")], "stale 5 | from launcher | says Stopped from the cockpit. Open the box's terminal to start it again. | pause Statement | beat -210s | stopped Stopped from the cockpit | engine stale"),
        ("stopped-lost", Lost, vec![launch("stopped", 200).with(json!({"by": "rollout"})), t()], "ended 4 | from launcher | says Stopped by skein to move it onto a new version while it was idle, and not started again. Open the box's terminal to start it again. | engine unknown"),
        ("stopped-by-codex", Stopped, vec![launch("stopped", 200).with(json!({"by": "command", "agent": "codex"}))], "stale 5 | from edge | stopped Stopped with skein stop | engine stale"),
        ("stopped-by-whom", Stopped, vec![launch("stopped", 200).with(json!({"by": "the moon"})), t()], "stale 5 | from edge | engine stale"),
        // An agent that started, and what counts as word from it since.
        ("starting", Up, vec![launch("started", 10)], "agent-starting 3 | from launcher | says Its agent is starting. | hooks never | agent -10s | engine unknown"),
        ("starting-over-old", Up, vec![launch("started", 10), engine("working", 500, 300), turn("working", 300), hook(300)], "agent-starting 3 | from launcher | says Its agent is starting. | beat -300s | agent -10s | engine not-reporting"),
        ("not-started", Up, vec![launch("started", 600), said("All green.")], "not-started 0 | from launcher | since -600s | says Its agent has not started: nothing has come from it since its session began. Open its terminal to see what it is showing. | hooks never | pause Statement | agent -600s | engine unknown"),
        ("not-started-trust", Up, vec![launch("started", 600), boot(json!({"agent_trust": "asks", "ts": ago(610)}))], "not-started 0 | from launcher | since -600s | says Its agent is waiting for you to trust this folder: open its terminal and answer Yes to \"Do you trust the files in this folder?\". | hooks never | agent -600s | engine unknown"),
        ("not-started-sandboxed", Up, vec![launch("started", 600).with(env(1, 0)), boot(json!({"agent_trust": "asks", "ts": ago(610)}))], "not-started 0 | from launcher | since -600s | says Its agent has not started: nothing has come from it since its session began. Open its terminal to see what it is showing. | hooks never | agent -600s | engine unknown"),
        ("not-started-ignores", Up, vec![launch("started", 600).with(env(0, 1)), boot(json!({"agent_trust": "accepted", "ts": ago(610)}))], "not-started 0 | from launcher | since -600s | says Its agent is waiting for you to trust this folder: open its terminal and answer Yes to \"Do you trust the files in this folder?\". | hooks never | agent -600s | engine unknown"),
        ("not-started-env-older", Up, vec![launch("started", 600).with(env(1, 0)), boot(json!({"agent_trust": "asks", "ts": ago(500)}))], "not-started 0 | from launcher | since -600s | says Its agent is waiting for you to trust this folder: open its terminal and answer Yes to \"Do you trust the files in this folder?\". | hooks never | agent -600s | engine unknown"),
        ("not-started-lost", Lost, vec![launch("started", 600)], "not-started 0 | from launcher | since -600s | says Its agent has not started: nothing has come from it since its session began. Open its terminal to see what it is showing. | agent -600s | engine unknown"),
        ("started-hook", Up, vec![launch("started", 600), hook(590)], "live 3 | from edge | engine unknown"),
        ("started-hook-before", Up, vec![launch("started", 600), hook(620)], "not-started 0 | from launcher | since -600s | says Its agent has not started: nothing has come from it since its session began. Open its terminal to see what it is showing. | agent -600s | engine unknown"),
        ("started-edge", Up, vec![launch("started", 600), turn("waiting", 590)], "waiting 1 | from edge | since -590s | mod absent | engine unknown"),
        ("started-edge-new", Up, vec![launch("started", 20), turn("waiting", 15)], "waiting 1 | from edge | since -15s | engine unknown"),
        ("started-beat", Up, vec![launch("started", 600), engine("waiting", 590, 5)], "waiting 1 | from engine | since -590s | hooks never | beat -5s | engine waiting"),
        ("started-beat-quiet", Up, vec![launch("started", 600), engine("waiting", 590, 300)], "not-reporting 4 | from engine | hooks never | mod stale | beat -300s | engine not-reporting"),
        ("started-resume-failed", Up, vec![launch("started", 600).with(json!({"resume_failed": 1})), engine("waiting", 590, 5)], "waiting 1 | from engine | since -590s | hooks never | beat -5s | resume 1 | engine waiting"),
        ("started-resume-odd", Up, vec![launch("started", 600).with(json!({"resume_failed": 700})), engine("waiting", 590, 5)], "waiting 1 | from engine | since -590s | hooks never | beat -5s | engine waiting"),
        ("started-codex", Up, vec![launch("started", 600).with(json!({"agent": "codex"}))], "live 3 | from edge | hooks never | engine unknown"),
        // The headline: what it said, what it asks, what it is on.
        ("said", Up, vec![t(), said("All green.\nMore below.")], "waiting 1 | from edge | since -600s | says All green. | mod absent | pause Statement | last All green. // More below. | finish -300s | engine unknown"),
        ("said-question", Up, vec![t(), said("Which of the two is it?")], "waiting 1 | from edge | since -600s | says Which of the two is it? | mod absent | pause Fork | last Which of the two is it? | finish -300s | engine unknown"),
        ("said-and-task", Up, vec![turn("working", 60), said("All green."), task("Running the tests")], "working 3 | from edge | says All green. | task Running the tests | mod absent | engine unknown"),
        ("said-generic", Up, vec![turn("blocked", 60), asked("Claude is waiting for your input"), task("Running the tests")], "needs-input 0 | from edge | since -60s | says Running the tests | task Running the tests | mod absent | pause NeedsInput | last Reading the schema. | engine unknown"),
        ("said-of-another", Up, vec![t(), said("All green.").of_another()], "waiting 1 | from edge | since -600s | hooks misfiled | mod absent | engine unknown"),
        ("said-odd", Up, vec![t(), said("x").with(json!({"lastMessage": 5}))], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("said-odd-of-another", Up, vec![t(), said("x").with(json!({"lastMessage": 5})).of_another()], "waiting 1 | from edge | since -600s | hooks misfiled | mod absent | engine unknown"),
        ("said-link", Up, vec![t(), said("All green.").as_(Link)], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("task-of-another", Up, vec![t(), task("Running the tests").of_another(), journal("did two / next: wire it / blocked-on: no")], "waiting 1 | from edge | since -600s | says wire it | task wire it | hooks misfiled | mod absent | engine unknown"),
        ("task-empty", Up, vec![t(), task(" "), journal("did two / next: wire it / blocked-on: no")], "waiting 1 | from edge | since -600s | says wire it | task wire it | mod absent | engine unknown"),
        ("task-over-journal", Up, vec![t(), task("Running the tests"), journal("did two / next: wire it")], "waiting 1 | from edge | since -600s | says Running the tests | task Running the tests | mod absent | engine unknown"),
        ("journal-over-prompt", Up, vec![engine("working", 500, 5).with(json!({"prompt": "Fix the parser"})), journal("did two / next: wire it")], "working 3 | from engine | since -500s | says wire it | task wire it | hooks never | beat -5s | engine working"),
        ("badge", Up, vec![t(), (DIFF, Says(json!({"files": 2, "ins": 30, "del": 4})))], "waiting 1 | from edge | since -600s | mod absent | diff 2/30/4 | engine unknown"),
        ("badge-none", Up, vec![t(), (DIFF, Says(json!({"files": 0, "ins": 0, "del": 0})))], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        // Two lines that could each be the headline.
        ("refused-then-closed", Up, vec![launch("closed", 20), engine("refused", 500, 30)], "ended 4 | from launcher | says The model refused the last turn. Reword it and try again. | hooks never | beat -30s | engine waiting"),
        ("limit-then-closed", Up, vec![launch("closed", 20), engine("error", 500, 30).with(limit("<+7200>"))], "ended 4 | from launcher | says claude is not running: its session was closed while it ran. Open the box's terminal to start it again. | hooks never | beat -30s | engine error"),
        ("limit-stopped", Stopped, vec![engine("error", 500, 30).with(limit("<+7200>"))], "stale 5 | from engine | says Stopped at its 5-hour usage limit, which resets at <+7200>. It needs nothing from you until then. | beat -30s | engine stale"),
        ("agents-stopped", Stopped, vec![engine("waiting", 500, 30).with(json!({"turn": {"complete": true, "asks": 0, "subagents": 3}})), said("Started three.")], "stale 5 | from engine | says Started three. | pause Statement | beat -30s | engine stale | turn true/0/3"),
        // The hooks' health, in its own order: whose, whether any ran, which revision.
        ("hooks-ran", Up, vec![hook(600)], "live 3 | from edge | engine unknown"),
        ("hooks-old", Up, vec![t(), old_hooks()], "waiting 1 | from edge | since -600s | hooks stale | mod absent | engine unknown"),
        ("hooks-old-never", Up, vec![old_hooks()], "live 3 | from edge | hooks never | engine unknown"),
        ("hooks-old-of-another", Up, vec![t().of_another(), old_hooks()], "live 3 | from edge | hooks misfiled | engine unknown"),
        ("hooks-unsaid", Up, vec![t(), boot(json!({"probe_revision": ""}))], "waiting 1 | from edge | since -600s | mod absent | engine unknown"),
        ("hooks-old-stopped", Stopped, vec![t().of_another(), old_hooks()], "stale 5 | from edge | engine stale"),
        ("hooks-old-lost", Lost, vec![t(), old_hooks()], "waiting 1 | from edge | since -600s | engine unknown"),
    ]
}

/// Every `<-N>` in `text` as the time N seconds before `now`, and `<+N>` after it.
fn times(text: &str, now: DateTime<Utc>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("<-").into_iter().chain(rest.find("<+")).min() {
        let end = i + rest[i..].find('>').unwrap();
        let secs: i64 = rest[i + 1..end].parse().unwrap();
        out.push_str(&rest[..i]);
        out.push_str(&stamp(now + Duration::seconds(secs)));
        rest = &rest[end + 1..];
    }
    out + rest
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn write(name: &str, (file, what): Report, now: DateTime<Utc>, elsewhere: &Path) {
    let path = box_reports_dir(name).join(file);
    let words = |v: &Value| times(&v.to_string().replace("<me>", name), now);
    match what {
        Says(v) => fs::write(&path, words(&v)).unwrap(),
        Text(text) => fs::write(&path, text).unwrap(),
        Link(v) => {
            let to = elsewhere.join(format!("{name}.{file}"));
            fs::write(&to, words(&v)).unwrap();
            std::os::unix::fs::symlink(&to, &path).unwrap();
        }
        Fifo => {
            let made = std::process::Command::new("mkfifo").arg(&path).status();
            assert!(made.unwrap().success());
        }
        Huge(v) => {
            let room = " ".repeat(skein::boxfile::SIGNAL_CAP as usize);
            fs::write(&path, words(&v) + &room).unwrap();
        }
        Touched(ago) => {
            let made = fs::File::create(&path).unwrap();
            made.set_modified((now - Duration::seconds(ago)).into())
                .unwrap();
        }
    }
}

/// `name`'s row, the fields that say something, each time as seconds before `now`.
fn row(view: &skein::board::BoxView, now: DateTime<Utc>) -> String {
    let when = |at: &str| match DateTime::parse_from_rfc3339(at) {
        Ok(t) => format!("{}s", (t.with_timezone(&Utc) - now).num_seconds()),
        Err(_) => at.to_string(),
    };
    let text = |v: &Option<String>| v.clone().unwrap_or_default();
    let exact = skein::board::engine_exact(&view.name).map(|t| {
        format!(
            "{}/{}/{}",
            t.turn_complete, t.open_asks, t.running_subagents
        )
    });
    let since = match view.waiting_since.is_empty() {
        true => when(&view.working_since),
        false => when(&view.waiting_since),
    };
    [
        ("", format!("{} {}", view.state, view.tier)),
        ("from ", view.status_from.clone()),
        ("since ", since),
        ("says ", text(&view.headline)),
        ("task ", text(&view.task)),
        ("hooks ", view.hook_health.clone()),
        ("mod ", view.engine_health.clone()),
        ("asks ", view.blocked_kind.clone()),
        ("pause ", format!("{:?}", view.pause).replace("None", "")),
        ("last ", view.last_said.replace('\n', " // ")),
        ("finish ", when(&view.finish)),
        ("beat ", when(&view.engine_seen)),
        ("agent ", when(&view.agent_started)),
        ("stopped ", view.stopped.clone()),
        (
            "resume ",
            view.resume_failed
                .map(|c| c.to_string())
                .unwrap_or_default(),
        ),
        (
            "diff ",
            view.diff
                .as_ref()
                .map(|d| format!("{}/{}/{}", d.files, d.ins, d.del))
                .unwrap_or_default(),
        ),
        ("engine ", skein::board::engine_state(&view.name)),
        ("turn ", exact.unwrap_or_default()),
        (
            "holds ",
            skein::board::engine_watchers(&view.name).join(", "),
        ),
    ]
    .iter()
    .filter(|(_, said)| !said.is_empty())
    .map(|(what, said)| format!("{what}{said}"))
    .collect::<Vec<_>>()
    .join(" | ")
}

/// Place `name` so that the liveness sweep finds what `up` says: this process, no process, or a
/// session behind a socket this process may not connect to.
fn place(name: &str, up: Box_, root: &Path) -> Option<std::os::unix::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = root.join("boxes").join(name);
    fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("session.sock");
    let mut record = skein::place::PlaceRecord {
        sandbox: FLEET.into(),
        ns_pid: 4242,
        home: dir.join("home").display().to_string(),
        tree: dir.join("tree").display().to_string(),
        sock: sock.display().to_string(),
        ..Default::default()
    };
    if up == Up {
        let stat = fs::read_to_string("/proc/self/stat").unwrap();
        // Field 22, counted after the command name's closing parenthesis, which may hold spaces.
        let after = &stat[stat.rfind(')').unwrap() + 2..];
        record.ns_start = after.split(' ').nth(19).unwrap().parse().unwrap();
        record.ns_pid = std::process::id();
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
        record.generation = boot.trim().into();
    }
    skein::place::record_place(name, &record).unwrap();
    (up == Lost).then(|| {
        let listening = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        fs::set_permissions(&sock, fs::Permissions::from_mode(0o000)).unwrap();
        listening
    })
}

#[test]
fn a_row_says_what_the_table_says_for_the_reports_a_box_left() {
    // SAFETY: takes nothing and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        common::skip("root may connect to any socket, so no box is one skein cannot tell about");
        return;
    }
    let _env = common::env_lock();
    let root = Scratch::boxes("skein-table");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"));
    common::register_store(&root, &["tbl"]);
    let mut config = skein::config::load_config();
    config.fleet_sandbox = FLEET.into();
    skein::config::save_config(&config).unwrap();
    let elsewhere = root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();

    let table = table();
    // Whole seconds, as the reports' own times are.
    let now = DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap();
    let mut listening = Vec::new();
    for (case, up, reports, _) in &table {
        let name = format!("tbl-{case}");
        listening.extend(place(&name, *up, &root));
        fs::create_dir_all(box_reports_dir(&name)).unwrap();
        for report in reports {
            write(&name, report.clone(), now, &elsewhere);
        }
    }
    let views = skein::board::load_views();
    let mut wrong = Vec::new();
    for (case, _, _, want) in &table {
        let name = format!("tbl-{case}");
        let view = views.iter().find(|v| v.name == name).expect(case);
        let resets = (now + Duration::seconds(7200))
            .format("%H:%M UTC")
            .to_string();
        let got = row(view, now).replace(&resets, "<+7200>");
        if got != *want {
            wrong.push(format!("{case}\n  is   {got}\n  want {want}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
