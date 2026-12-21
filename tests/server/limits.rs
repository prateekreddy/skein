//! `/api/fleet/claude-limits`: what a box's status line writes is what the rail is served.

use super::*;

/// **What a box's status line writes is what the rail reads** (SKEIN-1631).
///
/// Claude Code hands the 5-hour and weekly limits to a status line on stdin and writes them nowhere
/// else. skein's status line (`src/store/statusline-command.sh`) keeps the last ones in the box's
/// own `~/.claude/rate-limits.json`, and the server serves each window's figure from those files. So the status
/// line is run as Claude Code runs it, with the limits on stdin and a box's home under the fleet
/// root as `$HOME`, and the real server is asked for the reading.
///
/// What would make it fail: a key renamed on either side of the file (the status line's
/// `five_pct`, `week_reset`, `written_at`… or the server's reading of them), the file written
/// anywhere but `~/.claude/rate-limits.json`, or a figure taken from the wrong field of the input.
#[test]
fn what_a_boxs_status_line_writes_is_what_the_rail_is_served() {
    if !have("jq") {
        return skip("no jq, so the status line cannot read what Claude Code hands it");
    }
    let home = token_home("claude-limits");
    let box_home = fleet_root_in(&home).join("limits-it-main/home");
    std::fs::create_dir_all(box_home.join(".claude")).unwrap();
    let now = chrono::Utc::now().timestamp();
    let input = serde_json::json!({
        "model": {"display_name": "Opus"},
        "context_window": {"used_percentage": 12, "context_window_size": 200000},
        "rate_limits": {
            "five_hour": {"used_percentage": 42.5, "resets_at": now + 3600},
            "seven_day": {"used_percentage": 61, "resets_at": now + 86400},
        },
    });
    let mut line = common::box_shell(home.path())
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/store/statusline-command.sh"
        ))
        .env("HOME", &box_home)
        .env("SKEIN_STATUSLINE_NOW", (now - 60).to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the status line ran");
    line.stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let ran = line.wait_with_output().unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let (status, body) = http_get(&addr, "/api/fleet/claude-limits");
    assert_eq!(
        status,
        200,
        "the server read no limits from what the status line wrote ({:?}, stderr {}): {body}",
        std::fs::read_to_string(box_home.join(".claude/rate-limits.json")),
        String::from_utf8_lossy(&ran.stderr)
    );
    let payload = body.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&body);
    let got: serde_json::Value = serde_json::from_str(payload.trim())
        .unwrap_or_else(|e| panic!("not JSON ({e}): {payload}"));
    assert_eq!(
        got,
        serde_json::json!({
            "five_hour": {"used_percentage": 42.5, "resets_at": now + 3600,
                          "from_box": "limits-it-main", "read_at": now - 60},
            "seven_day": {"used_percentage": 61.0, "resets_at": now + 86400,
                          "from_box": "limits-it-main", "read_at": now - 60},
        }),
        "the rail is not served what the status line was given"
    );
}
