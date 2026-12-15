//! What the fleet has spent on Claude Code, counted from the transcripts skein already keeps.
//!
//! # Only counts leave a box
//!
//! This is the property the module exists to keep, and it is the reason it returns a struct rather
//! than a filtered copy of anything. A transcript holds file contents, diffs, command output, and
//! whatever anyone pasted into a conversation; [`UsageReport`] holds integers, model identifiers,
//! box names and dates, and there is no field on it or on anything it contains that can carry a
//! message body. `only_counts_leave_the_transcript` builds a report from a fixture whose every
//! message is a distinctive secret and asserts that none of it survives serialisation — it fails if
//! a field is ever added that carries text out of a record.
//!
//! The same holds for the one thing that goes back **into** a box, [`BoxSpend`]: its own spend
//! today and this week, written beside its resource signal (SKEIN-1384). The same test holds its
//! keys to a fixed list of counts, a flag and two dates, so a field added to it fails there too.
//!
//! # Where the data is
//!
//! `box_state(name)/claude-projects/`, on the host, the same tree [`crate::transcript`] reads.
//! `skein-server` runs outside any box's mount cover, so one process reads every box and no
//! per-box collector is needed. Under it:
//!
//! ```text
//! <project-slug>/<session-uuid>.jsonl                      the conversation
//! <project-slug>/<session-uuid>/subagents/agent-*.jsonl    one file per subagent turn
//! ```
//!
//! **The `subagents/` files are not optional.** Measured on this fleet on 2026-09-12: 1,196 of the
//! 2,232 transcripts and 956 MB of the 2.72 GB are subagent files, carrying 134,755 of the 377,177
//! assistant records. Every one of them has `isSidechain: true`, and no top-level record has it —
//! the flag does not mark a record inside a conversation, it marks which *file* you are reading.
//! Skipping them loses about a third of the fleet's spend, and none of the sixteen boxes reproduces
//! its known totals without them. So sidechain turns are **counted**: they are real API calls,
//! billed to the same account, and a spend figure that omits them is wrong rather than narrower.
//!
//! # What it costs to run
//!
//! Measured on this fleet on 2026-09-12 — 16 boxes, 2,232 transcripts, 2.72 GB — with a release
//! build, which is what `skein-server` is. Not estimated, and not a debug build: the same scan
//! takes 40.8s under `cargo test`'s default profile, so a figure taken there would have argued for
//! a design this one does not need.
//!
//! | call | cost | what it opens |
//! |---|---|---|
//! | [`cached`] | **under 1 ms** | one 20 kB file |
//! | [`report`] inside its window | **under 1 ms** | the same file |
//! | [`refresh`], nothing changed | **0.11 s** | `stat` on 2,232 files, no transcript parsed |
//! | [`refresh`], empty cache | **5.2 s** | all 2.72 GB |
//!
//! **[`cached`] is the page-load path and it costs a 20 kB read.** It did not always: with the
//! digests and the report in one file it was 255 ms, because reaching the report meant parsing
//! 10.9 MB of per-request rows first. They are two files for that reason and no other.
//!
//! **The 20 kB is from before [`UsageReport::cells`]** (SKEIN-1622), which put one cell per day,
//! box and model into the report so that any period can be summed from it, and since SKEIN-838 one
//! per session too. That grows with the fleet's days × sessions × models rather than staying a few
//! hundred rows — the host's digests on 2026-12-14 held 653 sessions in 1,374 such combinations —
//! and the page-load figure has not been measured again since.
//!
//! # The record shape, established from the data rather than from the field names
//!
//! An `assistant` record carries `message.usage`. Four things about it are worth knowing before
//! reading the parse, because each one is a way to get a plausible wrong answer:
//!
//! 1. **The same request appears many times.** 377,177 assistant records across the fleet reduce to
//!    182,131 distinct `(message.id, requestId)` pairs. Duplicates are streamed partials: the
//!    record is appended again as the response grows, so `input_tokens`, `cache_read_input_tokens`
//!    and `cache_creation_input_tokens` repeat unchanged while `output_tokens` climbs. **Keeping
//!    the first copy of each key under-reports output by about half** — on one box-month it read
//!    1,002,413 against a true 2,040,196 — while leaving the other three fields exactly right,
//!    which is precisely the kind of error that survives a spot check. [`Turn::supersedes`] keeps
//!    the copy with the greatest `output_tokens`, which is order-independent and therefore does not
//!    depend on the order the filesystem hands back directory entries.
//! 2. **Cache writes split by time-to-live and price differently.** `cache_creation` carries
//!    `ephemeral_5m_input_tokens` and `ephemeral_1h_input_tokens`; the 1h rate is 2× input and the
//!    5m rate is 1.25×. This is not a rounding detail here: **59.2% of the fleet's cache writes are
//!    1h**, and on `claude-opus-4-8` it is 95.4%. Collapsing them into `cache_creation_input_tokens`
//!    under-prices the majority of cache-write spend.
//! 3. **`iterations[]` is not where the numbers live**, despite carrying a copy of them. Of 241,621
//!    records with a non-empty `iterations`, the array sums to exactly the top-level fields in
//!    241,612. The nine that differ have a zeroed top level and a populated array. Meanwhile most
//!    subagent records — 102,849 of 134,755 — have no `iterations` at all, so a parse that preferred
//!    the array would read zero for the bulk of subagent spend. The top level is what is read;
//!    [`Notes::iteration_only_records`] counts the nine so they are visible rather than assumed.
//! 4. **`<synthetic>` is not a model.** 636 records carry it, always with zero tokens; they are
//!    skein's own injected turns, not API calls, and they are skipped and counted in
//!    [`Notes::synthetic_records`].
//!
//! # A model the price table does not know is reported, never priced at zero
//!
//! A zero is a wrong answer that reads as a cheap month, and the table is the one fact in this file
//! that goes stale on someone else's schedule. So an unknown model does not contribute to any cost
//! — it contributes to [`UsageReport::unpriced`], with its token counts, and [`Totals::cost`] is
//! documented as the cost of the models that *are* priced. The panel renders that list as a visible
//! caveat. An empty `unpriced` is itself the useful answer, which is why it is always present.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub mod counterfactual;

// ─────────────────────────────── the price table ───────────────────────────────

/// The day the prices below were read, and the only thing to change when they move.
///
/// It is carried out to the caller on every report so a number on a page can say how old the rates
/// behind it are, rather than looking equally current a year from now.
pub const PRICES_AS_OF: &str = "2026-12-15";

/// Dollars per million tokens, one row per model.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
}

/// Published rates, per million tokens, as of [`PRICES_AS_OF`].
///
/// **Source.** Every number below is copied from Anthropic's pricing page,
/// <https://platform.claude.com/docs/en/about-claude/pricing> ("Model pricing": base input, 5m cache
/// writes, 1h cache writes, cache hits and refreshes, output), read on [`PRICES_AS_OF`]. The figures
/// for the 5.x models agree with the `claude-api` skill's `shared/models.md` and
/// `shared/model-migration.md` of the same week. These are the Claude API's first-party rates;
/// Bedrock and Vertex set their own, and `inference_geo: "us"` multiplies all five by 1.1, which no
/// transcript records.
///
/// Input and output are the list prices. Cache writes are 1.25× (5-minute) and 2× (1-hour) input.
/// Cache read is 0.1× input — **except Fable 5.2, Mythos 5.2, Fable 5.1 and Mythos 5.1 (0.025×), and
/// Opus 5.5 and Sonnet 5.5 (0.05×)**, which is exactly why the five numbers are written out per model
/// instead of derived from two. Cache read is most of this fleet's tokens, so that column is the one
/// a wrong row would hurt most.
///
/// Every minor version is a row of its own, because a minor version is a different model at a
/// different price: Opus 5.5 is cheaper than Opus 5 on every column, and Sonnet 5.5 matches Sonnet 5
/// except its cache read, $0.10 against $0.20. [`price_of`] lends a row to nothing but a dated
/// snapshot of it, so a minor version the table has not met yet is unpriced, not priced as its
/// predecessor (until 2026-12-15 a longest-prefix rule priced `claude-fable-5-2` as
/// `claude-fable-5`, its cache reads at $1.00 rather than $0.20, SKEIN-1921).
///
/// `claude-haiku-5-5` is not here: it has two rate cards, chosen by each request's prompt length,
/// and is in [`PROMPT_PRICED`]. The retired `claude-opus-4`, `claude-opus-4-1` and `claude-sonnet-4`
/// are absent because no record on this fleet names them; one that did would be reported unpriced.
const PRICES: &[(&str, Price)] = &[
    ("claude-fable-5-2", FABLE_5_2),
    ("claude-mythos-5-2", FABLE_5_2),
    ("claude-fable-5-1", FABLE_5_1),
    ("claude-mythos-5-1", FABLE_5_1),
    ("claude-fable-5", FABLE),
    ("claude-mythos-5", FABLE),
    ("claude-opus-5-5", OPUS_5_5),
    ("claude-opus-5", OPUS),
    ("claude-opus-4-8", OPUS),
    ("claude-opus-4-7", OPUS),
    ("claude-opus-4-6", OPUS),
    ("claude-opus-4-5", OPUS),
    ("claude-sonnet-5-5", SONNET_5_5),
    ("claude-sonnet-5", SONNET_5),
    ("claude-sonnet-4-6", SONNET_4),
    ("claude-sonnet-4-5", SONNET_4),
    ("claude-haiku-4-5", HAIKU),
];

const FABLE_5_2: Price = Price {
    input: 8.0,
    output: 40.0,
    cache_read: 0.2,
    cache_write_5m: 10.0,
    cache_write_1h: 16.0,
};
const FABLE_5_1: Price = Price {
    input: 10.0,
    output: 50.0,
    cache_read: 0.25,
    cache_write_5m: 12.5,
    cache_write_1h: 20.0,
};
const FABLE: Price = Price {
    input: 10.0,
    output: 50.0,
    cache_read: 1.0,
    cache_write_5m: 12.5,
    cache_write_1h: 20.0,
};
const OPUS_5_5: Price = Price {
    input: 4.0,
    output: 20.0,
    cache_read: 0.2,
    cache_write_5m: 5.0,
    cache_write_1h: 8.0,
};
const OPUS: Price = Price {
    input: 5.0,
    output: 25.0,
    cache_read: 0.5,
    cache_write_5m: 6.25,
    cache_write_1h: 10.0,
};
const SONNET_5_5: Price = Price {
    input: 2.0,
    output: 10.0,
    cache_read: 0.1,
    cache_write_5m: 2.5,
    cache_write_1h: 4.0,
};
const SONNET_5: Price = Price {
    input: 2.0,
    output: 10.0,
    cache_read: 0.2,
    cache_write_5m: 2.5,
    cache_write_1h: 4.0,
};
/// Sonnet 4.6 and Sonnet 4.5: the page gives them the same five rates.
const SONNET_4: Price = Price {
    input: 3.0,
    output: 15.0,
    cache_read: 0.3,
    cache_write_5m: 3.75,
    cache_write_1h: 6.0,
};
const HAIKU: Price = Price {
    input: 1.0,
    output: 5.0,
    cache_read: 0.1,
    cache_write_5m: 1.25,
    cache_write_1h: 2.0,
};

/// Models whose rates depend on how long each request's prompt is: `(model, the most prompt tokens
/// the first card covers, that card, the card for a longer prompt)`.
///
/// From the same page, read on [`PRICES_AS_OF`]: Claude Haiku 5.5 "for prompts up to 100,000
/// tokens" and "for prompts over 100,000 tokens", and under "Long context pricing": "A request's
/// prompt length counts all of its input tokens, including cache reads and cache writes. Each
/// request is priced on its own". So the card is chosen per turn, by [`long_prompt`], never per
/// day or per model; a [`Cell`] holds the turns of one card.
const PROMPT_PRICED: &[(&str, u64, Price, Price)] =
    &[("claude-haiku-5-5", 100_000, HAIKU_5_5, HAIKU_5_5_LONG)];

const HAIKU_5_5: Price = Price {
    input: 0.1,
    output: 0.5,
    cache_read: 0.01,
    cache_write_5m: 0.125,
    cache_write_1h: 0.2,
};
const HAIKU_5_5_LONG: Price = Price {
    input: 0.5,
    output: 2.5,
    cache_read: 0.05,
    cache_write_5m: 0.625,
    cache_write_1h: 1.0,
};

/// Is `model` the model a table row names: that name exactly, or that name and a snapshot date?
///
/// The fleet has carried `claude-haiku-4-5-20251001` beside `claude-haiku-4-5`, and a dated
/// snapshot of a model is that model at that model's price. Nothing else counts: `claude-fable-5-2`
/// is not `claude-fable-5`, nor `claude-opus-50` `claude-opus-5`. Records carry the Claude API's
/// ids only; no transcript on this fleet has held a provider form such as `…@20250929` or
/// `anthropic.…-v1:0`, so none is read as one.
fn names(model: &str, row: &str) -> bool {
    match model.strip_prefix(row) {
        Some("") => true,
        Some(rest) => rest.strip_prefix('-').is_some_and(|date| {
            date.len() == 8 && chrono::NaiveDate::parse_from_str(date, "%Y%m%d").is_ok()
        }),
        None => false,
    }
}

/// Does this request pay `model`'s higher card? Only for a model in [`PROMPT_PRICED`], when its
/// prompt (input, cache read and cache write together) is over that model's threshold.
pub fn long_prompt(model: &str, tokens: &Tokens) -> bool {
    PROMPT_PRICED.iter().any(|(m, up_to, ..)| {
        names(model, m) && tokens.input + tokens.cache_read + tokens.cache_write > *up_to
    })
}

/// The price for a model id, or `None` if the table does not know it.
///
/// `long` is [`long_prompt`] of the turns being priced, and only a model in [`PROMPT_PRICED`] reads
/// it. A model id is a row's only as [`names`] says: exactly, or as a dated snapshot of it.
pub fn price_of(model: &str, long: bool) -> Option<Price> {
    if let Some((.., short, longer)) = PROMPT_PRICED.iter().find(|(m, ..)| names(model, m)) {
        return Some(if long { *longer } else { *short });
    }
    PRICES
        .iter()
        .find(|(m, _)| names(model, m))
        .map(|(_, p)| *p)
}

// ─────────────────────────────── the shape that leaves ───────────────────────────────

/// Token counts. Every field is a count; none of them can hold text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    /// `cache_creation_input_tokens`, the figure the record reports as its own total.
    pub cache_write: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
}

impl Tokens {
    fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.cache_write_5m += o.cache_write_5m;
        self.cache_write_1h += o.cache_write_1h;
    }

    /// Input + output + cache read + cache write, which is what "tokens" means on the page.
    ///
    /// The TTL split is *not* added on top: `cache_write_5m` and `cache_write_1h` partition
    /// `cache_write`, they do not extend it.
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    /// Cache-write tokens the record totalled but did not attribute to a TTL.
    ///
    /// Zero for all but nine records fleet-wide (3,773 tokens on `claude-opus-5`), where
    /// `cache_creation`'s two fields do not sum to `cache_creation_input_tokens`. Priced at the 5m
    /// rate — the cheaper of the two, so an unattributable token cannot inflate a bill — and counted
    /// in [`Notes::cache_write_unattributed`].
    fn unattributed_write(&self) -> u64 {
        self.cache_write
            .saturating_sub(self.cache_write_5m + self.cache_write_1h)
    }

    fn cost(&self, p: &Price) -> f64 {
        let m = 1_000_000.0;
        (self.input as f64 * p.input
            + self.output as f64 * p.output
            + self.cache_read as f64 * p.cache_read
            + self.cache_write_5m as f64 * p.cache_write_5m
            + self.cache_write_1h as f64 * p.cache_write_1h
            + self.unattributed_write() as f64 * p.cache_write_5m)
            / m
    }
}

/// Fleet-wide totals.
///
/// `cost` is the cost of the **priced** models only. Anything the table did not know is in
/// [`UsageReport::unpriced`] and contributes nothing here, by design.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    pub cost: f64,
    pub tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
}

/// A model the price table did not know, with what it would have cost had anyone known.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UnpricedModel {
    pub model: String,
    pub tokens: u64,
    pub records: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BoxRow {
    #[serde(rename = "box")]
    pub name: String,
    pub cost: f64,
    pub tokens: u64,
    /// Distinct days on which this box made a call.
    pub days: u64,
    pub first: String,
    pub last: String,
    /// Cost per model, for the models this box used.
    pub models: BTreeMap<String, f64>,
    /// How this box's spend is spread across its sessions (SKEIN-838).
    #[serde(default)]
    pub sessions: SessionStats,
}

/// How spend is spread across sessions: the one shape a total hides (SKEIN-838).
///
/// A session is one conversation with its subagents, [`session_key`]. Its cost is its turns' cost
/// inside the report's period, priced models only, as [`Totals::cost`] is. The quantiles are of
/// those per-session costs: `median` is the middle one, or the mean of the middle two for an even
/// count; `p90` is the nearest rank, the cost at position ⌈0.9 × count⌉ in ascending order; and
/// `top_share` is the costliest session's share of the sum, from 0 to 1.
///
/// Every figure is `None` when there is no session to describe, and `top_share` is `None` too when
/// the sessions cost nothing between them, since a share of nothing is not a number.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionStats {
    pub count: u64,
    pub median: Option<f64>,
    pub mean: Option<f64>,
    pub p90: Option<f64>,
    pub top_share: Option<f64>,
}

impl SessionStats {
    /// The distribution of `costs`, one per session, in any order.
    pub fn of(mut costs: Vec<f64>) -> SessionStats {
        let n = costs.len();
        if n == 0 {
            return SessionStats::default();
        }
        costs.sort_by(f64::total_cmp);
        let sum: f64 = costs.iter().sum();
        let median = if n % 2 == 1 {
            costs[n / 2]
        } else {
            (costs[n / 2 - 1] + costs[n / 2]) / 2.0
        };
        // Nearest rank: the smallest cost at or below which at least 90% of the sessions fall.
        let rank = (n * 9).div_ceil(10).max(1);
        SessionStats {
            count: n as u64,
            median: Some(median),
            mean: Some(sum / n as f64),
            p90: Some(costs[rank - 1]),
            top_share: (sum > 0.0).then(|| costs[n - 1] / sum),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonthRow {
    pub month: String,
    pub cost: f64,
    pub tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DayRow {
    pub day: String,
    pub cost: f64,
    pub by_box: BTreeMap<String, f64>,
    /// Each box's tokens that day, beside its cost in [`by_box`](Self::by_box): what
    /// [`box_spend`] tells a box of its own day (SKEIN-1384).
    #[serde(default)]
    pub box_tokens: BTreeMap<String, BoxDay>,
}

/// One box's tokens on one day. Counts and a flag; nothing here can hold text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxDay {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The box used a model [`price_of`] does not know that day, so its cost that day is short by
    /// that model's share.
    #[serde(default)]
    pub unpriced: bool,
}

/// Days in a box's week: today and the six UTC days before it.
pub const WEEK_DAYS: i64 = 7;

/// One window of a box's own spend: the cost of its priced models and its four token counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SpendWindow {
    pub cost: f64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl SpendWindow {
    fn add(&mut self, cost: f64, t: &BoxDay) {
        self.cost += cost;
        self.input += t.input;
        self.output += t.output;
        self.cache_read += t.cache_read;
        self.cache_write += t.cache_write;
    }
}

/// What one box is told of its own spend, in `<box_state>/signals/usage.json` (SKEIN-1384).
///
/// **That box's figure and no other's**, not even another box of the same repo: every number is
/// read from the box's own cell of [`DayRow::by_box`] and [`DayRow::box_tokens`], the cells the
/// cockpit's per-box figures are summed from. Counts only, like [`UsageReport`]; the dollar figure
/// is what the same tokens would cost at the API's list prices, not what the fleet's login is
/// charged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BoxSpend {
    /// When the transcripts behind these figures were read, [`UsageReport::read_at`].
    pub at: String,
    pub prices_as_of: String,
    /// The UTC day of [`at`](Self::at).
    pub today: SpendWindow,
    /// Today and the six UTC days before it.
    pub week: SpendWindow,
    /// Something this box used in the week has no price, so the costs are short by its share.
    pub unpriced: bool,
}

/// Box `name`'s own spend today and over its last [`WEEK_DAYS`] UTC days, as of `report.read_at`.
///
/// Zeros for a box the report has no turn of. A report whose `read_at` does not parse has no
/// "today", and is answered with zeros rather than with a guess at the day.
pub fn box_spend(report: &UsageReport, name: &str) -> BoxSpend {
    let mut out = BoxSpend {
        at: report.read_at.clone(),
        prices_as_of: report.prices_as_of.clone(),
        ..Default::default()
    };
    let Some(today) = chrono::DateTime::parse_from_rfc3339(&report.read_at)
        .ok()
        .map(|d| d.with_timezone(&chrono::Utc).date_naive())
    else {
        return out;
    };
    for row in &report.daily {
        let Ok(day) = chrono::NaiveDate::parse_from_str(&row.day, "%Y-%m-%d") else {
            continue;
        };
        let back = (today - day).num_days();
        // A day after `read_at` is a record stamped ahead of the clock that read it: not today's.
        if back < 0 {
            continue;
        }
        if back < WEEK_DAYS {
            let cost = row.by_box.get(name).copied().unwrap_or(0.0);
            let tokens = row.box_tokens.get(name).copied().unwrap_or_default();
            out.week.add(cost, &tokens);
            out.unpriced |= tokens.unpriced;
            if back == 0 {
                out.today.add(cost, &tokens);
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelRow {
    pub model: String,
    pub cost: f64,
    pub tokens: u64,
    /// False when this row's tokens are also in [`UsageReport::unpriced`] and its cost is therefore
    /// zero because nothing knew the rate — not because the model was free.
    pub priced: bool,
}

/// What the scan could not do, counted rather than swallowed.
///
/// Every field here is a way the answer could be wrong, made visible. A reader that ignores them
/// gets the same number it would have got anyway; a reader that checks them can tell a clean scan
/// from one that skipped 400 unreadable files.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Notes {
    pub unreadable_files: u64,
    pub unparsable_lines: u64,
    /// Lines longer than the most one line may hold, passed over unread. See `LINE_CAP`.
    #[serde(default)]
    pub oversized_lines: u64,
    pub undated_records: u64,
    pub synthetic_records: u64,
    /// Records dropped because a copy of the same `(message.id, requestId)` was kept.
    pub duplicates_collapsed: u64,
    /// Records whose top-level usage is all zero while `iterations[]` is not. See the module note.
    pub iteration_only_records: u64,
    /// Cache-write tokens that no TTL claimed. See [`Tokens::unattributed_write`].
    pub cache_write_unattributed: u64,
}

impl Notes {
    fn add(&mut self, o: &Notes) {
        self.unreadable_files += o.unreadable_files;
        self.unparsable_lines += o.unparsable_lines;
        self.oversized_lines += o.oversized_lines;
        self.undated_records += o.undated_records;
        self.synthetic_records += o.synthetic_records;
        self.duplicates_collapsed += o.duplicates_collapsed;
        self.iteration_only_records += o.iteration_only_records;
        self.cache_write_unattributed += o.cache_write_unattributed;
    }
}

/// The whole answer, and the only thing that crosses out of this module.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    pub prices_as_of: String,
    /// When the transcripts were last actually read, RFC3339 UTC. Not when this struct was handed
    /// out — a page that renders `read_at` is telling the truth about its age either way.
    pub read_at: String,
    /// Whether [`read_at`](Self::read_at) is within the caller's freshness window.
    pub fresh: bool,
    pub age_secs: u64,
    pub boxes_read: usize,
    pub transcripts_read: usize,
    pub bytes_read: u64,
    pub totals: Totals,
    pub unpriced: Vec<UnpricedModel>,
    pub boxes: Vec<BoxRow>,
    pub months: Vec<MonthRow>,
    pub daily: Vec<DayRow>,
    pub models: Vec<ModelRow>,
    pub notes: Notes,
    /// How the period's spend is spread across every session in the fleet. Each box's own is on
    /// its [`BoxRow`].
    #[serde(default)]
    pub sessions: SessionStats,
    /// The first UTC day every figure above is restricted to, `None` for no lower bound.
    #[serde(default)]
    pub from: Option<String>,
    /// The last UTC day, inclusive, `None` for no upper bound.
    #[serde(default)]
    pub to: Option<String>,
    /// What every figure above is summed from: one cell per UTC day × box × session × model,
    /// inside [`from`](Self::from)..=[`to`](Self::to). [`UsageReport::within`] re-derives the rest
    /// from these alone, so any period is a sum over them rather than a second reading.
    #[serde(default)]
    pub cells: Vec<Cell>,
}

/// One UTC day of one box's work in one session on one model (SKEIN-1622, SKEIN-838).
///
/// Counts, ids, names and a date; nothing here can hold text from a record.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub day: String,
    /// The box whose work this was.
    #[serde(rename = "box")]
    pub name: String,
    /// The repo the box belongs to, [`repo_of_box`]; `None` for a box no registered repo claims.
    pub repo: Option<String>,
    /// The session, [`session_key`] as 16 hex digits: which cells are one session's, and nothing
    /// more.
    #[serde(default)]
    pub session: String,
    pub model: String,
    /// Whether these turns paid the model's higher card, [`long_prompt`]. Always false for a
    /// model with one card; a Claude Haiku 5.5 day's turns over 100,000 prompt tokens are a cell
    /// apart from its shorter ones.
    #[serde(default)]
    pub long_prompt: bool,
    pub tokens: Tokens,
    /// What these tokens cost at [`PRICES_AS_OF`]; zero for a model [`price_of`] does not know.
    /// Worked out each time a report is built, never read back from a stored one.
    pub cost: f64,
    /// Distinct requests.
    pub turns: u64,
}

/// A span of UTC days, both ends inclusive, either end open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Period {
    pub from: Option<String>,
    pub to: Option<String>,
}

impl Period {
    /// `from` and `to` as `YYYY-MM-DD`. An empty value is no bound; anything else that is not a
    /// calendar date, or a `from` after `to`, is refused rather than read as no bound.
    pub fn parse(from: Option<&str>, to: Option<&str>) -> Result<Period, String> {
        let day = |what: &str, v: Option<&str>| -> Result<Option<String>, String> {
            match v.map(str::trim) {
                None | Some("") => Ok(None),
                Some(v) => chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d")
                    .map(|d| Some(d.format("%Y-%m-%d").to_string()))
                    .map_err(|_| format!("{what} must be a UTC day as YYYY-MM-DD, not {v:?}")),
            }
        };
        let period = Period {
            from: day("from", from)?,
            to: day("to", to)?,
        };
        if let (Some(f), Some(t)) = (&period.from, &period.to) {
            if f > t {
                return Err(format!("from ({f}) is after to ({t})"));
            }
        }
        Ok(period)
    }

    fn holds(&self, day: &str) -> bool {
        self.from.as_deref().is_none_or(|f| day >= f) && self.to.as_deref().is_none_or(|t| day <= t)
    }
}

/// The repo a box belongs to, by id.
///
/// **The one place this is decided.** The repo recorded when the box was made
/// ([`crate::fleet::made_in_repo`]: its declared record, else the copy in its state directory, which
/// outlives a destroy — and a destroyed box's spend is still on the books), else, for a box made
/// before the record existed, the name's prefix through [`crate::repos::repo_for_box`].
fn repo_of_box(name: &str) -> Option<String> {
    crate::fleet::made_in_repo(name).or_else(|| crate::repos::repo_for_box(name).map(|r| r.id))
}

/// What the reading itself was, as opposed to what it found: none of it depends on the period.
struct Scan {
    notes: Notes,
    boxes_read: usize,
    transcripts_read: usize,
    bytes_read: u64,
    read_at: String,
}

impl UsageReport {
    /// This report with every figure restricted to `period`, summed again from its cells.
    ///
    /// A period wider than the report's own is cut to it: the cells outside it are not here to
    /// add back. The facts about the reading — what was read, when, and what could not be — are
    /// kept as they are.
    pub fn within(&self, period: &Period) -> UsageReport {
        let narrower =
            |mine: &Option<String>, asked: &Option<String>, later: bool| match (mine, asked) {
                (Some(m), Some(a)) => Some(if (a > m) == later {
                    a.clone()
                } else {
                    m.clone()
                }),
                (m, a) => m.clone().or_else(|| a.clone()),
            };
        let period = Period {
            from: narrower(&self.from, &period.from, true),
            to: narrower(&self.to, &period.to, false),
        };
        let scan = Scan {
            notes: self.notes.clone(),
            boxes_read: self.boxes_read,
            transcripts_read: self.transcripts_read,
            bytes_read: self.bytes_read,
            read_at: self.read_at.clone(),
        };
        let mut out = summarise(self.cells.clone(), scan, &period);
        out.fresh = self.fresh;
        out.age_secs = self.age_secs;
        out
    }
}

// ─────────────────────────────── parsing ───────────────────────────────

/// One billable turn, after duplicates have been resolved.
#[derive(Debug, Clone, PartialEq)]
struct Turn {
    /// `(message.id, requestId)`, hashed. See [`dedup_key`].
    key: u64,
    model: String,
    /// `YYYY-MM-DD`, UTC.
    day: String,
    tokens: Tokens,
    /// The session this turn was spent in, [`session_key`] of its transcript's path; 0 until the
    /// caller that knows the path sets it.
    session: u64,
}

impl Turn {
    /// Does `self` replace `other` as the copy of this request that gets counted?
    ///
    /// Greater `output_tokens` wins, because duplicates are streamed partials of one response and
    /// the last one written is the complete one. Deliberately a total order on a value rather than
    /// "whichever was read last": directory iteration order is not defined, and a rule that depends
    /// on it gives a different total on a different filesystem.
    ///
    /// Equal output is broken by the smaller [`Turn::session`], for the same reason: a request copied
    /// into a second session's transcript (resuming one copies the records so far) is the same
    /// request in two files, and which session it is filed under must not depend on read order. It
    /// changes no token count, since the two copies are equal.
    fn supersedes(&self, other: &Turn) -> bool {
        self.tokens.output > other.tokens.output
            || (self.tokens.output == other.tokens.output && self.session < other.session)
    }
}

/// FNV-1a, written out rather than taken from `DefaultHasher`.
///
/// The hash is *stored*, in the cache, so it has to mean the same thing in the binary that reads the
/// cache as in the one that wrote it. `DefaultHasher`'s output is explicitly not guaranteed stable
/// across Rust releases, which would turn a toolchain bump into a silently wrong tally rather than
/// an error.
fn fnv1a(parts: [&str; 2]) -> u64 {
    let mut h = FNV_OFFSET;
    for (i, s) in parts.iter().enumerate() {
        if i > 0 {
            h = fnv1a_byte(h, 0xff);
        }
        h = fnv1a_bytes(h, s.as_bytes());
    }
    h
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a_byte(h: u64, b: u8) -> u64 {
    (h ^ b as u64).wrapping_mul(FNV_PRIME)
}

fn fnv1a_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h = fnv1a_byte(h, *b);
    }
    h
}

/// A stable, non-reversing name for a box, for use in anything that gets committed.
///
/// A box name is fleet residue: `tools/residue-check.py` fails the build when one appears in the
/// tree, because the owner's decision was that no real box name of any kind stays here (SKEIN-629).
/// The oracle fixture in `tests/usage.rs` still has to say *which* box each row of known-good
/// numbers belongs to, so it says this instead — and the test, which is reading a real fleet
/// directory when it runs, prints the box's actual name in any discrepancy. The repository learns
/// nothing; the failure message loses nothing.
pub fn box_key(name: &str) -> String {
    format!("{:016x}", fnv1a_bytes(FNV_OFFSET, name.as_bytes()))
}

/// The identity of a request: `message.id` and `requestId` together.
///
/// Neither alone is enough in principle, though on this fleet either would do — all 182,131 keys
/// agree whichever half you drop. `uuid` is *not* usable: it is per *record*, so every streamed
/// partial has its own and nothing dedups at all (it read 2.07× the true token count when tried).
fn dedup_key(message_id: &str, request_id: &str) -> u64 {
    fnv1a([message_id, request_id])
}

/// The session a transcript belongs to, hashed: the first path component under the project
/// directory, `.jsonl` taken off.
///
/// That is `<session-uuid>` for both shapes in the module's tree — the conversation
/// `<slug>/<session-uuid>.jsonl` and its subagents' `<slug>/<session-uuid>/subagents/agent-*.jsonl` —
/// so a session's subagent spend is the session's. Read from the path rather than from a record's
/// `sessionId` so that it needs nothing the digests do not already key on: on this box on
/// 2026-12-14, all 252,829 assistant records carried a `sessionId` equal to that component.
///
/// Hashed rather than spelled, like [`box_key`]: the report needs to tell sessions apart, not to
/// name them. Never 0, which is a [`Turn`] not yet given one.
fn session_key(projects: &Path, transcript: &Path) -> u64 {
    let rel = transcript.strip_prefix(projects).unwrap_or(transcript);
    let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy());
    let first = parts.next().unwrap_or_default();
    let component = parts.next().unwrap_or(first);
    let named: &str = component.strip_suffix(".jsonl").unwrap_or(&component);
    fnv1a_bytes(FNV_OFFSET, named.as_bytes()).max(1)
}

fn num(v: Option<&serde_json::Value>) -> u64 {
    v.and_then(|v| v.as_u64()).unwrap_or(0)
}

/// Pull the billable turn out of one transcript line, or say why there is none.
fn parse_line(line: &str, notes: &mut Notes) -> Option<Turn> {
    let v: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => {
            notes.unparsable_lines += 1;
            return None;
        }
    };
    turn_of(&v, notes)
}

/// [`parse_line`] after the JSON parse, for a reader that needs the rest of the record too:
/// [`counterfactual`] reads the tool calls on the same line, and parsing it twice would double the
/// cost of a scan whose cost is the reason this module has a cache.
fn turn_of(v: &serde_json::Value, notes: &mut Notes) -> Option<Turn> {
    if v.get("type").and_then(|t| t.as_str()) != Some("assistant") {
        return None;
    }
    let msg = v.get("message")?;
    let usage = msg.get("usage")?;
    if !usage.is_object() {
        return None;
    }
    let model = msg.get("model").and_then(|m| m.as_str()).unwrap_or("");
    // `<synthetic>` is skein's own injected turn, not an API call. Always zero tokens.
    if model.is_empty() || model == "<synthetic>" {
        notes.synthetic_records += 1;
        return None;
    }

    let cc = usage.get("cache_creation");
    let mut tokens = Tokens {
        input: num(usage.get("input_tokens")),
        output: num(usage.get("output_tokens")),
        cache_read: num(usage.get("cache_read_input_tokens")),
        cache_write: num(usage.get("cache_creation_input_tokens")),
        cache_write_5m: num(cc.and_then(|c| c.get("ephemeral_5m_input_tokens"))),
        cache_write_1h: num(cc.and_then(|c| c.get("ephemeral_1h_input_tokens"))),
    };
    notes.cache_write_unattributed += tokens.unattributed_write();

    // The nine records whose top level is zeroed while `iterations[]` is not. Counted, and left
    // alone: reading the array instead would disagree with every other record in the file, and the
    // known-good totals this module is checked against are the top level's.
    if tokens.total() == 0 {
        if let Some(iters) = usage.get("iterations").and_then(|i| i.as_array()) {
            let any = iters.iter().any(|i| {
                num(i.get("input_tokens"))
                    + num(i.get("output_tokens"))
                    + num(i.get("cache_read_input_tokens"))
                    + num(i.get("cache_creation_input_tokens"))
                    > 0
            });
            if any {
                notes.iteration_only_records += 1;
            }
        }
    }
    // The TTL split partitions the total; it can never exceed it.
    if tokens.cache_write_5m + tokens.cache_write_1h > tokens.cache_write {
        tokens.cache_write = tokens.cache_write_5m + tokens.cache_write_1h;
    }

    let stamp = v.get("timestamp").and_then(|t| t.as_str());
    let day = match stamp.and_then(utc_day) {
        Some(d) => d,
        None => {
            notes.undated_records += 1;
            return None;
        }
    };
    let message_id = msg.get("id").and_then(|i| i.as_str()).unwrap_or("");
    let request_id = v.get("requestId").and_then(|i| i.as_str()).unwrap_or("");
    Some(Turn {
        key: dedup_key(message_id, request_id),
        model: model.to_string(),
        day,
        tokens,
        session: 0,
    })
}

/// `YYYY-MM-DD` in UTC, from an RFC3339 timestamp.
///
/// Parsed rather than sliced. Every timestamp on this fleet ends in `Z`, so slicing would agree
/// today — and would put a record an hour into the wrong day, silently, the first time one carried
/// an offset instead. Bucketing in UTC is not an assumption: bucketing this fleet's records in seven
/// other zones was tried against known-good daily totals and every one of them was worse.
fn utc_day(ts: &str) -> Option<String> {
    let parsed = chrono::DateTime::parse_from_rfc3339(ts).ok()?;
    Some(
        parsed
            .with_timezone(&chrono::Utc)
            .format("%Y-%m-%d")
            .to_string(),
    )
}

/// Every `*.jsonl` at any depth under `root`, with its length and mtime.
///
/// Recursive, unlike [`crate::transcript`]'s two-level walk, and that is the whole difference
/// between counting a third of the fleet's spend and counting all of it: subagent transcripts live
/// at `<session>/subagents/agent-*.jsonl`, one level deeper than the conversation.
fn walk_jsonl(root: &Path, out: &mut Vec<(PathBuf, u64, u128)>, notes: &mut Notes) {
    let entries = match std::fs::read_dir(root) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            notes.unreadable_files += 1;
            continue;
        };
        // `DirEntry::metadata` does not follow a link, so a link here is neither: a box's
        // `claude-projects/` is the box's to write, and a link or a FIFO named `*.jsonl` is not a
        // transcript (SKEIN-1257).
        if meta.is_dir() {
            walk_jsonl(&path, out, notes);
        } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.push((path, meta.len(), mtime));
        }
    }
}

/// The longest single line a scan holds, in bytes. A line past it is passed over without being
/// held, and counted in [`Notes::oversized_lines`].
///
/// **A transcript is read a line at a time, so no file is too large to count** (SKEIN-1846). Until
/// then it was read whole and refused past 512 MB, and the refusal surfaced only as
/// `notes.unreadable_files` in `--json`: the coordinator's own 596 MB transcript, the largest
/// spender on its box, dropped out of every total without a word in the text report.
///
/// **Why a limit on a line remains at all.** A box writes this directory, so the length of a line
/// is the box's to choose, and a file with no newline in it would otherwise be held whole — the
/// memory a whole-file read used to spend, moved one level down. The longest line in any
/// transcript on this box on 2026-12-14 was 1,149,285 bytes, so 64 MiB is over fifty times what a
/// real record needs and still a bound on what one line can cost.
const LINE_CAP: usize = 64 << 20;

/// One transcript, read a line at a time with one line held.
///
/// Generic over the reader so that a test can hand it a string ([`Lines::new`] over
/// `body.as_bytes()`) and drive the same per-line rules a file goes through.
pub(crate) struct Lines<R> {
    reader: R,
    buf: Vec<u8>,
    cap: usize,
    /// Lines passed over for being longer than `cap`, in this file.
    pub(crate) over: u64,
}

impl Lines<std::io::BufReader<std::io::Take<std::fs::File>>> {
    /// Open the transcript at `path` through [`crate::boxfile`]: the box writes this directory,
    /// and a FIFO here parked the scan while it held the scan lock, so every `/api/usage` behind
    /// it waited too (SKEIN-1257).
    ///
    /// Read only to the length the file had when it was opened. A conversation still being
    /// written grows while it is read, and a read that chased its end could go on as long as the
    /// box kept writing; what was appended after the open is the next refresh's to count.
    ///
    /// `cap` is the longest line held: [`LINE_CAP`] everywhere but a test, which passes a small
    /// one so that a file several times its size takes kilobytes to write rather than 64 MiB.
    pub(crate) fn open(path: &Path, cap: usize) -> std::io::Result<Self> {
        use std::io::Read;
        let (file, meta) = crate::boxfile::open(path)?;
        let reader = std::io::BufReader::with_capacity(1 << 20, file.take(meta.len()));
        Ok(Lines {
            cap,
            ..Lines::new(reader)
        })
    }
}

impl<R: std::io::BufRead> Lines<R> {
    pub(crate) fn new(reader: R) -> Self {
        Lines {
            reader,
            buf: Vec::new(),
            cap: LINE_CAP,
            over: 0,
        }
    }

    /// The next non-blank line, trimmed, or `None` at the end of the file.
    ///
    /// A line over the limit is skipped and counted in [`Notes::oversized_lines`]; a line that is
    /// not UTF-8 is counted in [`Notes::unparsable_lines`]. Neither ends the file, as a bad line
    /// did not when the file was read whole — except that invalid UTF-8 anywhere used to cost the
    /// whole file, and now costs only its own line.
    pub(crate) fn next_line(&mut self, notes: &mut Notes) -> std::io::Result<Option<&str>> {
        let Some(range) = self.fill(notes)? else {
            return Ok(None);
        };
        // `fill` checked these bytes are UTF-8, so this cannot fail; the check is repeated rather
        // than skipped with `unsafe`, at the cost of reading one line twice.
        Ok(std::str::from_utf8(&self.buf[range]).ok())
    }

    /// Read lines into `buf` until one is worth returning, and say which bytes of it are.
    fn fill(&mut self, notes: &mut Notes) -> std::io::Result<Option<std::ops::Range<usize>>> {
        use std::io::{BufRead, Read};
        loop {
            self.buf.clear();
            let read = (&mut self.reader)
                .take(self.cap as u64 + 1)
                .read_until(b'\n', &mut self.buf)?;
            if read == 0 {
                return Ok(None);
            }
            if self.buf.last() != Some(&b'\n') && self.buf.len() > self.cap {
                // The rest of this line, up to and including its newline, passed over unheld.
                self.reader.skip_until(b'\n')?;
                self.over += 1;
                notes.oversized_lines += 1;
                continue;
            }
            let Ok(text) = std::str::from_utf8(&self.buf) else {
                notes.unparsable_lines += 1;
                continue;
            };
            let line = text.trim();
            if line.is_empty() {
                continue;
            }
            let start = line.as_ptr() as usize - text.as_ptr() as usize;
            return Ok(Some(start..start + line.len()));
        }
    }
}

/// Parse one transcript into its distinct turns, resolving duplicates within the file. `cap` is
/// the longest line held, [`LINE_CAP`] outside a test.
fn scan_file(path: &Path, cap: usize, notes: &mut Notes) -> Vec<Turn> {
    let mut lines = match Lines::open(path, cap) {
        Ok(l) => l,
        Err(_) => {
            notes.unreadable_files += 1;
            return Vec::new();
        }
    };
    let mut by_key: HashMap<u64, Turn> = HashMap::new();
    loop {
        let line = match lines.next_line(notes) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            // A read that fails part way counts the file as unreadable, as a failed whole-file
            // read did, rather than as the turns before the failure.
            Err(_) => {
                notes.unreadable_files += 1;
                return Vec::new();
            }
        };
        let Some(turn) = parse_line(line, notes) else {
            continue;
        };
        merge_turn(&mut by_key, turn, notes);
    }
    by_key.into_values().collect()
}

fn merge_turn(into: &mut HashMap<u64, Turn>, turn: Turn, notes: &mut Notes) {
    match into.get_mut(&turn.key) {
        Some(existing) => {
            notes.duplicates_collapsed += 1;
            if turn.supersedes(existing) {
                *existing = turn;
            }
        }
        None => {
            into.insert(turn.key, turn);
        }
    }
}

// ─────────────────────────────── the cache ───────────────────────────────

/// One deduplicated request, as stored.
///
/// The fields, in order: key, model index, day index, input, output, cache_read, cache_write,
/// cache_write_5m, cache_write_1h.
///
/// A tuple rather than a struct with named fields, and the model and day **interned** across the
/// whole file rather than spelled per row: there is one of these per distinct request — 182,131 on
/// this fleet — and field names repeated 182,131 times were most of the file before they went.
type DigestRow = (u64, u32, u32, u64, u64, u64, u64, u64, u64);

/// One transcript's parsed turns, and the fingerprint that says whether they are still current.
///
/// **The key is `(len, mtime_ns)`**, per file. These are append-only logs written by a process that
/// is not coordinating with this one, so there is nothing to lock against and no generation counter
/// to read; length and mtime are what the filesystem will tell us for free.
///
/// **What defeats it**, in the order it is likely to matter:
///
/// * A rewrite that lands on the same length *and* the same mtime. An ordinary append moves both;
///   an editor that restores times (`rsync --times`, `touch -r`, a restore from backup) can move
///   neither. The tally then keeps a stale file's numbers until something else touches it.
/// * mtime granularity. Two writes inside one filesystem tick that leave the length unchanged are
///   one event as far as this is concerned. Nanoseconds are recorded, so this needs a filesystem
///   that does not provide them.
/// * **Not** "the file only ever grows" — nothing in Claude Code promises it, and a scheme keyed on
///   length *alone* would be wrong for as long as a rewritten file stayed the same size. No rewrite
///   has been seen on this fleet, though. The loss once read as one (SKEIN-843: two days gone from
///   a box between 02:56 and 04:00 on 2026-09-12) was Claude Code's own `cleanupPeriodDays` sweep,
///   default 30, which at 03:12:03 deleted whole session files last written before 2026-08-13
///   03:12; the 114 MB transcript it was blamed on is in append order and still holds every
///   record it ever had for those days.
/// * **A file that is gone takes its turns with it.** The digests are rebuilt from the files that
///   are there, so once that sweep deletes a session, its spend leaves the tally too.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileDigest {
    len: u64,
    mtime_ns: u128,
    rows: Vec<DigestRow>,
    notes: Notes,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Cache {
    /// Bumped when the parse changes meaning, which throws every digest away rather than mixing two
    /// readings of the same bytes.
    version: u32,
    read_at_unix: u64,
    models: Vec<String>,
    days: Vec<String>,
    /// Keyed by box name, then by the transcript's path.
    files: BTreeMap<String, BTreeMap<String, FileDigest>>,
}

/// The answer, on its own, in its own file.
///
/// **Split from [`Cache`] rather than being a field on it, and the reason is measured.** The digest
/// store is 10.9 MB on this fleet because it holds a row per distinct request; the report is a few
/// hundred. With the two in one file, [`cached`] — the page-load path, the one call that exists to
/// be cheap — spent 255 ms parsing every digest to reach a report at the end of them. Apart they are
/// 3 ms and nothing else changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Stored {
    version: u32,
    read_at_unix: u64,
    report: UsageReport,
}

/// Changing this discards every cached digest. Bump it whenever [`parse_line`] changes what it
/// counts — a cache half-written by the old rule and half by the new is a number nobody can defend.
/// 3 is the first that reads a transcript a line at a time (SKEIN-1846): a file a 2 had refused for
/// its size is cached as empty under its length and mtime, and would stay empty until it changed.
const CACHE_VERSION: u32 = 3;

/// The shape of `usage.json` alone, apart from [`CACHE_VERSION`] so that a new report shape costs
/// the 0.11 s re-summing of the digests rather than the 5.2 s re-reading of every transcript.
/// 3 is the first with [`UsageReport::cells`]: a report without them cannot answer for a period.
/// 4 added the pull-request readings by day (SKEIN-1630); 5 takes them and the per-reading figure
/// out again (SKEIN-1652), so a stored 4 is re-summed rather than served with fields no page reads.
/// 6 takes skein's own calls out (SKEIN-1802): no `own`, and a cell is always a box's.
/// 7 splits a cell by session and adds the session distributions (SKEIN-838). The digests did not
/// change, since a session is read from a transcript's path, so a stored 6 costs a re-sum only.
/// 8 splits a cell by rate card, [`Cell::long_prompt`] (SKEIN-1921): a stored 7's Claude Haiku 5.5
/// cells mix both cards and cannot be priced. The digests keep each turn's counts, so again a re-sum.
const REPORT_VERSION: u32 = 8;

/// The per-transcript digests. Large, and read only by [`refresh`].
fn digest_path() -> PathBuf {
    crate::config::skein_home().join("usage-digests.json")
}

/// The tally itself. Small, and the only thing [`cached`] opens.
fn report_path() -> PathBuf {
    crate::config::skein_home().join("usage.json")
}

fn load_digests() -> Option<Cache> {
    let body = std::fs::read_to_string(digest_path()).ok()?;
    let cache: Cache = serde_json::from_str(&body).ok()?;
    (cache.version == CACHE_VERSION).then_some(cache)
}

fn load_stored() -> Option<Stored> {
    let body = std::fs::read_to_string(report_path()).ok()?;
    let stored: Stored = serde_json::from_str(&body).ok()?;
    (stored.version == REPORT_VERSION).then_some(stored)
}

/// Write via a same-directory temp and a rename.
///
/// A reader sees the whole previous tally or the whole new one, never a half-written file, and a
/// crash mid-write costs a rescan rather than the cache. The report is written **after** the
/// digests: the failure that leaves a fresh report beside stale digests would have the page showing
/// numbers no later refresh could reproduce, while the other order only costs one extra scan.
fn write_json<T: Serialize>(path: PathBuf, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let body =
        serde_json::to_string(value).map_err(|e| format!("serialise {}: {e}", path.display()))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename into {}: {e}", path.display()))
}

// ─────────────────────────────── the scan ───────────────────────────────

/// Every `(month, model)` cell under one box's `claude-projects` directory.
///
/// The same walk, parse and duplicate rule [`refresh`] uses, stopping one step before aggregation
/// and before the cache — which is what makes it the seam the oracle comparison drives. A test that
/// compared [`UsageReport`] instead would be comparing this module's arithmetic as well as its
/// reading, and could not say which of the two was wrong.
pub fn cells_for(projects: &Path) -> (BTreeMap<(String, String), Tokens>, Notes) {
    let mut notes = Notes::default();
    let mut files = Vec::new();
    walk_jsonl(projects, &mut files, &mut notes);
    let mut turns: HashMap<u64, Turn> = HashMap::new();
    for (path, _, _) in &files {
        for turn in scan_file(path, LINE_CAP, &mut notes) {
            merge_turn(&mut turns, turn, &mut Notes::default());
        }
    }
    let mut cells: BTreeMap<(String, String), Tokens> = BTreeMap::new();
    for turn in turns.values() {
        cells
            .entry((turn.day[..7].to_string(), turn.model.clone()))
            .or_default()
            .add(&turn.tokens);
    }
    (cells, notes)
}

/// `(file count, total bytes, newest mtime in whole seconds)` for one box's transcripts.
///
/// Three numbers, and deliberately no paths: this is recorded in a committed fixture so a test can
/// tell "the reader is wrong" from "the bytes moved since the known-good tally was taken", and a
/// path list would put the owner's directory names in the repository to do it.
///
/// **Seconds, not the nanoseconds the cache key uses**, and the difference is deliberate. The cache
/// compares a value this process read against a value this process wrote, so it can afford to be
/// exact. This is compared against a number recorded by a different tool at a different time, and
/// the newest mtime across a whole box was observed shifting by a few microseconds between two
/// readings of a directory whose file count and total size had not moved at all. Whatever produces
/// that, it is not an edit — and at nanosecond granularity it silently pushed three boxes out of
/// the comparison, which is the failure a test like this cannot afford: it does not go red, it
/// quietly checks less. A real change to a transcript moves the length.
pub fn fingerprint(projects: &Path) -> (u64, u64, u64) {
    let mut files = Vec::new();
    let mut notes = Notes::default();
    walk_jsonl(projects, &mut files, &mut notes);
    let bytes = files.iter().map(|(_, len, _)| *len).sum();
    let newest = files.iter().map(|(_, _, m)| *m).max().unwrap_or(0);
    (files.len() as u64, bytes, (newest / 1_000_000_000) as u64)
}

/// Where each box's transcripts live: `box_state(name)/claude-projects`.
fn box_roots() -> Vec<(String, PathBuf)> {
    let root = PathBuf::from(crate::fleet::box_state_root());
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return out;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        let Some(checked) = crate::util::Name::new(&name) else {
            continue;
        };
        let projects = PathBuf::from(crate::fleet::box_state(&checked)).join("claude-projects");
        if projects.is_dir() {
            out.push((name, projects));
        }
    }
    out.sort();
    out
}

/// Re-read the fleet, reusing every transcript whose length and mtime have not moved.
///
/// This is the only function that opens a transcript. See the module's cost table before calling it
/// from anything a person is waiting on.
pub fn refresh() -> Result<UsageReport, String> {
    let previous = load_digests().unwrap_or_default();
    let mut cache = Cache {
        version: CACHE_VERSION,
        models: previous.models.clone(),
        days: previous.days.clone(),
        ..Default::default()
    };
    let mut model_ids: HashMap<String, u32> = cache
        .models
        .iter()
        .enumerate()
        .map(|(i, m)| (m.clone(), i as u32))
        .collect();
    let mut day_ids: HashMap<String, u32> = cache
        .days
        .iter()
        .enumerate()
        .map(|(i, d)| (d.clone(), i as u32))
        .collect();

    let mut notes = Notes::default();
    let mut transcripts = 0usize;
    let mut bytes = 0u64;
    // Box -> the distinct turns it made. Dedup is fleet-global per box rather than per file: 12,100
    // of the 182,131 keys on this fleet appear in more than one transcript, because resuming a
    // session copies the records so far into the new file. A per-file tally would count those twice.
    let mut per_box: BTreeMap<String, HashMap<u64, Turn>> = BTreeMap::new();
    for (name, projects) in box_roots() {
        let mut files = Vec::new();
        walk_jsonl(&projects, &mut files, &mut notes);
        let empty = BTreeMap::new();
        let old = previous.files.get(&name).unwrap_or(&empty);
        let mut digests: BTreeMap<String, FileDigest> = BTreeMap::new();

        for (path, len, mtime_ns) in files {
            transcripts += 1;
            bytes += len;
            let key = path.to_string_lossy().into_owned();
            let digest = match old.get(&key) {
                Some(d) if d.len == len && d.mtime_ns == mtime_ns => d.clone(),
                _ => {
                    let mut file_notes = Notes::default();
                    let parsed = scan_file(&path, LINE_CAP, &mut file_notes);
                    let rows = parsed
                        .iter()
                        .map(|t| {
                            let next = model_ids.len() as u32;
                            let mi = *model_ids.entry(t.model.clone()).or_insert_with(|| {
                                cache.models.push(t.model.clone());
                                next
                            });
                            let next = day_ids.len() as u32;
                            let di = *day_ids.entry(t.day.clone()).or_insert_with(|| {
                                cache.days.push(t.day.clone());
                                next
                            });
                            (
                                t.key,
                                mi,
                                di,
                                t.tokens.input,
                                t.tokens.output,
                                t.tokens.cache_read,
                                t.tokens.cache_write,
                                t.tokens.cache_write_5m,
                                t.tokens.cache_write_1h,
                            )
                        })
                        .collect();
                    FileDigest {
                        len,
                        mtime_ns,
                        rows,
                        notes: file_notes,
                    }
                }
            };
            notes.add(&digest.notes);
            let session = session_key(&projects, &path);
            let turns = per_box.entry(name.clone()).or_default();
            for row in &digest.rows {
                let Some(model) = cache.models.get(row.1 as usize) else {
                    continue;
                };
                let Some(day) = cache.days.get(row.2 as usize) else {
                    continue;
                };
                let turn = Turn {
                    key: row.0,
                    model: model.clone(),
                    day: day.clone(),
                    tokens: Tokens {
                        input: row.3,
                        output: row.4,
                        cache_read: row.5,
                        cache_write: row.6,
                        cache_write_5m: row.7,
                        cache_write_1h: row.8,
                    },
                    session,
                };
                merge_turn(turns, turn, &mut Notes::default());
            }
            digests.insert(key, digest);
        }
        per_box.entry(name.clone()).or_default();
        cache.files.insert(name, digests);
    }

    let now = SystemTime::now();
    let read_at_unix = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let scan = Scan {
        notes,
        boxes_read: per_box.len(),
        transcripts_read: transcripts,
        bytes_read: bytes,
        read_at: unix_to_rfc3339(read_at_unix),
    };
    let report = summarise(cells_of(&per_box, repo_of_box), scan, &Period::default());
    cache.read_at_unix = read_at_unix;
    write_json(digest_path(), &cache)?;
    write_json(
        report_path(),
        &Stored {
            version: REPORT_VERSION,
            read_at_unix,
            report: report.clone(),
        },
    )?;
    Ok(report)
}

/// The deduplicated turns, as cells: day × box × session × model × rate card, with their full
/// counts. The card is [`long_prompt`], decided per turn here because it is the last place a turn's
/// own prompt length is known.
///
/// `repo_of` names each box's repo once; [`refresh`] passes [`repo_of_box`].
fn cells_of(
    per_box: &BTreeMap<String, HashMap<u64, Turn>>,
    repo_of: impl Fn(&str) -> Option<String>,
) -> Vec<Cell> {
    let mut cells: BTreeMap<(String, String, String, String, bool), Cell> = BTreeMap::new();
    for (name, turns) in per_box {
        if turns.is_empty() {
            continue;
        }
        let repo = repo_of(name);
        for turn in turns.values() {
            let session = format!("{:016x}", turn.session);
            let long = long_prompt(&turn.model, &turn.tokens);
            let key = (
                turn.day.clone(),
                name.clone(),
                session.clone(),
                turn.model.clone(),
                long,
            );
            let cell = cells.entry(key).or_insert_with(|| Cell {
                day: turn.day.clone(),
                name: name.clone(),
                repo: repo.clone(),
                session,
                model: turn.model.clone(),
                long_prompt: long,
                ..Default::default()
            });
            cell.tokens.add(&turn.tokens);
            cell.turns += 1;
        }
    }
    cells.into_values().collect()
}

/// Turn the deduplicated turns into the shape that leaves, over all time.
#[cfg(test)]
fn aggregate(
    per_box: &BTreeMap<String, HashMap<u64, Turn>>,
    notes: Notes,
    transcripts: usize,
    bytes: u64,
    read_at_unix: u64,
) -> UsageReport {
    let scan = Scan {
        notes,
        boxes_read: per_box.len(),
        transcripts_read: transcripts,
        bytes_read: bytes,
        read_at: unix_to_rfc3339(read_at_unix),
    };
    summarise(cells_of(per_box, |_| None), scan, &Period::default())
}

/// Every figure of the report, summed from the cells inside `period` and from nothing else.
fn summarise(cells: Vec<Cell>, scan: Scan, period: &Period) -> UsageReport {
    let mut cells: Vec<Cell> = cells.into_iter().filter(|c| period.holds(&c.day)).collect();
    let mut totals = Totals::default();
    // Model -> (tokens, requests, cost): the cost summed over its cells, since one model's cells
    // can be priced at two cards.
    let mut by_model: BTreeMap<String, (Tokens, u64, f64)> = BTreeMap::new();
    let mut by_month: BTreeMap<String, (Tokens, f64)> = BTreeMap::new();
    let mut by_day: BTreeMap<String, DayRow> = BTreeMap::new();
    let mut by_box: BTreeMap<String, (BoxRow, Tokens, BTreeMap<String, ()>)> = BTreeMap::new();
    // Box -> session -> its cost in the period.
    let mut by_session: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();

    for cell in &mut cells {
        let price = price_of(&cell.model, cell.long_prompt);
        cell.cost = price.map(|p| cell.tokens.cost(&p)).unwrap_or(0.0);
        let (cost, t) = (cell.cost, cell.tokens);
        let entry = by_model.entry(cell.model.clone()).or_default();
        entry.0.add(&t);
        entry.1 += cell.turns;
        entry.2 += cost;
        let month = by_month.entry(cell.day[..7].to_string()).or_default();
        month.0.add(&t);
        month.1 += cost;
        totals.cost += cost;
        totals.input += t.input;
        totals.output += t.output;
        totals.cache_read += t.cache_read;
        totals.cache_write += t.cache_write;
        totals.cache_write_5m += t.cache_write_5m;
        totals.cache_write_1h += t.cache_write_1h;
        totals.tokens += t.total();
        let day = by_day.entry(cell.day.clone()).or_insert_with(|| DayRow {
            day: cell.day.clone(),
            ..Default::default()
        });
        day.cost += cost;
        let name = &cell.name;
        *day.by_box.entry(name.clone()).or_default() += cost;
        let bd = day.box_tokens.entry(name.clone()).or_default();
        bd.input += t.input;
        bd.output += t.output;
        bd.cache_read += t.cache_read;
        bd.cache_write += t.cache_write;
        bd.unpriced |= price.is_none();
        let (row, tokens, days) = by_box.entry(name.clone()).or_insert_with(|| {
            let row = BoxRow {
                name: name.clone(),
                ..Default::default()
            };
            (row, Tokens::default(), BTreeMap::new())
        });
        row.cost += cost;
        *row.models.entry(cell.model.clone()).or_default() += cost;
        *by_session
            .entry(name.clone())
            .or_default()
            .entry(cell.session.clone())
            .or_default() += cost;
        tokens.add(&t);
        days.insert(cell.day.clone(), ());
    }

    let mut boxes: Vec<BoxRow> = by_box
        .into_values()
        .map(|(mut row, tokens, days)| {
            let mine = by_session.get(&row.name);
            row.sessions = SessionStats::of(
                mine.map(|s| s.values().copied().collect())
                    .unwrap_or_default(),
            );
            row.tokens = tokens.total();
            row.days = days.len() as u64;
            row.first = days.keys().next().cloned().unwrap_or_default();
            row.last = days.keys().next_back().cloned().unwrap_or_default();
            row
        })
        .collect();
    boxes.sort_by(|a, b| b.cost.total_cmp(&a.cost));

    let mut unpriced = Vec::new();
    let mut models = Vec::new();
    for (model, (tokens, records, cost)) in &by_model {
        match price_of(model, false) {
            Some(_) => models.push(ModelRow {
                model: model.clone(),
                cost: *cost,
                tokens: tokens.total(),
                priced: true,
            }),
            None => {
                unpriced.push(UnpricedModel {
                    model: model.clone(),
                    tokens: tokens.total(),
                    records: *records,
                });
                models.push(ModelRow {
                    model: model.clone(),
                    cost: 0.0,
                    tokens: tokens.total(),
                    priced: false,
                });
            }
        }
    }
    models.sort_by(|a, b| b.cost.total_cmp(&a.cost).then(a.model.cmp(&b.model)));
    unpriced.sort_by(|a, b| b.tokens.cmp(&a.tokens).then(a.model.cmp(&b.model)));

    let months = by_month
        .into_iter()
        .map(|(month, (t, cost))| MonthRow {
            cost,
            month,
            tokens: t.total(),
            input: t.input,
            output: t.output,
            cache_read: t.cache_read,
            cache_write: t.cache_write,
        })
        .collect();

    UsageReport {
        prices_as_of: PRICES_AS_OF.to_string(),
        read_at: scan.read_at,
        fresh: true,
        age_secs: 0,
        boxes_read: scan.boxes_read,
        transcripts_read: scan.transcripts_read,
        bytes_read: scan.bytes_read,
        totals,
        unpriced,
        boxes,
        months,
        daily: by_day.into_values().collect(),
        models,
        notes: scan.notes,
        sessions: SessionStats::of(
            by_session
                .values()
                .flat_map(|s| s.values().copied())
                .collect(),
        ),
        from: period.from.clone(),
        to: period.to.clone(),
        cells,
    }
}

fn unix_to_rfc3339(secs: u64) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

/// The cached tally, exactly as it was last computed. **Never opens a transcript.**
///
/// This is what a page load calls. `None` means nothing has ever been counted, which is the one
/// case where a caller has to decide between showing nothing and paying for [`refresh`].
pub fn cached() -> Option<UsageReport> {
    let stored = load_stored()?;
    let mut report = stored.report;
    report.age_secs = age_secs(stored.read_at_unix);
    report.fresh = false;
    Some(report)
}

fn age_secs(read_at_unix: u64) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs().saturating_sub(read_at_unix))
        .unwrap_or(0)
}

/// The freshness rule itself: a stored reading is served only while it is **strictly younger** than
/// the window the caller named.
///
/// Its own function because it is the smallest statement of the rule and the only piece of it a test can hold without a clock. Every
/// interesting case is an equality, and an equality against `SystemTime::now()` cannot be asserted
/// twice the same way; `the_freshness_window_excludes_its_own_boundary` asserts them all against
/// this.
///
/// **Strict, and that is the whole of SKEIN-847.** Three things follow from it, and the first is
/// the one the fleet noticed:
///
/// * `Duration::ZERO` rescans, always — not by a special case, but because nothing is younger than
///   no time at all. The review queue spelled `force` that way from SKEIN-430 and got the
///   comparison right; this module wrote the same idiom with `<=` and so served a reading taken in
///   the same whole second (`age_secs == 0`) back to the one caller that had asked for a guaranteed
///   re-read.
/// * A reading exactly `max_age` old is re-read, which is what makes the hourly ceiling the "older
///   than an hour" rule it claims to be.
/// * A window is therefore the ages it *admits*, and a zero window admits nothing — the reading of
///   `max_age` under which no argument to [`report`] is a trap.
fn young_enough(age: Duration, max_age: Duration) -> bool {
    age < max_age
}

/// The tally, re-read unless a stored one is younger than `max_age`. See [`young_enough`].
///
/// This is the "at most once an hour" rule, and the caller names the hour rather than this module
/// assuming it; nothing else should name a small one, because [`refresh`]'s cost table is the reason
/// this function exists.
///
/// **Asking for a fresh reading is [`refresh`], not `report(Duration::ZERO)`.** Zero does rescan —
/// `no_window_admits_a_reading_as_old_as_itself` in `tests/usage.rs` holds it to that, and until
/// SKEIN-847 it did not — but it says "serve me nothing older than nothing" where the caller means
/// "read the fleet", and the two coincide only as long as the boundary stays strict. `/api/usage`
/// calls [`refresh`] on its asked-for path for that reason.
pub fn report(max_age: Duration) -> Result<UsageReport, String> {
    if let Some(cached) = cached() {
        if young_enough(Duration::from_secs(cached.age_secs), max_age) {
            return Ok(UsageReport {
                fresh: true,
                ..cached
            });
        }
    }
    refresh()
}

/// What this cost to run when it was written, so the next person deciding where to call it from has
/// a number rather than an intuition.
///
/// Release build, 2026-09-12, 16 boxes / 2,232 transcripts / 2.72 GB. These are the figures the
/// module's cost table quotes, and `the_measured_costs_are_stated` fails if the table stops
/// quoting them — a table and a constant that disagree is worse than either alone.
pub const MEASURED: &[(&str, &str)] = &[
    ("2,232 transcripts", "the fleet this was measured on"),
    ("2.72 GB", "their total size"),
    ("5.2 s", "refresh with an empty cache"),
    ("0.11 s", "refresh with nothing changed"),
    ("under 1 ms", "cached, the page-load path"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A transcript line for one assistant turn.
    ///
    /// The five token counts arrive as one tuple — `(input, output, cache_read, write_5m,
    /// write_1h)` — rather than as five parameters, so that the helper stays inside the argument
    /// count the lints allow without an `#[allow]` that would make a prose exemption redundant.
    fn line(
        msg_id: &str,
        req_id: &str,
        model: &str,
        ts: &str,
        tok: (u64, u64, u64, u64, u64),
    ) -> String {
        let (input, output, cache_read, w5, w1) = tok;
        serde_json::json!({
            "type": "assistant",
            "timestamp": ts,
            "requestId": req_id,
            "isSidechain": false,
            "message": {
                "id": msg_id,
                "model": model,
                "content": [{"type": "text", "text": "BODY-SHOULD-NEVER-LEAVE"}],
                "usage": {
                    "input_tokens": input,
                    "output_tokens": output,
                    "cache_read_input_tokens": cache_read,
                    "cache_creation_input_tokens": w5 + w1,
                    "cache_creation": {
                        "ephemeral_5m_input_tokens": w5,
                        "ephemeral_1h_input_tokens": w1
                    }
                }
            }
        })
        .to_string()
    }

    fn turns(body: &str) -> (Vec<Turn>, Notes) {
        let mut notes = Notes::default();
        let mut by_key: HashMap<u64, Turn> = HashMap::new();
        for l in body.lines().filter(|l| !l.trim().is_empty()) {
            if let Some(t) = parse_line(l, &mut notes) {
                merge_turn(&mut by_key, t, &mut notes);
            }
        }
        let mut out: Vec<Turn> = by_key.into_values().collect();
        out.sort_by_key(|t| t.key);
        (out, notes)
    }

    /// Fails if the duplicate rule keeps the first copy instead of the largest.
    ///
    /// This is the bug that cost the most to find: the three other fields repeat unchanged across a
    /// streamed response's partials, so keeping the wrong copy leaves input, cache read and cache
    /// write exactly right and halves output alone.
    #[test]
    fn a_streamed_partial_never_beats_the_complete_response() {
        let body = [
            line(
                "msg_a",
                "req_a",
                "claude-opus-5",
                "2026-08-09T12:00:00.000Z",
                (2, 8, 400, 100, 0),
            ),
            line(
                "msg_a",
                "req_a",
                "claude-opus-5",
                "2026-08-09T12:00:01.000Z",
                (2, 8, 400, 100, 0),
            ),
            line(
                "msg_a",
                "req_a",
                "claude-opus-5",
                "2026-08-09T12:00:02.000Z",
                (2, 321, 400, 100, 0),
            ),
        ]
        .join("\n");
        let (turns, notes) = turns(&body);
        assert_eq!(turns.len(), 1, "three partials are one request");
        assert_eq!(turns[0].tokens.output, 321, "the complete response wins");
        assert_eq!(
            turns[0].tokens.input, 2,
            "input is not summed across partials"
        );
        assert_eq!(turns[0].tokens.cache_read, 400);
        assert_eq!(notes.duplicates_collapsed, 2);
    }

    /// Fails if the rule became "last read wins", which depends on directory order.
    #[test]
    fn the_duplicate_rule_does_not_depend_on_read_order() {
        let a = line(
            "m",
            "r",
            "claude-opus-5",
            "2026-08-09T12:00:00.000Z",
            (1, 900, 0, 0, 0),
        );
        let b = line(
            "m",
            "r",
            "claude-opus-5",
            "2026-08-09T12:00:01.000Z",
            (1, 12, 0, 0, 0),
        );
        let forwards = turns(&[a.clone(), b.clone()].join("\n")).0;
        let backwards = turns(&[b, a].join("\n")).0;
        assert_eq!(forwards, backwards, "either order must give the same turn");
        assert_eq!(forwards[0].tokens.output, 900);
    }

    /// Fails if the TTL split is collapsed into one number — which is 59.2% of this fleet's cache
    /// writes priced at the wrong rate.
    #[test]
    fn cache_writes_are_priced_by_their_time_to_live() {
        let (turns, _) = turns(&line(
            "m",
            "r",
            "claude-opus-5",
            "2026-08-09T12:00:00.000Z",
            (0, 0, 0, 1_000_000, 1_000_000),
        ));
        let t = turns[0].tokens;
        assert_eq!(t.cache_write_5m, 1_000_000);
        assert_eq!(t.cache_write_1h, 1_000_000);
        assert_eq!(t.cache_write, 2_000_000);
        // 1M at $6.25 + 1M at $10.00. A single-rate table gives $12.50 or $20.00, never this.
        let cost = t.cost(&price_of("claude-opus-5", false).unwrap());
        assert!(
            (cost - 16.25).abs() < 1e-9,
            "expected $16.25 from the split, got ${cost}"
        );
    }

    /// Fails if an unknown model is priced at zero and folded into the total as if it were free.
    #[test]
    fn an_unknown_model_is_reported_rather_than_priced_at_zero() {
        assert!(price_of("claude-opus-5", false).is_some());
        let mut per_box = BTreeMap::new();
        let mut turns = HashMap::new();
        turns.insert(
            1,
            Turn {
                key: 1,
                model: "claude-from-the-future".into(),
                day: "2026-09-01".into(),
                tokens: Tokens {
                    input: 1_000_000,
                    ..Default::default()
                },
                session: 0,
            },
        );
        per_box.insert("boxy".to_string(), turns);
        let r = aggregate(&per_box, Notes::default(), 1, 0, 0);
        assert_eq!(r.unpriced.len(), 1, "the model must be named");
        assert_eq!(r.unpriced[0].model, "claude-from-the-future");
        assert_eq!(r.unpriced[0].tokens, 1_000_000);
        assert_eq!(r.totals.cost, 0.0, "unpriced tokens cost nothing known");
        assert_eq!(
            r.totals.tokens, 1_000_000,
            "but they are still counted as tokens"
        );
        assert!(!r.models[0].priced, "the model row says it was not priced");
    }

    /// Opus 5.5 is priced as itself, not as Opus 5.
    #[test]
    fn opus_5_5_is_not_priced_as_opus_5() {
        assert_eq!(price_of("claude-opus-5-5", false), Some(OPUS_5_5));
        assert_eq!(price_of("claude-opus-5", false), Some(OPUS));
    }

    /// **Each row is the page's five numbers for that model** (SKEIN-844), checked against
    /// figures written out here rather than against the constants, so a row pointed at the wrong
    /// constant fails. Sonnet 5.5 is the case that bought it: its row was Sonnet 5's, whose cache
    /// read is $0.20 against Sonnet 5.5's $0.10, and cache read is most of this fleet's tokens.
    #[test]
    fn each_model_is_priced_at_its_published_rates() {
        // (model, input, output, cache read, 5m write, 1h write), from the pricing page.
        let published: &[(&str, [f64; 5])] = &[
            ("claude-fable-5-2", [8.0, 40.0, 0.2, 10.0, 16.0]),
            ("claude-mythos-5-2", [8.0, 40.0, 0.2, 10.0, 16.0]),
            ("claude-fable-5-1", [10.0, 50.0, 0.25, 12.5, 20.0]),
            ("claude-mythos-5-1", [10.0, 50.0, 0.25, 12.5, 20.0]),
            ("claude-fable-5", [10.0, 50.0, 1.0, 12.5, 20.0]),
            ("claude-mythos-5", [10.0, 50.0, 1.0, 12.5, 20.0]),
            ("claude-opus-5-5", [4.0, 20.0, 0.2, 5.0, 8.0]),
            ("claude-opus-5", [5.0, 25.0, 0.5, 6.25, 10.0]),
            ("claude-opus-4-5", [5.0, 25.0, 0.5, 6.25, 10.0]),
            ("claude-sonnet-5-5", [2.0, 10.0, 0.1, 2.5, 4.0]),
            ("claude-sonnet-5", [2.0, 10.0, 0.2, 2.5, 4.0]),
            ("claude-sonnet-4-6", [3.0, 15.0, 0.3, 3.75, 6.0]),
            ("claude-sonnet-4-5", [3.0, 15.0, 0.3, 3.75, 6.0]),
            ("claude-sonnet-4-5-20250929", [3.0, 15.0, 0.3, 3.75, 6.0]),
            ("claude-haiku-4-5", [1.0, 5.0, 0.1, 1.25, 2.0]),
        ];
        for (model, [input, output, cache_read, cache_write_5m, cache_write_1h]) in published {
            let want = Price {
                input: *input,
                output: *output,
                cache_read: *cache_read,
                cache_write_5m: *cache_write_5m,
                cache_write_1h: *cache_write_1h,
            };
            assert_eq!(price_of(model, false), Some(want), "{model}");
        }
    }

    /// **Only a dated snapshot borrows its model's row; a minor version the table does not know is
    /// unpriced** (SKEIN-1921). `claude-fable-5-2` was priced as `claude-fable-5` by the old
    /// longest-prefix rule, its cache reads at $1.00 against $0.20, on about 98% of its tokens.
    ///
    /// Fails if any unknown minor version, or a suffix that only looks like a date, is lent the row
    /// it starts with.
    #[test]
    fn only_a_dated_snapshot_borrows_its_models_price() {
        assert_eq!(price_of("claude-haiku-4-5-20251001", false), Some(HAIKU));
        assert_eq!(
            price_of("claude-fable-5-2-20261201", false),
            Some(FABLE_5_2)
        );
        for unknown in [
            "claude-fable-5-3",
            "claude-opus-5-6",
            "claude-mythos-5-3",
            "claude-sonnet-5-6",
            "claude-opus-50",
            "claude-opus-5-20261399",
            "claude-opus-5-2026120",
            "claude-opus-5-preview",
        ] {
            assert_eq!(price_of(unknown, false), None, "{unknown} borrowed a row");
        }
        let mut per_box = BTreeMap::new();
        let mut turns = HashMap::new();
        turns.insert(
            1,
            turn_on(1, "2026-12-01", "claude-opus-5-6", (1000, 10, 0, 0)),
        );
        per_box.insert("boxy".to_string(), turns);
        let r = aggregate(&per_box, Notes::default(), 1, 0, 0);
        assert_eq!(r.unpriced[0].model, "claude-opus-5-6");
        assert_eq!(r.totals.cost, 0.0);
    }

    /// **Claude Haiku 5.5 is priced per request, by its prompt length** (SKEIN-1921): input, cache
    /// read and cache write together, up to 100,000 tokens at one card and over it at the other,
    /// the figures written out from the pricing page rather than read from the constants.
    ///
    /// Two turns on one day and one box: one of exactly 100,000 prompt tokens (the lower card, "up
    /// to"), one of 100,001 (the higher). Fails if the threshold is exclusive of 100,000, if cache
    /// reads or writes are left out of the prompt, if the card is chosen per cell or per model
    /// rather than per turn, or if the model row's cost is not the sum of both cards.
    #[test]
    fn haiku_5_5_pays_the_card_of_each_requests_prompt_length() {
        let short = Price {
            input: 0.10,
            output: 0.50,
            cache_read: 0.01,
            cache_write_5m: 0.125,
            cache_write_1h: 0.20,
        };
        let long = Price {
            input: 0.50,
            output: 2.50,
            cache_read: 0.05,
            cache_write_5m: 0.625,
            cache_write_1h: 1.0,
        };
        assert_eq!(price_of("claude-haiku-5-5", false), Some(short));
        assert_eq!(price_of("claude-haiku-5-5", true), Some(long));
        assert!(!long_prompt(
            "claude-opus-5",
            &Tokens {
                input: 900_000,
                ..Default::default()
            }
        ));

        // 1,000 input, 9,000 written to the 5-minute cache and `read` read from it: prompts of
        // 100,000 and 100,001.
        let haiku = |key: u64, read: u64| {
            let mut t = turn_on(
                key,
                "2026-12-01",
                "claude-haiku-5-5",
                (1_000, 1_000, 9_000, 0),
            );
            t.tokens.cache_read = read;
            t
        };
        let (at, over) = (haiku(1, 90_000), haiku(2, 90_001));
        assert!(!long_prompt(&at.model, &at.tokens));
        assert!(long_prompt(&over.model, &over.tokens));
        let mut per_box = BTreeMap::new();
        per_box.insert("boxy".to_string(), HashMap::from([(1, at), (2, over)]));
        let r = aggregate(&per_box, Notes::default(), 1, 0, 0);
        let want = (1_000.0 * 0.10
            + 1_000.0 * 0.50
            + 9_000.0 * 0.125
            + 90_000.0 * 0.01
            + 1_000.0 * 0.50
            + 1_000.0 * 2.50
            + 9_000.0 * 0.625
            + 90_001.0 * 0.05)
            / 1_000_000.0;
        assert!(r.unpriced.is_empty(), "{:?}", r.unpriced);
        assert!(
            (r.totals.cost - want).abs() < 1e-12,
            "{} != {want}",
            r.totals.cost
        );
        assert_eq!(r.cells.len(), 2, "one cell per card");
        assert!((r.models[0].cost - want).abs() < 1e-12);
        assert!(r.models[0].priced);
    }

    /// Fails if `<synthetic>` is counted as a model — it would appear as an unpriced one.
    #[test]
    fn synthetic_records_are_not_api_calls() {
        let l = line(
            "m",
            "r",
            "<synthetic>",
            "2026-08-09T12:00:00.000Z",
            (0, 0, 0, 0, 0),
        );
        let (turns, notes) = turns(&l);
        assert!(turns.is_empty());
        assert_eq!(notes.synthetic_records, 1);
    }

    /// The stated property, with a test that fails if any field ever carries text out of a record.
    ///
    /// The fixture's every message body is the same distinctive string; the assertion is on the
    /// serialised report, so it covers fields added later without being updated.
    #[test]
    fn only_counts_leave_the_transcript() {
        const SECRET: &str = "BODY-SHOULD-NEVER-LEAVE";
        let body = line(
            "m",
            "r",
            "claude-opus-5",
            "2026-08-09T12:00:00.000Z",
            (5, 7, 9, 11, 13),
        );
        assert!(body.contains(SECRET), "the fixture must contain the secret");
        let (turns, notes) = turns(&body);
        let mut map = HashMap::new();
        for t in turns {
            map.insert(t.key, t);
        }
        let mut per_box = BTreeMap::new();
        per_box.insert("boxy".to_string(), map);
        let report = aggregate(&per_box, notes, 1, body.len() as u64, 0);
        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains(SECRET),
            "a message body reached the report: {json}"
        );
        assert_eq!(report.totals.input, 5, "the counts did come through");
        assert_eq!(report.totals.output, 7);

        // What goes back into the box (SKEIN-1384): the same counts, and only these keys. A field
        // added to `BoxSpend` or `SpendWindow` fails here, whatever it carries.
        let read_at = chrono::DateTime::parse_from_rfc3339("2026-08-09T18:00:00Z")
            .unwrap()
            .timestamp() as u64;
        let report = aggregate(&per_box, Notes::default(), 1, 0, read_at);
        let spend = serde_json::to_value(box_spend(&report, "boxy")).unwrap();
        let text = spend.to_string();
        assert!(
            !text.contains(SECRET),
            "a message body reached a box: {text}"
        );
        let keys = |v: &serde_json::Value| -> Vec<String> {
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(
            keys(&spend),
            ["at", "prices_as_of", "today", "unpriced", "week"],
            "the box's file grew a field: {text}"
        );
        for window in ["today", "week"] {
            let w = &spend[window];
            assert_eq!(
                keys(w),
                ["cache_read", "cache_write", "cost", "input", "output"],
                "the box's {window} grew a field: {text}"
            );
            assert!(w.as_object().unwrap().values().all(|v| v.is_number()));
        }
        assert_eq!(spend["at"], "2026-08-09T18:00:00Z");
        assert_eq!(spend["prices_as_of"], PRICES_AS_OF);
        assert_eq!(
            spend["today"]["input"], 5,
            "the box's counts did come through"
        );
    }

    /// A daily row with one box's cost and tokens.
    fn day(d: &str, name: &str, cost: f64, input: u64) -> DayRow {
        DayRow {
            day: d.into(),
            cost,
            by_box: [(name.to_string(), cost)].into(),
            box_tokens: [(
                name.to_string(),
                BoxDay {
                    input,
                    ..Default::default()
                },
            )]
            .into(),
        }
    }

    /// **A box's week is today and the six UTC days before it, and no more** (SKEIN-1384).
    ///
    /// Fails if the window takes in a seventh day back (`back < WEEK_DAYS` written `<=`: the week
    /// reads $111.50 and 1,106 input), if today is not the day of `read_at`, or if a day stamped after
    /// `read_at` is counted.
    #[test]
    fn a_boxs_week_is_seven_utc_days_ending_today() {
        let report = UsageReport {
            prices_as_of: PRICES_AS_OF.into(),
            read_at: "2026-10-30T00:30:00Z".into(),
            daily: vec![
                day("2026-10-23", "a", 100.0, 1000),
                day("2026-10-24", "a", 10.0, 100),
                day("2026-10-29", "a", 0.5, 5),
                day("2026-10-30", "a", 1.0, 1),
                day("2026-10-31", "a", 1000.0, 10_000),
            ],
            ..Default::default()
        };
        let s = box_spend(&report, "a");
        assert_eq!((s.today.cost, s.today.input), (1.0, 1));
        assert_eq!(
            (s.week.cost, s.week.input),
            (11.5, 106),
            "the week is 10-24 through 10-30"
        );
        assert!(!s.unpriced);
    }

    /// Fails if the walker stops at the session records `transcript::session_records` reads (the
    /// box's own conversation only), which would drop every subagent transcript — a third of the
    /// fleet's spend.
    #[test]
    fn the_walk_reaches_subagent_transcripts() {
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let deep = dir.join("slug").join("session").join("subagents");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(dir.join("slug").join("session.jsonl"), "").unwrap();
        std::fs::write(deep.join("agent-a.jsonl"), "").unwrap();
        let mut found = Vec::new();
        let mut notes = Notes::default();
        walk_jsonl(dir, &mut found, &mut notes);
        let mut names: Vec<String> = found
            .iter()
            .map(|(p, _, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["agent-a.jsonl", "session.jsonl"]);
    }

    /// Fails if the day bucket is taken by slicing the string, which puts an offset timestamp in the
    /// wrong day.
    #[test]
    fn the_day_is_utc_whatever_offset_the_record_carries() {
        assert_eq!(utc_day("2026-08-09T23:30:00.000Z").unwrap(), "2026-08-09");
        assert_eq!(
            utc_day("2026-08-10T01:30:00.000+05:30").unwrap(),
            "2026-08-09",
            "an offset timestamp belongs to the UTC day, not the one its prefix spells"
        );
        assert!(utc_day("not a timestamp").is_none());
    }

    /// The dedup key has to survive being written to disk and read by another build.
    #[test]
    fn the_dedup_key_is_stable_and_separates_its_halves() {
        // Computed independently, not read back off this implementation: a cache written by an
        // older build has to mean the same thing to a newer one.
        assert_eq!(dedup_key("msg_a", "req_a"), 0x397d_b799_1b6e_f695);
        assert_ne!(
            dedup_key("ab", "c"),
            dedup_key("a", "bc"),
            "the separator must stop the two halves running together"
        );
    }

    /// The whole of SKEIN-847, stated where it can be asserted without a clock.
    ///
    /// Every case below is an equality, which is why it is here and not against
    /// `SystemTime::now()`: a test that backdates a stored reading to exactly `max_age` and then
    /// calls [`report`] is asserting on whether the process crossed a second between the two, so it
    /// would pass on the broken code most of the time and on the fixed code always — green either
    /// way, which is no test at all. `tests/usage.rs` drives [`report`] end to end at ages where
    /// one extra second cannot change the answer, and this holds the boundary itself.
    ///
    /// The last two lines are the guard against the wrong fix. Special-casing a zero *age* — "a
    /// reading from this second is suspect, rescan" — also makes `report(HOUR)` rescan every time a
    /// page loads in the same second as a refresh, which is [`refresh`]'s 5.2 s on the path that
    /// exists to cost under 1 ms. The window is what is empty, not the reading.
    #[test]
    fn the_freshness_window_excludes_its_own_boundary() {
        const HOUR: Duration = Duration::from_secs(3600);
        assert!(
            !young_enough(Duration::ZERO, Duration::ZERO),
            "a zero window admits nothing, so the reading taken in this same second is not \
             young enough for a caller who named no window at all — SKEIN-847 is `<=` here"
        );
        assert!(
            !young_enough(HOUR, HOUR),
            "a reading exactly an hour old is re-read, which is what makes the hourly ceiling \
             the `older than an hour` rule it claims to be"
        );
        assert!(
            !young_enough(HOUR + Duration::from_secs(1), HOUR),
            "an hour and a second old is stale by any reading of the rule"
        );
        assert!(
            young_enough(HOUR - Duration::from_secs(1), HOUR),
            "a reading 59:59 old is still inside the hour, and a rule that rescans here has \
             stopped being a ceiling at all"
        );
        assert!(
            young_enough(Duration::ZERO, Duration::from_secs(1)),
            "the age zero is not itself suspect: under a window that admits anything, a reading \
             taken this second is the freshest there is"
        );
    }

    #[test]
    fn the_measured_costs_are_stated() {
        let doc = include_str!("usage.rs");
        for (figure, what) in MEASURED {
            assert!(
                doc.contains(figure),
                "the cost table no longer quotes {figure} ({what}), so the doc comment and \
                 MEASURED disagree about what this costs to run"
            );
        }
    }

    // A box writes its own `claude-projects/`, and the scan reads every `*.jsonl` there while
    // holding the scan lock. Planted beside a real transcript: a FIFO, which a plain open waits on
    // for ever, and a link to `/dev/zero`, which a plain read fills memory from. Fails if
    // `scan_file` opens plainly (the FIFO hangs and `within` fails), and if the walk lists
    // anything but regular files (the fingerprint counts three files, not one).
    #[test]
    fn a_fifo_or_a_device_link_among_the_transcripts_is_skipped_not_read() {
        let dir = crate::testutil::tempdir();
        let slug = dir.join("slug");
        std::fs::create_dir_all(&slug).unwrap();
        std::fs::write(
            slug.join("real.jsonl"),
            line(
                "m1",
                "r1",
                "claude-opus-4-1",
                "2026-10-01T00:00:00Z",
                (5, 7, 0, 0, 0),
            ),
        )
        .unwrap();
        let fifo = slug.join("stuck.jsonl");
        crate::boxfile::plant_fifo(&fifo);
        std::os::unix::fs::symlink("/dev/zero", slug.join("zero.jsonl")).unwrap();

        let projects = dir.to_path_buf();
        let (cells, _) =
            crate::boxfile::within(&fifo, "the usage scan", move || cells_for(&projects));
        let input: u64 = cells.values().map(|t| t.input).sum();
        assert_eq!(input, 5, "the real transcript is still counted");
        assert_eq!(
            fingerprint(&dir).0,
            1,
            "only the regular file is a transcript"
        );
    }

    /// A transcript many times longer than the longest line the scan holds, at a line limit
    /// lowered to 1 KiB so the file is 50 KiB rather than gigabytes. Fails if any bound on the
    /// line is applied to the file instead — the 512 MB whole-file refusal SKEIN-1846 removed, at
    /// a smaller size: fewer than all 200 requests come back, or the file reads as unreadable.
    #[test]
    fn a_transcript_far_longer_than_the_line_limit_is_counted_whole() {
        let dir = crate::testutil::tempdir();
        let path = dir.join("big.jsonl");
        let body: Vec<String> = (0..200)
            .map(|n| {
                line(
                    &format!("m{n}"),
                    &format!("r{n}"),
                    "claude-opus-4-1",
                    "2026-10-01T00:00:00Z",
                    (1, 2, 0, 0, 0),
                )
            })
            .collect();
        std::fs::write(&path, body.join("\n")).unwrap();
        let cap = 1 << 10;
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(
            len > 40 * cap as u64,
            "the file is {len} bytes, not far past the limit"
        );
        let mut notes = Notes::default();
        let turns = scan_file(&path, cap, &mut notes);
        assert_eq!(turns.len(), 200, "every request in the file is counted");
        assert_eq!(notes.unreadable_files, 0);
        assert_eq!(notes.oversized_lines, 0);
    }

    /// A line past the limit, between two ordinary requests. Fails if the long line is held or
    /// lost differently: if the rest of it is not passed over, its tail is read again a limit at a
    /// time and `oversized_lines` reads 4, as it did when that was planted; if it is not counted,
    /// `oversized_lines` reads 0; and if any bound falls on the file rather than the line, the
    /// request after it is missing. `unparsable_lines` 0 holds a tail that fits the limit.
    #[test]
    fn a_line_over_the_limit_is_passed_over_and_the_lines_after_it_counted() {
        let dir = crate::testutil::tempdir();
        let path = dir.join("long-line.jsonl");
        let ok = |n: u32| {
            line(
                &format!("m{n}"),
                &format!("r{n}"),
                "claude-opus-4-1",
                "2026-10-01T00:00:00Z",
                (1, 2, 0, 0, 0),
            )
        };
        let long = format!("{{\"type\":\"user\",\"pad\":\"{}\"}}", "x".repeat(5000));
        std::fs::write(&path, [ok(1), long, ok(2)].join("\n")).unwrap();
        let mut notes = Notes::default();
        let turns = scan_file(&path, 1 << 10, &mut notes);
        assert_eq!(turns.len(), 2, "the requests either side of the long line");
        assert_eq!(
            notes.oversized_lines, 1,
            "the long line is counted, not lost"
        );
        assert_eq!(
            notes.unparsable_lines, 0,
            "no part of the long line is parsed"
        );
    }

    /// One turn, for the period tests.
    fn turn_on(key: u64, day: &str, model: &str, t: (u64, u64, u64, u64)) -> Turn {
        let (input, output, w5, w1) = t;
        Turn {
            key,
            model: model.into(),
            day: day.into(),
            tokens: Tokens {
                input,
                output,
                cache_read: 0,
                cache_write: w5 + w1,
                cache_write_5m: w5,
                cache_write_1h: w1,
            },
            session: 0,
        }
    }

    /// Two boxes over three days.
    fn three_days() -> UsageReport {
        let mut per_box: BTreeMap<String, HashMap<u64, Turn>> = BTreeMap::new();
        let a = per_box.entry("acme-one".into()).or_default();
        a.insert(
            1,
            turn_on(1, "2026-11-01", "claude-opus-5", (1000, 10, 100, 0)),
        );
        a.insert(
            2,
            turn_on(2, "2026-11-02", "claude-haiku-4-5", (2000, 20, 0, 200)),
        );
        let b = per_box.entry("other-two".into()).or_default();
        b.insert(
            3,
            turn_on(3, "2026-11-03", "claude-opus-5", (4000, 40, 0, 0)),
        );
        let scan = Scan {
            notes: Notes::default(),
            boxes_read: 2,
            transcripts_read: 3,
            bytes_read: 0,
            read_at: "2026-11-04T00:00:00Z".into(),
        };
        let repo = |name: &str| name.starts_with("acme-").then(|| "acme".to_string());
        summarise(cells_of(&per_box, repo), scan, &Period::default())
    }

    /// **Every figure answers for the period asked, and two periods side by side add up to their
    /// span** (SKEIN-1622).
    ///
    /// Fails if a figure is left at its all-time value under a period, or if a day on either bound
    /// is dropped.
    #[test]
    fn a_period_restricts_every_figure_and_periods_add_up() {
        let all = three_days();
        let p = |f: &str, t: &str| Period::parse(Some(f), Some(t)).unwrap();
        let first = all.within(&p("2026-11-01", "2026-11-01"));
        let rest = all.within(&p("2026-11-02", "2026-11-03"));

        assert_eq!(first.totals.input, 1000);
        assert_eq!(rest.totals.input, 2000 + 4000);
        assert_eq!(first.daily.len(), 1);
        assert_eq!(first.months[0].input, 1000);
        assert_eq!(
            first.models.iter().map(|m| m.tokens).sum::<u64>(),
            first.totals.tokens
        );
        assert_eq!(
            first
                .boxes
                .iter()
                .map(|b| (b.name.as_str(), b.days))
                .collect::<Vec<_>>(),
            vec![("acme-one", 1)]
        );
        assert_eq!(
            rest.boxes.len(),
            2,
            "other-two worked on the 3rd, the period's last day"
        );

        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(close(first.totals.cost + rest.totals.cost, all.totals.cost));
        assert_eq!(first.totals.tokens + rest.totals.tokens, all.totals.tokens);
        assert_eq!(
            (first.from.as_deref(), first.to.as_deref()),
            (Some("2026-11-01"), Some("2026-11-01"))
        );
        assert_eq!(
            first.read_at, all.read_at,
            "the reading's own facts are kept"
        );
        assert_eq!(first.transcripts_read, 3);
    }

    /// **A cell keeps what the page needs to sum any way it likes**: the box, the repo, the model
    /// and the full counts, the 5-minute and 1-hour cache writes apart.
    ///
    /// Fails if the TTL split is collapsed, or if a box's repo is not carried.
    #[test]
    fn a_cell_carries_box_repo_model_and_every_count() {
        let all = three_days();
        let cell = |day: &str, model: &str| {
            all.cells
                .iter()
                .find(|c| c.day == day && c.model == model)
                .cloned()
                .unwrap()
        };
        let a = cell("2026-11-02", "claude-haiku-4-5");
        assert_eq!(
            (a.name.as_str(), a.repo.as_deref()),
            ("acme-one", Some("acme"))
        );
        assert_eq!((a.tokens.cache_write_5m, a.tokens.cache_write_1h), (0, 200));
        assert_eq!(
            cell("2026-11-01", "claude-opus-5").tokens.cache_write_5m,
            100
        );
        assert_eq!(cell("2026-11-03", "claude-opus-5").repo, None);
        let priced = a.tokens.cost(&price_of("claude-haiku-4-5", false).unwrap());
        assert!((a.cost - priced).abs() < 1e-12 && a.cost > 0.0);
    }

    /// A period that is not two calendar days in order is refused, not read as all time.
    #[test]
    fn a_misspelt_period_is_refused() {
        assert!(Period::parse(Some("2026-11-31"), None).is_err());
        assert!(Period::parse(Some("11/01/2026"), None).is_err());
        assert!(Period::parse(Some("2026-11-02"), Some("2026-11-01")).is_err());
        assert_eq!(Period::parse(Some(""), None).unwrap(), Period::default());
        let p = Period::parse(None, Some("2026-11-01")).unwrap();
        assert!(p.holds("2026-11-01") && !p.holds("2026-11-02"));
    }
}
