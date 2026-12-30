// The Inbox at /next: everything waiting on the owner, and how each is answered (SKEIN-1589).
//
// **No order of its own.** The items are `/api/queue`'s rows in the server's order
// (`queue::who_needs_you`, one comparator); this only chooses which rows are the owner's to answer
// and says, for each, what the answers are and what each one sends. The page draws and sends.
//
// **One reply path.** Every answer goes to `POST /api/queue/:ref`, by the short ref the server gave
// the row (SKEIN-1563): the ref names the box and the request, and nothing in the body can point
// the answer anywhere else.
//
// **What an answer sends is what the page showed.** The reply path takes the fields the card
// was drawn from and decides on those, not on a re-read, because a box can rewrite its request
// between the render and the press. So a request's answers are built from its own record — the
// question's text and options, the package list, the repository — as `/api/fleet/asks`,
// `/api/fleet/substrate` and `/api/fleet/git-grants` returned it, matched to its row by box and id.
// A row whose record has not been read yet has no answers rather than answers built from a guess.
//
// **Every word a box wrote is escaped by the page**: the question, its options, the packages, the
// repository, the reason and the box's name are all the box's, and nothing here formats them.

// What the page knows of each kind of row, one record each. `tag` is drawn on it. A box's request
// (`request::KINDS`) also has `answers`, what the owner can answer it (`inboxAnswers`), and:
// * `record`: the list its own record is in, for one whose answers are built from that;
// * `decided`: the list its decided ones are in, and what is said of one, or nothing for one that is
//   not said (`inboxDecided`).
// `box` rows are not here: the agent's own dialog on its screen, which only its terminal can take.
const INBOX_KINDS = {
  "question": { tag: "Question", record: "asks", answers: inboxQuestionAnswers, decided: ["asks", inboxQuestionDecided] },
  "package": { tag: "Package", record: "packages", answers: inboxPackageAnswers, decided: ["packages", p =>
    [{ approved: "Approved", installed: "Approved", failed: "Approved", denied: "Denied" }[p.state],
      `${p.kind || "package"} ${(p.packages || []).join(" ")}`.trim()]] },
  "git-write": { tag: "Repo access", record: "writes", answers: inboxWriteAnswers, decided: ["writes", w =>
    [{ granted: "Allowed", denied: "Denied" }[w.state],
      w.given_reads_only || (w.reads_only && w.state !== "granted") ? `read ${w.repo || ""}, not push to it` : `push to ${w.repo || ""}`]] },
  "disk": { tag: "Disk", answers: inboxDiskAnswers, decided: ["disks", d =>
    [{ approved: "Approved", denied: "Denied" }[d.state], `a disk allowance of ${inboxGb(d.mb)}`]] },
  "permission": { tag: "Permission", answers: inboxPermissionAnswers },
  "rule": { tag: "Standing rule", answers: inboxRuleAnswers, decided: ["rules", r =>
    [{ accepted: "Accepted", declined: "Declined" }[r.state], inboxRuleLine(r)]] },
  "setup": { tag: "Failed check" },
  // CI on a repository's default branch (`crate::ci`): red at a commit. CI skein cannot read is no
  // row (SKEIN-1920); the repository's page says it.
  "ci": { tag: "CI failed" },
  // A request queue the server could not read (`queue::unread_rows`, SKEIN-1567): what is waiting
  // in it is missing from this list, so it is said here rather than read as nothing waiting.
  "unread": { tag: "Could not read" },
  // Which GitHub identity acts for a repo nobody has chosen one for (`queue::identity_rows`,
  // SKEIN-2031): a question about a repo, not a box, and not a fault.
  "identity": { tag: "Choose an identity" },
};

// The rows that are the owner's to answer, in the server's order, each made an item.
//
// Left out: pull requests (the review queue is dropped from the Inbox), and every box row that is
// not stopped on the owner — a box that finished, went silent or is working is `inboxBoxes`'.
//
// A box stopped on a permission prompt is two rows on the wire: the box, whose dialog only its
// terminal can take, and the prompt skein's plugin carried out (`source: "permission"`), which the
// Inbox answers. They are one ask, so while the prompt's row is there the box's is left out. The
// same for a box stopped on its own question dialog, which the plugin carries out as a permission
// row whose tool is `AskUserQuestion` (SKEIN-1369): that row is a Question, and the box's goes.
// The Inbox's headline from the server's standing (`queue::Standing`, beside the rows on `/api/queue`
// and the stream's `queue` event), and nothing else (SKEIN-1961). The page counted the rows itself,
// and every box in the fleet is a row, so a fleet owing nothing could read as needing you; the
// server counts what this list shows (`queue::standing`), once. `sub` is the line under the Inbox's
// title, `count` the tab title's number, and `calm` whether the standing says nothing is waiting.
// No standing yet (or one this page does not know) says nothing, rather than a guess.
//
// `finished` is how many boxes finished and wait for the owner (`inboxBoxes`), said after it: a
// quieter count of its own, never in the tab title.
export function inboxHeadline(standing, finished = 0) {
  const h = inboxStanding(standing);
  if (!finished || !h.sub) return h;
  return { ...h, sub: h.calm ? `${finished} finished` : `${h.sub} · ${finished} finished` };
}
function inboxStanding(standing) {
  const s = standing && typeof standing === "object" ? standing : {};
  const n = Number.isInteger(s.rows) && s.rows > 0 ? s.rows : 0;
  const need = `${n} need${n === 1 ? "s" : ""} you`;
  if (s.standing === "calm") return { sub: "nothing waiting", count: 0, calm: true };
  if (s.standing === "needs-you") return { sub: need, count: n, calm: false };
  if (s.standing === "setup-incomplete") {
    const f = Number.isInteger(s.faults) && s.faults > 0 ? s.faults : 0;
    return { sub: `${f} failed check${f === 1 ? "" : "s"} · ${need}`, count: n, calm: false };
  }
  return { sub: "", count: 0, calm: false };
}

export function inboxItems(rows) {
  const out = [];
  const list = Array.isArray(rows) ? rows : [];
  const carried = r => r && r.source === "permission" && r.name;
  const asked = r => !!(r.permission && r.permission.tool === INBOX_QUESTION_TOOL);
  const prompted = new Set(list.filter(r => carried(r) && !asked(r)).map(r => r.name));
  const questioned = new Set(list.filter(r => carried(r) && asked(r)).map(r => r.name));
  for (const r of list) {
    if (!r || !r.source) continue;
    let { tag } = INBOX_KINDS[r.source] || {};
    if (r.source === "box") {
      if (r.need !== "you" || !r.name) continue;
      if (r.blocked === "permission" && prompted.has(r.name)) continue;
      if (r.blocked === "question" && questioned.has(r.name)) continue;
      tag = r.blocked === "permission" ? "Permission" : r.blocked === "question" ? "Question" : "Needs you";
    } else if (!tag) {
      continue;
    } else if (r.source === "permission" && !(r.id && r.permission && typeof r.permission === "object")) {
      // Nothing to echo back, so nothing an answer could be built from.
      continue;
    } else if (r.source === "permission" && asked(r)) {
      tag = "Question";
    } else if (r.source === "permission" && r.permission.tool === INBOX_PLAN_TOOL) {
      tag = "Plan";
    } else if (r.source === "rule" && !(r.id && r.rule && typeof r.rule === "object")) {
      continue;
    }
    const identity = r.source === "identity";
    if (r.source !== "setup" && r.source !== "box" && !r.name) continue;
    // A CI row is about a repository, not a box: its name is the repository's `owner/name`. An
    // unread row is about the queues it names, which are its name.
    const ci = r.source === "ci";
    const unread = r.source === "unread";
    out.push({
      key: inboxKeyOf(r),
      source: r.source,
      tag,
      bad: r.source === "setup" || ci || unread,
      box: r.source === "setup" || ci || unread || identity ? "" : r.name,
      check: r.source === "setup" || ci || unread || identity ? r.name : "",
      // Where the failing job is on GitHub, when GitHub said.
      link: ci && /^https:\/\/github\.com\//.test(r.url || "") ? r.url : "",
      repo: r.repo || "",
      // A failed check's headline is its diagnosis, which the report writes as a clause under the
      // check's label; here it stands on its own, so it is closed as a sentence. Its fix is not
      // touched: it is often a command, and a command with a full stop after it is not one.
      text: r.source === "setup" || ci || unread ? inboxSentence(r.headline || "") : (r.headline || r.state || ""),
      why: r.why || "",
      fix: r.fix || "",
      // What leaving a failed check costs (`HealthCheck::if_declined`, SKEIN-1839), drawn under
      // "What it stops" as a dead login's is: the third part of what a fix line proposes.
      stops: r.if_declined || "",
      blocked: r.blocked || "",
      failed: r.source === "box" && r.state === "failed",
      // A box's last message while it waits on you (SKEIN-2028): its own words, as markdown.
      last: r.source === "box" && typeof r.last_said === "string" ? r.last_said : "",
      id: r.id || (r.disk && r.disk.id) || "",
      // The short ref every answer to it is sent back by (`POST /api/queue/:ref`, src/reply.rs).
      ref: typeof r.ref === "string" ? r.ref : "",
      asked: r.asked || "",
      secs: r.waiting_secs === undefined ? null : r.waiting_secs,
      disk: r.disk || null,
      permission: r.source === "permission" ? r.permission : null,
      rule: r.source === "rule" ? r.rule : null,
    });
  }
  return out;
}

// The boxes under what needs the owner, in the Inbox's three other groups (SKEIN-2085), each box in
// one of them at most, and in none while an item above names it:
//
// * `finished`: its turn is over and it waits for its owner's next word (`queue::Row`, state
//   `waiting`), oldest first. Out of the group once answered from the Inbox or dismissed (the
//   server's `aside`, for that finish alone), or once it works again. A turn-end asks nothing (a
//   spike counted 3,723 in 14 days and about 6% followed by a prompt, SKEIN-1569), so it is counted
//   beside what needs you, never in it or in the tab title.
// * `silent`: its agent has stopped reporting (`not-reporting`: no heartbeat for a minute and a half
//   of the sandbox's own running time, `ENGINE_FRESH_SECS` in src/signals.rs). A long turn is not
//   silence: its agent goes on reporting. Nor is a box with a heavy job queued or running. A box
//   whose session has ended (`ended`) reports nothing either, and its item says how it ended.
// * `working`: the boxes the rail draws working, and the ones a job alone keeps from being silent.
//
// `from` is `{ rows, rowsAt, boxes, boxesAt, jobs, needs, dotOf, labelOf, now }`: the queue's rows
// and the board's with when each arrived, `/api/fleet/jobs`, the items of "Needs you", and the
// rail's `railDot` with groups.mjs's `labelOf`. A box item's `secs` is how old it was at `at`, in
// milliseconds on the page's clock.
export function inboxBoxes(from) {
  const f = from || {};
  const list = v => (Array.isArray(v) ? v : []);
  const boxes = list(f.boxes).filter(b => b && b.name);
  const now = f.now || 0;
  const taken = new Set(list(f.needs).map(i => i.box).filter(Boolean));
  const jobs = new Map();
  for (const j of list(f.jobs && f.jobs.jobs)) if (j && j.box && !jobs.has(j.box)) jobs.set(j.box, j);
  const since = iso => {
    const t = Date.parse(iso || "");
    return Number.isFinite(t) ? Math.max(0, (now - t) / 1000) : null;
  };
  const num = v => (typeof v === "number" && Number.isFinite(v) ? v : null);
  const item = (group, tag, box, repo, more) => ({
    key: `turn/${box}`, source: "turn", group, tag, bad: false, box, repo: repo || "", check: "",
    text: "", note: "", last: "", finish: "", stamp: "", secs: null, at: now, id: "", ref: "", asked: "", why: "", fix: "", stops: "", ...more,
  });

  // The board is sent before the queue, so a box can have finished with its row still to come: the
  // board's own word of it stands in, so an item open on the box does not close in between.
  const turns = list(f.rows).filter(r => r && r.source === "box" && r.name && r.state === "waiting");
  const known = new Set(turns.map(r => r.name));
  if (Array.isArray(f.rows)) for (const b of boxes) if (b.state === "waiting" && !known.has(b.name)) turns.push({ ...b, source: "box", waiting_secs: since(b.waiting_since) });
  const finished = [];
  for (const r of turns) {
    if (taken.has(r.name)) continue;
    // The board can say it is at work a moment before the queue is sent again.
    const b = boxes.find(x => x.name === r.name);
    if (r.aside || (b && b.state !== "waiting")) continue;
    taken.add(r.name);
    const last = typeof r.last_said === "string" ? r.last_said.trim() : "";
    const headline = String(r.headline || "").trim();
    // skein's own line about the turn (refused, stopped at a limit) stands over the box's words.
    const note = headline && !inboxPlain(last).startsWith(inboxPlain(headline).replace(/…$/, "")) ? headline : "";
    finished.push(item("finished", "Finished", r.name, r.repo, {
      last, note, text: note || inboxPlain(last) || "It has said nothing yet.",
      finish: typeof r.finish === "string" ? r.finish : "", stamp: `${r.finish || ""}${headline}`,
      secs: num(r.waiting_secs), at: f.rowsAt || now,
    }));
  }

  const silent = [], working = [];
  for (const b of boxes) {
    if (taken.has(b.name)) continue;
    const over = b.state === "ended";
    const quiet = over || b.state === "not-reporting";
    const job = jobs.get(b.name);
    const doing = String(b.task || "").trim() || String(b.headline || "").trim();
    if (over && !job) {
      // Its headline is skein's line of how the session ended and what starts one (`board::outcome_line`).
      const said = String(b.headline || "").trim() || "Its session has ended: open the box's terminal to start it again.";
      silent.push(item("silent", "Silent", b.name, b.repo, {
        text: said, note: said, stamp: b.engine_seen || "", secs: since(b.engine_seen),
      }));
    } else if (quiet && !job) {
      silent.push(item("silent", "Silent", b.name, b.repo, {
        text: doing, note: "Its agent has stopped reporting. The box is up, but skein cannot tell what it is doing.",
        stamp: b.engine_seen || "", secs: since(b.engine_seen),
      }));
    } else if (quiet || f.dotOf(b.state) === "work") {
      // A quiet box is here for its job alone, and how long the job has been is not told.
      const started = quiet ? {} : b.working_since ? { secs: since(b.working_since), at: now } : { secs: num(b.age_secs), at: f.boxesAt || now };
      const held = job ? inboxJobLine(job) : "";
      working.push(item("working", "Working", b.name, b.repo, {
        text: held || doing || f.labelOf(b.state), note: held, stamp: doing, ...started,
      }));
    }
  }
  silent.sort((a, b) => (b.secs || 0) - (a.secs || 0));
  return { finished, silent, working };
}

// A heavy job a box is waiting for or running, with the queue's own reason while it waits.
function inboxJobLine(j) {
  const what = String(j.short || j.command || "a heavy job");
  if (j.state === "waiting") return `Waiting to run ${what}${j.reason ? `: ${j.reason}` : ""}`;
  return `Running ${what}${j.state === "sent" ? ` on ${j.on || "another machine"}` : ""}`;
}

// A message as one line of plain words, for a row: its line breaks and the markers of its bold,
// code, headings and lists taken out. The page escapes it.
export function inboxPlain(text) {
  return String(text || "").replace(/^\s*(#{1,6}|[-*])\s+/gm, "").replace(/\*\*|`+/g, "").replace(/\s+/g, " ").trim();
}

// Whether an item came since the last visit ended: `at` is when the page read its age, and `since`
// when that visit ended, both on the page's clock (`since` null in the first visit there ever was).
// An item whose age skein does not know is not called new.
export function inboxIsNew(item, at, since) {
  return !!item && since !== null && since !== undefined && typeof item.secs === "number" && at - item.secs * 1000 > since;
}

// What the line at the foot of the Inbox says once something was sent: where it went, the words or
// the answer, and for words when the box reads them. `box` is the box's row and `resets` when a
// used-up Claude limit resets, which holds a message until then (`fullest`, src/plugin/hooks/limit.ts),
// or "" while none is used up.
export function inboxSentSays(name, said, { words = false, box = null, posted = "", resets = "" } = {}) {
  const line = inboxPlain(said);
  const what = line.length > 140 ? `${line.slice(0, 139)}…` : line;
  return { to: `Sent to ${name}:`, what, when: words ? inboxReadWhen(box, resets) : posted ? `Posted on ${posted}.` : "" };
}
function inboxReadWhen(box, resets) {
  const state = (box && box.state) || "";
  if (["needs-input", "error", "not-started"].includes(state)) return "It reads this once it goes on.";
  if (state === "waiting") {
    // A session started before the last update reads its messages, but is not woken by one.
    if ((box.stale || []).some(k => k === "kit" || k === "launcher")) return "It reads this with your next message in its terminal: it started before the last update.";
    return resets ? `It reads this when your Claude limit resets, at ${resets}.` : "It reads this within a few seconds.";
  }
  if (["working", "compacting", "live", "running"].includes(state)) return "It reads this when its turn ends.";
  if (state === "not-reporting") return "It has stopped reporting, so it may not read this until it is restarted.";
  // Not in the list, or the list is not read yet, or skein cannot tell: nothing is said of it.
  if (!state || state === "unknown") return "";
  return "It is not running, and reads this once it starts.";
}

// The tool whose dialog is the agent's own question to its person (`permask::QUESTION_TOOL`).
export const INBOX_QUESTION_TOOL = "AskUserQuestion";

// The tool whose dialog puts the agent's plan to its person (`permask::PLAN_TOOL`, SKEIN-2028).
export const INBOX_PLAN_TOOL = "ExitPlanMode";

// The agent's plan, as its permission row carries it, or null for a row that is no plan: the
// plan's markdown as the engine gave it (empty when it gave none, and the plan is then in its
// terminal) and where the engine keeps it.
export function inboxPlan(item) {
  const p = item && item.permission;
  if (!p || p.tool !== INBOX_PLAN_TOOL) return null;
  const input = p.input && typeof p.input === "object" ? p.input : {};
  const plan = typeof input.plan === "string" ? input.plan : "";
  const file = typeof input.planFilePath === "string" ? input.planFilePath : "";
  return {
    plan,
    file,
    // Whatever else approving it approves, such as the commands it asks to run without a prompt.
    fields: inboxFields(input, [plan && "plan", file && "planFilePath"]),
  };
}

// The agent's own question dialog, as its permission row carries it (SKEIN-1369), or null for a
// row that is no such dialog: each question with its header, its options' labels and notes, and
// whether several may be picked. `form` is whether it takes a form with one Send, because it asks
// more than one question or lets several options be picked; one question with one pick answers on
// the press, as a box's question does. Every word is the box's, escaped by the page.
export function inboxDialog(item) {
  const p = item && item.permission;
  if (!p || p.tool !== INBOX_QUESTION_TOOL) return null;
  const text = v => (typeof v === "string" ? v : "");
  const qs = p.input && Array.isArray(p.input.questions) ? p.input.questions : [];
  const questions = qs
    .filter(q => q && text(q.question).trim())
    .map(q => ({
      question: q.question,
      header: text(q.header),
      options: (Array.isArray(q.options) ? q.options : [])
        .filter(o => o && text(o.label))
        .map(o => ({ label: o.label, note: text(o.description) })),
      multi: q.multiSelect === true,
    }));
  if (!questions.length) return null;
  const previews = qs.some(q => q && Array.isArray(q.options) && q.options.some(o => o && o.preview));
  return {
    questions,
    form: questions.length > 1 || questions.some(q => q.multi || !q.options.length),
    ...(previews ? { unshown: "Its options come with previews, which only its terminal shows." } : {}),
  };
}

// What a dialog's form answers, from what the owner picked and typed, or null when it answers
// nothing yet. `picks[i]` is the labels picked for question i, `typed[i]` the words typed under it,
// which stand in for its picks, as the dialog's "Other" does. Several labels are joined with ", ",
// in the order the box wrote them, as the engine joins a multi-select answer. A question left with
// neither is left unanswered.
export function inboxDialogAnswers(dialog, picks, typed) {
  if (!dialog) return null;
  const answers = {};
  dialog.questions.forEach((q, i) => {
    const words = String((typed && typed[i]) || "").trim();
    const picked = (picks && Array.isArray(picks[i])) ? picks[i] : [];
    const said = words || q.options.map(o => o.label).filter(l => picked.includes(l)).join(", ");
    if (said) answers[q.question] = said;
  });
  return Object.keys(answers).length ? answers : null;
}

// What a box the Inbox cannot answer for is stuck on (SKEIN-2028): a box row is listed only while
// the box waits on you and no question, prompt or plan row of its own can take the answer (a
// dialog its mod did not carry out, or a stop with no dialog at all), so each line says its
// terminal is the place. With the agent's last message, so the owner reads where it stopped, unless
// that is the item's headline already.
export const INBOX_STUCK = {
  permission: "It is asking permission on its screen, and the ask did not reach the Inbox: answer it in its terminal.",
  question: "It is asking a question on its screen that did not reach the Inbox: answer it in its terminal.",
  "": "It stopped, and is waiting for you: its terminal shows where.",
};
// A box whose last start failed: nothing runs in it, so it has nothing to answer and takes no words.
export const INBOX_NOT_STARTED = "Its last start failed, so nothing is running in it. Opening it starts it again.";
export function inboxStuck(item) {
  if (!item || item.source !== "box") return null;
  const says = item.failed ? INBOX_NOT_STARTED : Object.hasOwn(INBOX_STUCK, item.blocked || "") ? INBOX_STUCK[item.blocked || ""] : INBOX_STUCK[""];
  const last = String(item.last || "");
  return { says, last: last.trim() === String(item.text || "").trim() ? "" : last };
}

// How much of one field of an ask's input is shown before the person asks for the rest.
const INBOX_FIELD_LINES = 12;
const INBOX_FIELD_CHARS = 700;
// Characters that draw as nothing, or that change how the text around them is drawn. Not the two an
// emoji is spelled with, where they follow one.
const INBOX_UNSEEN = /(?<!\p{Extended_Pictographic})[\u200d\ufe0f]|(?!\r\n)[\0-\x08\x0b-\x1f\x7f-\x9f\xad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b\u200c\u200e\u200f\u2028-\u202e\u2060-\u206f\u3164\ufe00-\ufe0e\ufeff\uffa0\ufff0-\ufffb\u{e0000}-\u{e0fff}]/gu;
const inboxSeen = text => text.replace(INBOX_UNSEEN, c => `\\u{${c.codePointAt(0).toString(16)}}`);

// The fields of an ask's input but those in `shown`, each as the page draws it: its name; its text,
// which is the value itself or, for one that is no text, its JSON; what is said of characters in it
// that do not show; and, for a long one, the part drawn first and what is said of the rest.
function inboxFields(input, shown = []) {
  return Object.entries(input).filter(([name]) => !shown.includes(name)).map(([name, value]) => {
    const raw = typeof value === "string" ? value : JSON.stringify(value, null, 2);
    const text = inboxSeen(raw);
    const lines = text.split("\n");
    const start = lines.slice(0, INBOX_FIELD_LINES).join("\n");
    const chars = [...start];
    const first = chars.length > INBOX_FIELD_CHARS ? chars.slice(0, INBOX_FIELD_CHARS).join("") : start;
    const n = v => v.toLocaleString("en-US");
    return {
      name: inboxSeen(name),
      text: text || "(empty)",
      note: text === raw ? "" : "It holds characters that do not show. Each is written here as its code, like \\u{200b}.",
      cut: first === text ? null : {
        text: first,
        says: `This is only its start. All of it is ${n([...text].length)} characters${lines.length > 1 ? ` in ${n(lines.length)} lines` : ""}.`,
      },
    };
  });
}

// What a permission prompt asks, for its panel: the tool, every field of its input, the one that says
// most first (the command, or the file), the subagent whose call it is, and what "Always allow" would
// save. Every one of these is the box's words, escaped by the page. A question dialog is
// `inboxDialog`'s and a plan `inboxPlan`'s, and none of this.
export function inboxPermission(item) {
  const p = item && item.permission;
  if (!p || p.tool === INBOX_QUESTION_TOOL || p.tool === INBOX_PLAN_TOOL) return null;
  const none = p.input === null || p.input === undefined;
  const input = none ? {} : typeof p.input === "object" && !Array.isArray(p.input) ? p.input : { input: p.input };
  const one = ["command", "file_path", "url", "path", "pattern"].find(k => typeof input[k] === "string");
  // The agent's own words for it, which the engine sends with a command, and which are said as such.
  const says = one && typeof input.description === "string" ? inboxSeen(input.description.trim()) : "";
  const fields = inboxFields(one ? { [one]: input[one], ...input } : input, [says && "description"]);
  return {
    tool: inboxSeen(String(p.tool || "")),
    fields,
    // A command alone needs no name over it.
    named: fields.length > 1 || !one,
    unshown: none ? "What it would do did not come with the ask, so it cannot be shown here: read it in its terminal before you allow it."
      : fields.length ? "" : "It gives the tool nothing to work on.",
    says,
    agent: String(p.agent || ""),
    saves: Array.isArray(p.rule_lines) ? p.rule_lines.filter(l => typeof l === "string" && l) : [],
  };
}

// What a box's ask to change a standing rule would change, for its panel (SKEIN-1646): what kind
// of change, the rule text before (one per rule it is about, as they read now) and after, and
// whether it reaches every box of the repo. Every text is the box's or the owner's own words,
// escaped by the page.
const INBOX_RULE_CHANGES = {
  "add": "Add a rule",
  "edit": "Change a rule",
  "retract": "Retract a rule",
  "merge": "Merge rules into one",
  "widen": "Keep a rule in more boxes",
};
export function inboxRule(item) {
  const r = item && item.rule;
  if (!r) return null;
  const strings = v => (Array.isArray(v) ? v : []).filter(t => typeof t === "string");
  const change = String(r.change || "");
  return {
    change,
    what: INBOX_RULE_CHANGES[change] || `Change its rules (${change})`,
    before: strings(r.before),
    // A retract leaves nothing after it, which is said rather than drawn as an empty rule, and a
    // widen leaves the rule's text as it is, so only where it reaches is said.
    after: change === "retract" || change === "widen" ? "" : String(r.text || ""),
    repoWide: (change === "add" || change === "widen") && r.scope === "repo",
    everyBox: (change === "add" || change === "widen") && r.scope === "person",
  };
}

// What accepting and declining a rule ask does, under each answer: the Inbox's and the box's Rules
// tab's (src/web/next/box-rules.js) words for the same two answers.
export function inboxRuleNotes(r) {
  const accept = !r ? "" : r.everyBox ? "Every box in every repo keeps the rule from now on"
    : r.repoWide ? "Every box of its repo keeps the rule from now on"
    : r.change === "retract" ? "The rule is retracted, and no longer kept"
    : r.change === "add" ? "The box keeps the rule from now on"
    : "The rule reads as the box asked, from now on";
  return { accept, decline: "The rules stay as they are" };
}

// A clause made a sentence: trimmed, and closed with a full stop when it does not end in one. Its
// first letter is left alone, because a check's diagnosis can start with a box's name or a command,
// and capitalising either would misname it.
export function inboxSentence(text) {
  const t = String(text || "").trim();
  if (!t) return "";
  return /[.!?]$/.test(t) ? t : `${t}.`;
}

// The boxes that have something in the Inbox that needs you, by name.
export const inboxAsking = queue => [...new Set(inboxItems(queue).map(i => i.box).filter(Boolean))];

// What keeps a selection on the same item across a refresh: the request it was drawn from, or for a
// row that is no request, what it is about.
export function inboxKeyOf(r) {
  const id = r.id || (r.disk && r.disk.id) || "";
  return `${r.source}/${r.name || ""}/${id || r.blocked || ""}`;
}

// The record a request row was drawn from, out of the lists the panels read, or null.
//
// `lists` is `{ asks, packages, writes, identities }`: `/api/fleet/asks`, `/api/fleet/substrate`, and
// `/api/fleet/git-grants`'s `requests` and `identities`. By box and id together: an id is the box's choice, so two
// boxes can file the same one.
export function inboxRecord(item, lists) {
  if (!item || !lists) return null;
  // The identities to pick from are the same for every repo waiting for one.
  if (item.source === "identity") return Array.isArray(lists.identities) ? { identities: lists.identities } : null;
  const list = lists[(INBOX_KINDS[item.source] || {}).record];
  if (!Array.isArray(list)) return null;
  return list.find(x => x && x.id === item.id && x.box === item.box) || null;
}

// Whether the list an item's record is in has not been read, so that no record of it says nothing.
export function inboxRecordUnread(item, lists) {
  const list = item && item.source === "identity" ? "identities" : (INBOX_KINDS[item && item.source] || {}).record;
  return !!list && !Array.isArray((lists || {})[list]);
}

// A question's recommendation and tracker item, as the page may use them: the recommendation
// only when it is one of the options word for word, and the item only in a tracker id's shape
// (`asks::tracker_item`), so the page never marks or names what the server would not act on.
const INBOX_ITEM = /^[A-Z][A-Z0-9]{0,11}-[0-9]{1,9}$/;
export function inboxQuestion(record) {
  const options = (record && Array.isArray(record.options)) ? record.options : [];
  const rec = record && typeof record.recommended === "string" ? record.recommended : "";
  const item = record && typeof record.item === "string" ? record.item : "";
  return { recommended: rec && options.includes(rec) ? rec : "", item: INBOX_ITEM.test(item) ? item : "" };
}

// What the page says once a question's answer is sent: where it went, and whether it reached its
// tracker item (`posted`, from the answer route). `null` for an answer the server said nothing
// about, a dismissal or one with no item.
export function inboxAnswerSaid(box, posted) {
  if (!posted || !posted.item) return null;
  return posted.ok
    ? { ok: true, text: `Sent to ${box}, and posted on ${posted.item}.` }
    : { ok: false, text: `Sent to ${box}, but not posted on ${posted.item}: ${String(posted.why || "the tracker did not say why").replace(/[.\s]+$/, "")}.` };
}

const INBOX_NO_ANSWERS = { choices: [], reply: false, dismiss: null };

// What follows each grant of access to another repo: hours to the route, where 0 means no expiry;
// `reads` for reading it and not pushing to it; and `pair` for every box of this box's repo that
// asks for the same one (`gitgate::decide_for_pair`). Reading only goes first, as the narrowest.
// `asked` is the kind of ask a grant is offered on, for one that is not on both. One with `days` lasts
// as many days as the card's field says, and its `label` is followed by them (`inboxForDays`).
const INBOX_WRITE_GRANTS = [
  { reads: true, days: true, label: "Read only", note: repo => `It can fetch ${repo} and cannot push to it` },
  { reads: true, hours: 0, label: "Read only, with no expiry", note: repo => `It can fetch ${repo} and cannot push to it, until you end it` },
  { asked: "push", hours: 1, label: "Read and push, for 1 hour", note: () => "Then the box has to ask again" },
  { asked: "push", days: true, label: "Read and push", note: () => "Then the box has to ask again" },
  { asked: "push", hours: 0, label: "Read and push, with no expiry", note: () => "Until you end it, for this box and this repo" },
  { asked: "push", hours: 0, pair: true, label: "Always for this pair of repos", note: () => "Any box of this repo that asks to push there is let in" },
  // More than the box asked for, so it says so.
  { asked: "read", hours: 1, label: "Let it push too, for 1 hour", note: repo => `More than it asked for: it can push to ${repo} as well` },
  { asked: "read", days: true, label: "Let it push too", note: repo => `More than it asked for: it can push to ${repo} as well` },
];

// The most days access can be given for, as the route takes it (`request::answer`'s
// `MAX_GRANT_HOURS`); for longer there is no expiry.
export const INBOX_MAX_DAYS = 365;
// The days typed on the card as a number, and `null` for what is not a whole number of them.
export function inboxDays(typed) {
  const text = String(typed ?? "").trim();
  const days = /^[0-9]{1,4}$/.test(text) ? Number(text) : 0;
  return days >= 1 && days <= INBOX_MAX_DAYS ? days : null;
}
const inboxForDays = days => days === 1 ? "for a day" : `for ${days} days`;

// The answers an item offers, numbered as the keys that press them, the narrowest yes always first,
// so the first key never grants more than it must (SKEIN-2085): each is
// `{ label, note, send: { url, method, body } }`, `{ label, open: <box> }` for one only the box's
// terminal can take, or `{ label, login: <runtime> }` for one only the agent's sign-in can, or `{ label, restart: <box> }` for a box to restart. `reply` says whether the item also takes a line typed in the owner's own
// words, and `dismiss` is the quiet answer that is not one of the numbered ones.
//
// `days`, on an ask for access to another repo, is what its field of days holds: the choices that
// last for days follow it, and one whose days cannot be read is `off`, which cannot be pressed.
//
// `words` is where the owner's own words go when they are not the item's answer: to its box, as a
// message, whatever becomes of the item. Every item about a box has one of the two (SKEIN-2085).
export function inboxAnswers(item, record, days = "1") {
  const answers = inboxOwnAnswers(item, record, days);
  if (!item || !item.box || answers.reply || item.failed) return answers;
  // Not before its record is read: the field would turn into the answer's under what was typed.
  if ((INBOX_KINDS[item.source] || {}).record && !record) return answers;
  return { ...answers, words: text => ({ url: `/api/boxes/${encodeURIComponent(item.box)}/say`, method: "POST",
    body: { text, ...(item.group === "finished" ? { finish: item.finish } : {}) } }) };
}
function inboxOwnAnswers(item, record, days) {
  const none = INBOX_NO_ANSWERS;
  if (!item) return none;
  const enc = encodeURIComponent;
  if (item.source === "turn") {
    if (item.group !== "finished") return none;
    return { ...none, dismiss: { label: "Dismiss",
      send: { url: `/api/boxes/${enc(item.box)}/set-aside`, method: "POST", body: { finish: item.finish } } } };
  }
  if (item.source === "box") {
    return { ...none, choices: [{ label: "Open the box", note: item.failed ? "Starts it again" : item.blocked ? "Only its terminal can take this answer" : "Its terminal shows where it stopped", open: item.box }] };
  }
  // A login only the agent's own sign-in can renew (cockpit/src/login.mjs): `login` is the runtime,
  // and the page opens its terminal rather than sending anything.
  if (item.login) {
    return { ...none, choices: [{ label: `Log in to ${item.login}`, note: "Opens its own sign-in in a terminal here; closing it ends the sign-in", login: item.login }] };
  }
  // Boxes at the sign-in screen once the fleet's login works (cockpit/src/login.mjs): `restart` is
  // the box, and the page restarts it as the box view's Restart does, asking first.
  if (Array.isArray(item.restarts) && item.restarts.length) {
    return { ...none, choices: item.restarts.map(name => ({ label: `Restart ${name}`, note: "It is handed the fleet's login as it starts again", restart: name })) };
  }
  // A repo waiting for its identity: each identity there is, a new one, then none. `identities` is
  // the form the page opens on GitHub identities; the ask stays until one is chosen here. Saved as the repo's own
  // setting, where its page and GitHub identities save it (SKEIN-2031).
  if (item.source === "identity") {
    if (!record) return none;
    const choose = identity => ({ url: `/api/repos/${enc(item.id)}/settings`, method: "POST", body: { identity } });
    return { ...none, choices: [
      ...record.identities.map(i => {
        const name = (i.name || "").trim() || i.id;
        return { label: name, note: `Its boxes act as ${name}, with the tokens allowed for this repo`, send: choose(i.id) };
      }),
      { label: "Add an identity", note: "Opens GitHub identities to make one; then come back and choose it here", identities: "new" },
      { label: "No identity", note: "Its boxes get no GitHub token, and you are not asked again", send: choose("") },
    ] };
  }
  // Every answer below is sent to the one reply path, by the row's ref: the ref names the box and
  // the request, and the body is what the card showed and what was chosen (src/reply.rs). A row
  // the server gave no ref has nothing it could be answered by, so it offers no answer.
  const answer = body => ({ url: `/api/queue/${enc(item.ref)}`, method: "POST", body });
  const kind = INBOX_KINDS[item.source];
  if (!kind || !kind.answers || !item.ref || (kind.record && !record)) return none;
  return kind.answers(item, record, answer, days);
}
function inboxQuestionAnswers(_, record, answer) {
  const q = inboxQuestion(record);
  const shown = { question: record.question || "", options: record.options || [],
    recommended: q.recommended, item: q.item };
  const send = body => answer({ ...shown, ...body });
  // The box's recommendation first and marked; the rest in the box's order. Only the order
  // drawn changes: what is sent is the options as the box wrote them.
  const order = q.recommended ? [q.recommended, ...shown.options.filter(o => o !== q.recommended)] : shown.options;
  return {
    choices: order.map(o => ({ label: o, note: o === q.recommended ? "Recommended" : "", recommended: o === q.recommended,
      send: send({ answer: o }) })),
    reply: true,
    dismiss: { label: "Dismiss", send: send({ dismiss: true }) },
    // The typed line's answer, built the same way (`inboxReply`).
    send,
  };
}
function inboxPackageAnswers(_, record, answer) {
  const shown = { kind: record.kind || "", packages: record.packages || [] };
  const send = (approve, remember) => answer({ approve, remember, ...shown });
  return { ...INBOX_NO_ANSWERS, choices: [
    { label: "Approve once", note: "Installed now; a rebuilt sandbox comes back without it", send: send(true, false) },
    { label: "Approve", note: "Installed for every box, and again after a rebuild", send: send(true, true) },
    // A denial never records anything (`decideSubq`'s rule on the current page).
    { label: "Deny", note: "Nothing is installed", send: send(false, false) },
  ] };
}
function inboxWriteAnswers(item, record, answer, typed) {
  const repo = record.repo || "";
  const asked = record.reads_only ? "read" : "push";
  // A grant the host says it cannot serve is not offered: the route can only refuse it
  // (`inboxWriteBlocked` and `inboxReadBlocked` say why, and what to do).
  const cannot = { push: !!inboxWriteBlocked(item, record), read: !!inboxReadBlocked(item, record) };
  const grants = INBOX_WRITE_GRANTS.filter(g => !cannot[g.reads ? "read" : "push"] && (!g.asked || g.asked === asked));
  const days = inboxDays(typed);
  const choice = g => {
    if (g.days && !days) return { label: `${g.label}, for some days`, note: `Type a whole number of days, 1 to ${INBOX_MAX_DAYS}`, off: true };
    return { label: g.days ? `${g.label}, ${inboxForDays(days)}` : g.label, note: g.note(repo),
      send: answer({ approve: true, hours: g.days ? days * 24 : g.hours, ...(g.pair ? { pair: true } : { reads_only: !!g.reads }), repo }) };
  };
  return { ...INBOX_NO_ANSWERS, ...(grants.some(g => g.days) ? { days: String(typed ?? "") } : {}), choices: [
    ...grants.map(choice),
    { label: "Deny", note: "The box gets no access to it", send: answer({ approve: false, hours: 24, repo }) },
  ] };
}
function inboxDiskAnswers(item, _, answer) {
  if (!item.disk || !item.disk.id || !item.disk.mb) return INBOX_NO_ANSWERS;
  const send = approve => answer({ mb: Number(item.disk.mb), approve });
  return { ...INBOX_NO_ANSWERS, choices: [
    { label: "Approve", note: `Raise its allowance to ${inboxGb(item.disk.mb)}`, send: send(true) },
    { label: "Deny", note: "Its allowance stays as it is", send: send(false) },
  ] };
}
function inboxPermissionAnswers(item, _, answer) {
  const p = item.permission;
  if (!p || !item.id) return INBOX_NO_ANSWERS;
  const dialog = inboxDialog(item);
  if (dialog) {
    // The agent's own question: answered with what was chosen for each question, or dismissed;
    // never allowed. The questions are echoed back as they came, as a prompt's input is.
    const say = body => answer({ tool: p.tool, input: p.input, rules: p.rules, ...body });
    const answering = answers => say({ decision: "answer", answers });
    const dismiss = { label: "Dismiss", send: say({ decision: "deny" }) };
    if (dialog.form) return { ...INBOX_NO_ANSWERS, dismiss, form: dialog, formSend: answering };
    const one = dialog.questions[0];
    return {
      choices: one.options.map(o => ({ label: o.label, note: o.note, send: answering({ [one.question]: o.label }) })),
      reply: true,
      dismiss,
      // The typed line's answer (`inboxReply`), the dialog's "Other".
      send: ({ answer: line }) => answering({ [one.question]: line }),
    };
  }
  // A question dialog with no question in it has nothing to answer, and is never a tool to allow.
  if (p.tool === INBOX_QUESTION_TOOL) return INBOX_NO_ANSWERS;
  if (p.tool === INBOX_PLAN_TOOL) {
    // The agent's plan (SKEIN-2028): approved once, which lets it leave plan mode and act, or
    // sent back, with words for the agent or without. Never "always": a rule would approve the
    // plans to come, unseen. Only the cockpit approves; a chat may send it back.
    const say = body => answer({ tool: p.tool, input: p.input, rules: p.rules, ...body });
    return {
      choices: [{ label: "Approve", note: "It leaves plan mode and starts on this plan", send: say({ decision: "allow" }) }],
      reply: true,
      replyLabel: "Send back",
      replyHint: "Send it back with what to change…",
      dismiss: { label: "Send back without a word", send: say({ decision: "deny" }) },
      send: ({ answer: line }) => say({ decision: "deny", said: line }),
    };
  }
  // Echoed back unchanged: the route refuses the answer unless they are what the ask says now.
  const send = decision => answer({ tool: p.tool, input: p.input, rules: p.rules, decision });
  const saves = Array.isArray(p.rule_lines) ? p.rule_lines.filter(Boolean) : [];
  return { ...INBOX_NO_ANSWERS, choices: [
    { label: "Allow", note: "It runs, this once", send: send("allow") },
    // Only when the engine offered rules to save: "always" saves exactly those.
    ...(saves.length ? [{ label: "Always allow", note: `Also saves ${saves.join("; ")}`, send: send("always") }] : []),
    { label: "Deny", note: "It does not run", send: send("deny") },
  ] };
}
function inboxRuleAnswers(item, _, answer) {
  if (!item.rule || !item.id || !item.box) return INBOX_NO_ANSWERS;
  // The ask's id is all either answer sends: skein answers its own copy of the ask, which is what
  // the panel showed, and refuses an accept when the box's record says something else by then.
  const send = action => answer({ action });
  const notes = inboxRuleNotes(inboxRule(item));
  return { ...INBOX_NO_ANSWERS, choices: [
    { label: "Accept", note: notes.accept, send: send("accept") },
    { label: "Decline", note: notes.decline, send: send("decline") },
  ] };
}

// Why a write-access request cannot be granted yet, and what the owner can do about it, or null
// when it can be (SKEIN-1706). The reason is the host's (`gitgate::list` sets `blocked` on a
// pending request, and `refusal` is the same in parts): nothing can mint a token for the
// repository, or the box's identity may not act for it at all — a box of a repository that lives
// only on this machine has none. `step` is the next step in this page's words, and `setting` the
// Settings page it is taken on, when there is one: a missing token is added on GitHub identities,
// and so is the identity of a box's own repository that has none yet (`unassigned`, SKEIN-1717),
// in the Identity column beside it there, or that the owner set to none (`declined`); any other identity's refusal no token fixes, so Deny is all that is
// left to do.
//
// It is about pushing. What stops reading only is `inboxReadBlocked`'s, and while that can be given
// the item can be answered, so nothing here says it can only be denied.
export function inboxWriteBlocked(item, record) {
  if (!item || item.source !== "git-write" || !record) return null;
  const blocked = String(record.blocked || "").trim();
  if (!blocked) return null;
  const parts = record.refusal && typeof record.refusal === "object" ? record.refusal : null;
  const says = String((parts && parts.says) || "").trim();
  // Without the parts, the host's whole sentence, step included, is all there is to show.
  if (!says) return { says: blocked, step: "", setting: "" };
  const repo = record.repo || "that repository";
  const only = record.read_blocked ? " Until then it can only be denied." : " Until then you can let it read only.";
  if (parts.by === "credential") {
    return { says, setting: "identities",
      step: `Add a token that covers ${repo} to the identity this box acts as, on GitHub identities, then grant this.${only}` };
  }
  if (parts.by === "unassigned") {
    return { says, setting: "identities",
      step: "Choose an identity for this box's own repo in the Identity column beside it, on GitHub identities, then grant this. Until then it can only be denied." };
  }
  if (parts.by === "declined") {
    return { says, setting: "identities",
      step: "You set this box's own repo to No identity. To allow this, choose an identity for it in the Identity column beside it, on GitHub identities, then grant this. Until then it can only be denied." };
  }
  if (parts.by === "unread") {
    return { says, setting: "identities", step: "GitHub identities says which file to mend. Once skein can read it, this can be granted." };
  }
  return { says, setting: "", step: record.read_blocked
    ? "Adding a token does not change this, so denying it is the only answer it can take."
    : "Adding a token does not change this. You can let it read only." };
}

// Why a request cannot be granted for reading only now, or null when it can be: the host's sentence,
// its step included (`gitgate::list` sets `read_blocked` on a pending request). Said before anything
// is pressed. Null too when nothing about the box can be granted for one and the same reason, which
// `inboxWriteBlocked` has said already.
export function inboxReadBlocked(item, record) {
  if (!item || item.source !== "git-write" || !record) return null;
  const says = String(record.read_blocked || "").trim();
  return says ? { says, setting: "identities" } : null;
}

// Which access a box asks for, since its item is headed by the repository alone; "" for any other
// item, or one whose record has not been read.
export function inboxAsksFor(item, record) {
  if (!item || item.source !== "git-write" || !record || !record.repo) return "";
  return record.reads_only ? `It asks to read ${record.repo}, and not to push to it.` : `It asks to push to ${record.repo}.`;
}

// What a request card says stops it, one line for each: why it cannot be let push, then why it
// cannot be let read only. A box whose own repo has no identity it can act as is told once.
export function inboxAccessBlocked(item, record) {
  const push = inboxWriteBlocked(item, record);
  const read = inboxReadBlocked(item, record);
  const by = push && record.refusal && record.refusal.by;
  const once = read && push && by && by !== "credential";
  return [
    push && { lab: once ? "Why it cannot be granted yet" : "Why it cannot be let push yet", ...push },
    // The page both are taken on is offered once.
    read && !once && { lab: "Why reading only is not possible now", step: "", ...read, setting: push && push.setting ? "" : read.setting },
  ].filter(Boolean);
}

// What sends the typed line: the answer to an ask that takes one in the owner's words, or a message
// to its box; null when there is nothing typed to send, or nowhere for it to go.
export function inboxReply(answers, typed) {
  const line = String(typed || "").trim();
  if (!answers || !line) return null;
  if (answers.reply) return answers.send({ answer: line });
  return answers.words ? answers.words(line) : null;
}

// Which keys do something on the item open, as `[keys, what they do]`, for the hint under the
// Inbox's title: none with nothing open, and no key that would do nothing.
export function inboxHints(item, answers, many) {
  if (!item) return [];
  const n = Math.min(9, answers ? answers.choices.length : 0);
  const out = [];
  if (many) out.push([["j", "k"], "move"]);
  if (n) out.push([Array.from({ length: Math.min(3, n) }, (_, i) => String(i + 1)), "answer"]);
  if (answers && (answers.reply || answers.words)) out.push([["r"], "reply"]);
  if (item.box) out.push([["\u21b5"], "open box"]);
  return out;
}

function inboxGb(mb) {
  const gb = Number(mb) / 1024;
  return `${Number.isInteger(gb) ? gb : gb.toFixed(1)} GB`;
}

// Everything decided, newest first, from the three request lists, the boxes' rule asks
// (`lists.rules`, `/api/fleet/rule-asks`, SKEIN-1664) and their disk asks (`lists.disks`,
// `/api/fleet/disk-asks`, SKEIN-1634): `{ what, text, box, at }`. A decision whose time cannot be
// read is left out, since it cannot be placed.
export function inboxDecided(lists) {
  const out = [];
  for (const { decided } of Object.values(INBOX_KINDS)) {
    if (!decided) continue;
    const [list, says] = decided;
    for (const d of (lists && lists[list]) || []) {
      const [what, text] = (d && says(d)) || [];
      const at = new Date((d && d.decided) || "").getTime();
      if (what && !Number.isNaN(at)) out.push({ what, text, box: d.box || "", at });
    }
  }
  return out.sort((x, y) => y.at - x.at);
}

function inboxQuestionDecided(a) {
  const what = {
    // `late`: the box had gone on to another turn when the answer reached it, and was told so.
    answered: `Answered "${a.answer || ""}"${a.late ? ", after the box had moved on" : ""}`,
    dismissed: "Dismissed",
    // Taken back by the box before anyone answered (SKEIN-1517). A replaced one is not listed:
    // its newer version is the card, and its answer is that one's.
    withdrawn: `Withdrawn by ${a.box || "the box"}`,
  }[a.state];
  return [what, a.question || ""];
}

// An answered rule ask in one line: the change and the rule's words, the box's or the owner's.
function inboxRuleLine(r) {
  const before = Array.isArray(r.before) ? r.before.filter(t => typeof t === "string") : [];
  const text = String(r.text || "");
  switch (r.change) {
    case "add": return `${r.scope === "repo" ? "a rule for every box of its repo" : "a standing rule"}: ${text}`;
    case "edit": return `a standing rule changed to: ${text}`;
    case "retract": return `retracting a standing rule${before[0] ? `: ${before[0]}` : ""}`;
    case "merge": return `${before.length || (Array.isArray(r.ids) ? r.ids.length : 0)} standing rules merged into: ${text}`;
    default: return `a change to its standing rules (${String(r.change || "")})`;
  }
}

// What was decided today, in the reader's own day (`now` is a Date in their zone), newest first.
export function inboxAnsweredToday(lists, now) {
  const day = d => `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
  const today = day(now);
  return inboxDecided(lists).filter(x => day(new Date(x.at)) === today);
}

// Who a message is by, as the page says it, from the role the server decided (`transcript::whose`):
// "system" is what Claude Code, a plugin or another agent put where the person's words go.
export function saidBy(role) {
  return role === "assistant" ? "agent" : role === "harness" ? "system" : "you";
}

// "Leading up to this": the transcript's messages before the ask, as lines of
// `{ time, who, text }`. The person's own words are "you", what was put in their place is "system"
// (`saidBy`), and the agent's turn is its text, or the tools it called when it said nothing. One
// line each, cut at `max` characters: a step, not a page.
export function inboxSteps(view, max = 160) {
  const msgs = view && Array.isArray(view.messages) ? view.messages : [];
  return msgs.filter(m => m && !m.sidechain).map(m => {
    const said = String(m.text || "").replace(/\s+/g, " ").trim();
    const tools = Array.isArray(m.tools) ? m.tools.join(", ") : "";
    let text = m.role === "assistant" ? (said || tools) : said;
    if (text.length > max) text = text.slice(0, max - 1) + "…";
    const d = new Date(m.ts || "");
    const two = n => String(n).padStart(2, "0");
    return {
      time: Number.isNaN(d.getTime()) ? "" : `${two(d.getHours())}:${two(d.getMinutes())}`,
      who: saidBy(m.role),
      text,
    };
  }).filter(s => s.text);
}

// The Inbox's keys, as an action, or null. `ctx` is `{ inField, onControl, dialogOpen, open, moved }`:
// inside a field only Escape is the Inbox's; on a focused control, a button or a link that is not a
// request's row, Enter is the control's own press; `open` is whether an item is open as a panel over
// the list; `moved` is whether the page itself selected the item shown, after an answer took the one
// before it, and until the person has chosen it (`inboxKeyChooses`) no digit answers it. A key held
// down presses once: its repeats answer nothing and open nothing.
//
//   j / ↓  next item        k / ↑  previous       1…9  that answer
//   r      reply field      ↵      open the box   esc  close the panel
export function inboxKeyFor(e, ctx = {}) {
  if (!e || e.metaKey || e.ctrlKey || e.altKey || ctx.dialogOpen) return null;
  if (e.key === "Escape") return ctx.inField || ctx.open ? "close" : null;
  if (ctx.inField) return null;
  if (e.key === "j" || e.key === "ArrowDown") return "next";
  if (e.key === "k" || e.key === "ArrowUp") return "previous";
  if (e.key === "r") return "reply";
  if (e.key === "Enter") return ctx.onControl || e.repeat ? null : "open-box";
  if (/^[1-9]$/.test(e.key)) return e.repeat || ctx.moved ? null : `answer-${e.key}`;
  return null;
}
// Whether a key says the person is at the item now shown: any but an answer's digit, a repeat of one
// held down since the item before, or a modifier alone.
export function inboxKeyChooses(e) {
  return !!e && !e.repeat && !/^[0-9]$/.test(e.key) && !["Shift", "Control", "Alt", "Meta", "CapsLock"].includes(e.key);
}

// The key of the item `d` steps from `key` (1 down, -1 up), clamped at the ends; the first item
// when nothing is selected or the selection is gone.
export function inboxStep(items, key, d) {
  if (!items.length) return null;
  const i = items.findIndex(x => x.key === key);
  if (i < 0) return items[0].key;
  return items[Math.max(0, Math.min(items.length - 1, i + d))].key;
}

// How long a card that changed keeps its answers disabled: until it has stood still this long, so
// a box rewriting its question in a loop cannot have its newest version answered unseen
// (docs/designs/one-outbox.md §4, flooding).
export const INBOX_STILL_MS = 5000;

// What a question's card says about the question it replaced or asks again (SKEIN-1517), or null
// when it is neither. `now` is milliseconds; `when` turns an RFC 3339 time into the owner's own
// clock time, such as 10:05.
//
// * `changed`: it took a waiting question's card. Its words, the version it replaced, and whether
//   it has stood still for INBOX_STILL_MS (`still`), with how long until it has (`waitMs`).
// * `again`: it names one already answered, dismissed, withdrawn or replaced, so it is a new
//   question asked again.
export function inboxChanged(record, now, when) {
  if (!record) return null;
  if (record.supersedes) {
    const at = new Date(record.changed || "").getTime();
    const waitMs = Number.isNaN(at) ? 0 : Math.max(0, at + INBOX_STILL_MS - now);
    const before = record.before && typeof record.before === "object" ? record.before : null;
    return {
      text: `Changed by the box at ${Number.isNaN(at) ? "an unknown time" : when(record.changed)}`,
      before: before ? { question: String(before.question || ""), options: Array.isArray(before.options) ? before.options.map(String) : [] } : null,
      still: waitMs === 0,
      waitMs,
    };
  }
  const again = record.again && typeof record.again === "object" ? record.again : null;
  if (again && again.state) {
    const at = new Date(again.at || "").getTime();
    return { text: `Asks again; the last request was ${again.state}${Number.isNaN(at) ? "" : ` at ${when(again.at)}`}`,
      before: null, still: true, waitMs: 0 };
  }
  return null;
}

// What the card says when its answer was refused because the box withdrew or replaced the question
// first (the answer route's 409, `{ stale, box, by, at }`), or null for any other refusal. `when`
// is `inboxChanged`'s. A withdrawn question's typed answer goes with its card (the owner's answer
// 4); a replaced one's card is its newer version, `by`.
export function inboxStale(refusal, when) {
  if (!refusal || typeof refusal !== "object") return null;
  const box = String(refusal.box || "The box");
  const at = new Date(refusal.at || "").getTime();
  const time = Number.isNaN(at) ? "" : ` at ${when(refusal.at)}`;
  if (refusal.stale === "withdrawn") return { text: `${box} withdrew this${time}. Nothing was sent.`, withdrawn: true, by: "" };
  if (refusal.stale === "superseded") {
    return { text: `${box} changed this${time}. Nothing was sent; answer its new version.`, withdrawn: false, by: String(refusal.by || "") };
  }
  return null;
}

// What the card says when its answer was refused, from the refusal (`refusalOf`, answer.mjs). The box
// withdrew or replaced the question first ([`inboxStale`]); or another answer got there first, the
// route's 409 in words (SKEIN-1564), which says what that answer was and is said whole, and the
// card is `answered`, so a line typed on it goes; or the server's own words, and the status when
// it gave none.
export function inboxRefused({ status, error, answer }, when) {
  const stale = inboxStale(answer, when);
  if (stale) return { text: stale.text, withdrawn: stale.withdrawn, answered: false };
  return { text: error || `Not recorded (HTTP ${status}).`, withdrawn: false, answered: status === 409 && !!error };
}

// What a narrow window's list says of the ask that was open over it and went away (`key`, `inboxKeyOf`'s),
// or "" for an item that is no ask. Only the requests skein keeps a record of say what became of
// them; a prompt answered in its box's terminal, and one whose turn was stopped, both just go.
export function inboxLeftSays(key, lists) {
  const [, source, name, id] = /^([^/]+)\/([^/]*)\/(.*)$/.exec(String(key || "")) || [];
  const { answers, decided: [from, decidedAs] = [] } = INBOX_KINDS[source] || {};
  if (!answers && source !== "identity" && source !== "box") return "";
  const list = (lists || {})[from];
  const was = Array.isArray(list) && list.find(x => x && x.id === id && x.box === name);
  if (was && was.state === "withdrawn") return `${name} withdrew the request you had open.`;
  if (was && decidedAs(was)[0]) return `The request you had open from ${name} was answered elsewhere.`;
  return `The request you had open from ${name} is no longer waiting. It may have been answered elsewhere.`;
}

// The item that took over a question's card, when the item `key` names is gone from `items`: the
// question of the same box whose record says it supersedes that one. Its key, or null. So the
// selection, and what the owner was typing, stay on the card as it changes (the owner's answer 3).
export function inboxSuccessor(items, key, lists) {
  const m = /^question\/([^/]*)\/(.+)$/.exec(String(key || ""));
  if (!m || !Array.isArray(items)) return null;
  const [, box, id] = m;
  const next = items.find(i => i.source === "question" && i.box === box
    && (inboxRecord(i, lists) || {}).supersedes === id);
  return next ? next.key : null;
}
