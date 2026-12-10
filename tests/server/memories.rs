//! A repo's memory history, kept by the server's own clock (SKEIN-1672).

use super::*;

/// **A box's change to a memory file is a step in its history with no cockpit open.** A real
/// server, a repo whose store is a directory of this fixture, and a file in its `memory/` written
/// twice from outside, each write waited for in the history's own git directory. No memory route
/// is ever requested: the only requests are the fixture's wait for the server to answer.
///
/// Slow on purpose: it waits for two of the server's real passes, `memories::LOOK_EVERY` apart.
///
/// Fails if `skein-server` stops spawning `watch_memories`, or if the pass stops committing what
/// moved: the history is never begun, or never gains its second and third commits.
#[test]
fn a_memory_change_is_recorded_with_no_cockpit_open() {
    if !have("git") {
        return skip("no git, so no memory history is kept at all");
    }
    let home = token_home("memhist");
    let store = home.join("stores/alpha");
    let file = store.join("memory/note.md");
    std::fs::create_dir_all(store.join("memory")).unwrap();
    std::fs::write(&file, "one\n").unwrap();
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{
            "id": "alpha",
            "source": "https://github.com/acme/alpha.git",
            "store": store.to_string_lossy(),
        }])
        .to_string(),
    )
    .unwrap();

    let (child, _addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    // The history as git itself tells it, newest first: who, and what the file said.
    let history = home.join("memory-history/alpha");
    let steps = || -> Vec<String> {
        let git = |args: &[&str]| -> String {
            let out = Command::new("git")
                .arg("--git-dir")
                .arg(&history)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        git(&["log", "--format=%H %an"])
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(commit, by)| {
                let text = git(&["show", &format!("{commit}:note.md")]);
                format!("{by}: {}", text.trim_end())
            })
            .collect()
    };
    // Two intervals: a write can land just after a pass, and the pass itself takes time.
    let within = skein::memories::LOOK_EVERY * 2 + Duration::from_secs(20);
    let until = |want: &[&str]| {
        let deadline = Instant::now() + within;
        loop {
            let got = steps();
            if got == want {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the history never became {want:?} with no cockpit asking; it is {got:?}"
            );
            std::thread::sleep(Duration::from_millis(250));
        }
    };

    until(&["start: one"]);
    std::fs::write(&file, "two, from a box\n").unwrap();
    until(&["outside: two, from a box", "start: one"]);
    std::fs::write(&file, "one\n").unwrap();
    until(&["outside: one", "outside: two, from a box", "start: one"]);
}
