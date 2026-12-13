// The note beside a Settings control that an environment variable is holding right now.
//
// Said only while it is true (the owner, 2026-09-27). `held` is the server's answer — which fields
// a variable holds, and which variable (`config::held_by_env`) — so a note that is always there,
// true or not, cannot come back: nothing held, nothing said.
//
// Every field the environment can hold is a switch, and a switch can only be held OFF, because an
// environment variable may only turn things off (`config::env_holds_off`). The one left is
// `box_plugin`: AI enrichment, review summaries and the review model went with the old page
// (SKEIN-1735).

export function heldNote(field, held) {
  const name = held && held[field];
  if (!name || !/^[A-Z0-9_]+$/.test(name)) return "";
  return `held off by <code>$${name}</code>`;
}
