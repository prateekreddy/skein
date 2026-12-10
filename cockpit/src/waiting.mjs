// Why a running box has not moved onto a new version yet, in a sentence (SKEIN-1680).
//
// A box behind a rollout is restarted onto it only while it is truly idle, and Settings → Update
// used to say of every such box that it "moves when next idle" and nothing more: a box that was
// mid-turn, one with a dev server left running, and one that will never move by itself all read
// the same. `w` is the server's reading of one box, the same one that decides the restart
// (`fleet::versions::waiting`): `name`, `why`, and `what` the reason is about.
//
// A `why` this page does not know is a server newer than the page: it is said as not known, never
// as idle, so a new reason cannot be shown as "about to move".
const cannotTell = (name, because) => `skein cannot tell whether ${name} is idle: ${because}. It moves once that can be read.`;

export function waitingReason(w) {
  const name = String(w && w.name || "a box");
  const what = Array.isArray(w && w.what) ? w.what.map(String) : [];
  switch (w && w.why) {
    case "idle": {
      const minutes = Number(what[0]);
      const stretch = minutes > 0 ? `${minutes} minute${minutes === 1 ? "" : "s"}` : "a while";
      return `${name} is idle. It moves once it has stayed idle for ${stretch}.`;
    }
    case "turn":
      return `${name} is in the middle of a turn. It moves once the turn is over.`;
    case "asking":
      return `${name} is asking you something in its session. It moves once you have answered and its turn is over.`;
    case "subagents": {
      const n = Number(what[0]);
      return `${name} has ${n > 1 ? `${n} subagents` : "a subagent"} still running. It moves once ${n > 1 ? "they have" : "it has"} finished.`;
    }
    case "owner":
      return `${name} is waiting for your answer to something it asked for. It moves once you have answered.`;
    case "processes":
      return what.length
        ? `${name} has something else running: ${what.join(", ")}. It moves once that has stopped.`
        : `${name} has something else running. It moves once that has stopped.`;
    case "no-facts":
      return `${name} will not move by itself: its session started before skein could tell a finished turn from one with a subagent still at work. Restart it once, and after that it moves when idle.`;
    case "not-reporting":
      return cannotTell(name, "its session is not reporting what it is doing");
    case "requests-unread":
      return cannotTell(name, "what it has asked of you could not be read");
    case "processes-unread":
      return cannotTell(name, "what is running in it could not be read");
    default:
      return `skein cannot tell why ${name} has not moved yet.`;
  }
}

// The line above the reasons: how many boxes are still to move.
export function waitingCount(list) {
  const n = Array.isArray(list) ? list.length : 0;
  return n === 1 ? "1 running box has not moved onto it yet." : `${n} running boxes have not moved onto it yet.`;
}
