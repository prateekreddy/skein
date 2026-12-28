// **What skein and a box write for each other to read, described once** (SKEIN-2132): one sample of
// each file, with every field its writer can write. Not a state a box is ever in: it is the list of
// names and types both sides are held to.
//
// A new field is added here and where it is written. What fails when a side and this disagree,
// naming the file and the field:
//
// * skein's side: `tests/box_files.rs` holds the server's own types to it, both what they write and
//   what they read of `mod.json`;
// * the box's tools (`skein-mcp`, `skein-job`, `skein-resources`, `skein-more-time`, the status line,
//   `mailbox.sh`): the same test runs each over it, and a name one asks for that is not here fails;
// * the hooks: `box-files.test.tsx`, for what they read and for the `mod.json` they write.
//
// **What is promised to a box on an older plugin.** A box runs the plugin it started with until it
// restarts, beside a server that may be newer. So:
//
// * every file skein writes: a name keeps its meaning and its type, and a field is only added. One
//   goes once the plugin of the last release does not read it, which
//   `SKEIN_BOX_FILES_BIN=<that plugin's bin/> cargo test --test box_files` answers;
// * `repo.json`: besides, a change that breaks that raises `schema`, and a tool that knows only the
//   older one says so and reads nothing;
// * `mod.json`, the box's own word: the server reads a missing field as not said, and a file of
//   another `shape` as no file.
//
// `mod.json`'s `heart` and `limit.percentUsed` are for whoever looks at the file: skein does
// not read them.
//
// Read by the Rust test as JSON: everything after `BOX_FILES = ` must stay JSON. The two stamps are
// replaced by now and by a few minutes from now, and `/fixture` by a directory of the test's own.

export const BOX_FILES = {
  "resources.json": {
    "at": "2026-01-01T00:00:00Z",
    "disk": { "mb": 20480, "limit_mb": 25600, "fleet": "over", "fleet_over_by_mb": 2048, "measured_at": "2026-01-01T00:00:00Z" },
    "cpu": { "cores": 1.5, "usage_usec": 123456789 },
    "memory": {
      "anon": 2147483648,
      "cache": 1073741824,
      "high": 8589934592,
      "max": 9663676416,
      "throttled": 12,
      "throttled_per_min": 84.5,
      "read_at": "2026-01-01T00:00:00Z",
      "oom_kills": 1
    },
    "pids": { "current": 312, "max": 8192 },
    "asks": [
      {
        "kind": "disk",
        "why": "allowance",
        "amount": 1228,
        "live_mb": 512,
        "since": "2026-01-01T00:00:00Z",
        "crossing_id": "disk-1",
        "hold": "the disk hold",
        "start": "the disk start line",
        "remind": "the disk reminder",
        "enter": "the disk entering line"
      }
    ],
    "cleared": { "disk": "the disk cleared line" },
    "updates": [{ "component": "claude", "have": "2.1.300", "new": "2.1.320", "restart_requested": false }],
    "clean": {
      "at": "2026-01-01T00:00:00Z",
      "box_root": "/fixture/box",
      "items": [
        {
          "path": "/fixture/box/tree/target",
          "shown": "tree/target",
          "kind": "build output",
          "bytes": 4096,
          "live": true,
          "held_by": "cargo (pid 77)",
          "branch": "lane/one",
          "merged": "not merged",
          "uncommitted": true,
          "unpushed": true,
          "worktree": "/fixture/box/tree",
          "used_at": "2026-01-01T00:00:00Z",
          "repo_covers": 1024
        },
        {
          "path": "/fixture/box/tree/old/debug",
          "shown": "tree/old/debug",
          "kind": "old build copies",
          "bytes": 4096,
          "parts": ["/fixture/box/tree/old/debug/deps"],
          "live": false,
          "worktree_gone": true,
          "fact": "a newer build is beside it"
        },
        {
          "path": "/fixture/box/home/.cache/pip",
          "shown": "~/.cache/pip",
          "kind": "download cache",
          "bytes": 4096,
          "live": true,
          "unreadable": "sshd (pid 78)"
        },
        {
          "path": "/fixture/box/tree/queued",
          "shown": "tree/queued",
          "kind": "build output",
          "bytes": 4096,
          "live": true,
          "jobs_unread": true
        },
        {
          "path": "/fixture/box/home/.cache/pad",
          "shown": "~/.cache/pad",
          "kind": "scratchpad",
          "bytes": 4096,
          "live": false,
          "session_running": true,
          "transcript_at": "2026-01-01T00:00:00Z"
        }
      ],
      "repo_cache": {
        "path": "/fixture/cache",
        "bytes": 4096,
        "items": [{ "path": "/fixture/cache/npm", "shown": "npm", "kind": "download cache", "bytes": 4096, "live": false }],
        "others_running": 1,
        "others_unknown": 1,
        "none_running_at": "2026-01-01T00:00:00Z"
      },
      "repo_tools": {
        "path": "/fixture/tools",
        "bytes": 8192,
        "unused_after_days": 30,
        "versions": [{ "rel": "rustup/1.92.0", "shown": "Rust 1.92.0 · unused 41 days · 1.3 GB", "bytes": 4096, "open": false }],
        "open_checked_at": "2026-01-01T00:00:00Z",
        "unreadable": "sshd (pid 78)"
      },
      "terminals": [{ "pid": 79, "started": 5000, "comm": "tmux: client" }]
    },
    "disk_ask": { "id": "d-1", "mb": 51200, "state": "lowered", "says": "it was approved, then set lower", "decided": "2026-01-01T00:00:00Z" },
    "notes": [
      {
        "kind": "disk-near",
        "since": "2026-01-01T00:00:00Z",
        "crossing_id": "near-1",
        "text": "the disk note",
        "paths": ["/fixture/box/tree/target"],
        "count": 2
      }
    ],
    "housekeeping": "skein: before you stop, clear what is stale.",
    "slept": {
      "from": "2026-01-01T00:00:00Z",
      "until": "2026-01-01T00:00:00Z",
      "secs": 600,
      "crossing_id": "host-slept-1",
      "text": "the sleep line"
    }
  },
  "repo.json": {
    "schema": 1,
    "at": "2026-01-01T00:00:00Z",
    "repo": "web",
    "box": "web-main",
    "unread": "skein cannot read the fleet's queue",
    "boxes": [
      {
        "name": "web-main",
        "running": true,
        "destroyed": true,
        "cpu_cores": 1.5,
        "disk_mb": 20480,
        "disk_limit_mb": 25600,
        "worktrees": [
          { "path": "/fixture/box/tree", "main": true, "branch": "lane/one", "lane": "one", "item": "WEB-1", "state": "in-use", "held_by": "cargo (pid 77)" }
        ],
        "jobs": [
          {
            "id": "j-1",
            "class": "test",
            "command": "cargo test",
            "state": "waiting",
            "position": 2,
            "cores": 4,
            "granted_cores": 0,
            "reason": "waiting for 4 cores (1 free)",
            "start_secs": 540,
            "worktree": "/fixture/box/tree"
          }
        ],
        "jobs_unread": true
      }
    ]
  },
  "jobs.json": {
    "at": "2026-01-01T00:00:00Z",
    "jobs": [
      {
        "id": "j-1",
        "command": "cargo test --all",
        "state": "waiting",
        "cores": 4,
        "min": 2,
        "granted_cores": 3,
        "position": 2,
        "reason": "waiting for 4 cores (1 free)",
        "used": { "avg_cores": 1.3, "peak_mem_mib": 2048, "secs": 372, "peak_cores": 3.8 },
        "start_secs": 540,
        "on": "mini-01",
        "on_said": "mini-01 takes no jobs",
        "sent": {
          "machine": "mini-01",
          "files": 1200,
          "bytes": 5000000,
          "changed": 7,
          "deleted": 3,
          "not_deleted": "it could not tell what to",
          "left_out": ["data.bin: too large"],
          "visiting_box": "visit-web-main",
          "window": "job-1",
          "unsure": true,
          "quiet_since": "2026-01-01T00:00:00Z",
          "refused": "it takes no jobs from here"
        }
      }
    ],
    "holders": [{ "box": "api-main", "command": "make", "cores": 4, "secs": 60 }],
    "unread": "skein cannot read the fleet's queue"
  },
  "machines.json": {
    "at": "2026-01-01T00:00:00Z",
    "machines": [{ "name": "mini-01", "free": 8, "heard_at": 1767225600 }]
  },
  "remote/<id>.end": { "exit": 3, "said": "the command failed there", "size": 0 },
  "notice.json": {
    "id": "restart-r1-off",
    "text": "skein will restart this box in {left}: save.",
    "due": "2026-01-01T00:03:00.000Z",
    "calls_off": "restart-r1",
    "going": true
  },
  "mod.json": {
    "box": "web-main",
    "from": "mod",
    "shape": "attention-1",
    "version": "9.8.7",
    "session": "session-1",
    "state": "waiting",
    "at": "2026-01-01T00:00:00.000Z",
    "seen": "2026-01-01T00:00:00.000Z",
    "detail": "",
    "stop": "answer",
    "prompt": "fix the flaky board test",
    "limit": { "kind": "five_hour", "mark": 80, "percentUsed": 82, "resetsAt": "2026-01-01T00:00:00.000Z" },
    "turn": { "complete": true, "asks": 0, "subagents": 0 },
    "watchers": [{ "kind": "shell", "what": "npm run dev" }],
    "mail": {
      "until": "2026-01-01T02:00:00.000Z",
      "tried": "2026-01-01T00:05:00.000Z",
      "yours": 1,
      "skein": 1,
      "boxes": [{ "name": "api-auth", "n": 1 }],
      "others": 0
    },
    "heart": { "since": "2026-01-01T00:00:00.000Z", "by": "session.start", "why": "", "arms": 1 }
  }
}
