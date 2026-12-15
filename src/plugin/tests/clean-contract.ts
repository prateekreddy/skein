// One input, one answer, at both doors of skein's clean (docs/decisions/skein-is-a-mod.md, "The
// shape a feature takes"): the `skein_clean` MCP tool and `skein-mcp clean` on the command line,
// which `/skein clean PATH` runs.
//
// Each case is a list of paths and the answer skein gives for it: the result, and the sentence for
// the agent after it. `tests/plugin_tools.rs` (`both_doors_of_clean_give_the_contracts_answer`)
// plants the fixture its other clean tests plant, under a directory written here as `/fixture`,
// and holds the MCP tool and the command line to these answers. Then `band.test.tsx` hands the
// command line's answer to `/skein clean PATH` and holds it to the same sentence.
//
// `free` is the box filesystem's free bytes before the clean and after it, as the Rust test makes
// skein-mcp read them (`SKEIN_TOOLS_FAKE_FREE`): a clean reports what it measured freeing, never
// more than the removed items held, and keeps the list's figure as `listed_bytes` (SKEIN-1609).
// The second case is the pnpm `node_modules` a box was told would free 0.1G and freed 1M: its
// packages are links into the store, which stays.
//
// Read by the Rust test as JSON: everything after `CLEAN_CONTRACT = ` must stay JSON.

export const CLEAN_CONTRACT = [
  {
    "paths": ["/fixture/fleet/web-main/home/.cache/pip"],
    "free": [1073741824, 1073745920],
    "result": {
      "removed": ["/fixture/fleet/web-main/home/.cache/pip"],
      "freed_bytes": 4096,
      "listed_bytes": 4096,
      "failed": []
    },
    "said": "skein: removed 1, about 1M. This box's disk is measured again at skein's next look, a minute away at most."
  },
  {
    "paths": ["/fixture/fleet/web-main/tree/web/node_modules"],
    "free": [1073741824, 1074790400],
    "result": {
      "removed": ["/fixture/fleet/web-main/tree/web/node_modules"],
      "freed_bytes": 1048576,
      "listed_bytes": 104857600,
      "failed": []
    },
    "said": "skein: removed 1, which freed about 1M of the 100M listed: the rest was files also linked from outside it, or other work wrote to the disk meanwhile. This box's disk is measured again at skein's next look, a minute away at most."
  },
  {
    "paths": ["/fixture/fleet/web-main/tree/target/debug"],
    "free": [1073741824, 1073750016],
    "result": {
      "removed": ["/fixture/fleet/web-main/tree/target/debug"],
      "freed_bytes": 8192,
      "listed_bytes": 8192,
      "failed": []
    },
    "said": "skein: removed 1, about 1M. This box's disk is measured again at skein's next look, a minute away at most."
  },
  {
    "paths": ["/fixture/fleet/web-main/home/.cache/agent-notes"],
    "free": [1073741824],
    "result": {
      "error": "not-on-the-list",
      "paths": ["/fixture/fleet/web-main/home/.cache/agent-notes"]
    },
    "said": "skein: removed nothing. Not on this box's list now: /fixture/fleet/web-main/home/.cache/agent-notes. Call skein_clean with no paths to see what can be removed."
  },
  {
    "paths": ["/fixture/fleet/web-main/home/.cache/skein/claude/claude-1000/-p/old"],
    "free": [1073741824],
    "result": {
      "error": "not-safe-now",
      "paths": [
        {
          "path": "/fixture/fleet/web-main/home/.cache/skein/claude/claude-1000/-p/old",
          "why": "its session is running in this box"
        }
      ]
    },
    "said": "skein: removed nothing. /fixture/fleet/web-main/home/.cache/skein/claude/claude-1000/-p/old: its session is running in this box."
  }
]
