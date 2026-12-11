// The mailbox at /next, read only (SKEIN-1726): what each message between boxes says, who it is
// from as far as skein can tell, and who it was for. Pure: the page part (src/web/next/mailbox.js)
// asks `GET /api/mailbox` and draws what these say. Nothing is sent from /next.

// Who a message was for, in words. `broadcast`, `all-projects` and `project:<id>` are the
// addresses `src/mailbox.rs` reads as more than one box; anything else is one box's name.
export function mailboxTo(to) {
  if (!to) return "?";
  if (to === "broadcast") return "every box";
  if (to === "all-projects") return "every project";
  if (to.startsWith("project:")) return `project ${to.slice("project:".length)}`;
  return to;
}

// The rows to draw, in the server's order (newest first). `sender` is the server's attribution,
// and it is shown as it came: "you" for what skein itself delivered, and a box's own claim, named
// as unchecked, for the rest. `null` when the answer is not a list, so the page can say it could
// not read the mailbox rather than draw an empty one.
export function mailboxRows(answer) {
  if (!Array.isArray(answer)) return null;
  return answer.map(m => ({
    from: (m && m.sender) || "?",
    fromYou: !!m && m.sender === "you",
    to: mailboxTo(m && m.to),
    kind: (m && m.kind) || "note",
    branch: (m && m.branch) || "",
    at: (m && m.ts) || "",
    body: (m && m.body) || "",
    gone: !!(m && m.recipientGone),
    seenBy: (m && Array.isArray(m.seenBy) ? m.seenBy : []).filter(s => typeof s === "string" && s),
  }));
}

// The line under the title.
export function mailboxCount(rows) {
  if (!rows) return "";
  if (!rows.length) return "no messages";
  return rows.length === 1 ? "1 message" : `${rows.length} messages`;
}
