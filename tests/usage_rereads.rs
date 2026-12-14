//! `skein usage --rereads`, run as the real binary over one transcript directory: a transcript the
//! replay does not count in full is named in the plain-text report, with its size (SKEIN-1846).
//! Every path it reads is pinned to a scratch directory.

mod common;

use common::Scratch;
use std::fs;
use std::process::Command;

/// One assistant request, enough for the replay to count it.
fn request() -> String {
    serde_json::json!({
        "type": "assistant",
        "timestamp": "2026-12-01T12:00:00.000Z",
        "requestId": "req_1",
        "message": {
            "id": "msg_1",
            "model": "claude-opus-5",
            "content": [],
            "usage": {
                "input_tokens": 0,
                "output_tokens": 10,
                "cache_read_input_tokens": 100,
                "cache_creation_input_tokens": 0,
            }
        }
    })
    .to_string()
}

/// A transcript holding one line a byte past the 64 MiB a line may be, then a request. Fails if
/// the text report stops naming a transcript it left part of: the heading, the file's path or its
/// size go missing from stdout, which is where a person reads the totals — before SKEIN-1846 a
/// left-out transcript showed only as a count under `--json`.
#[test]
fn a_transcript_not_counted_in_full_is_named_in_the_text_report() {
    let scratch = Scratch::temp("skein-usage-rereads");
    let home = scratch.path();
    let projects = home.join("claude-projects");
    fs::create_dir_all(&projects).unwrap();
    let path = projects.join("long-line.jsonl");
    let mut body = vec![b'x'; (64 << 20) + 1];
    body.push(b'\n');
    body.extend_from_slice(request().as_bytes());
    body.push(b'\n');
    fs::write(&path, &body).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_skein"))
        .args(["usage", "--rereads", "--dir"])
        .arg(&projects)
        .env("SKEIN_HOME", home)
        .env("SKEIN_FLEET_ROOT", home.join("fleet"))
        .env_remove("SKEIN_BOX")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("1 transcripts, 1 requests"),
        "the request after the long line is counted: {stdout}"
    );
    assert!(
        stdout.contains("not counted in full"),
        "the report has no section naming what it left out: {stdout}"
    );
    let named = format!("{}  ", path.display());
    let line = stdout
        .lines()
        .find(|l| l.contains(&named))
        .unwrap_or_else(|| panic!("{} is not named: {stdout}", path.display()));
    assert!(
        line.contains("64.0 MB") && line.contains("1 line(s) longer than 64 MiB passed over"),
        "the file is named without its size or what was left out: {line}"
    );
}
