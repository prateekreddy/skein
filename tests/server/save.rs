//! "Save to this Mac" (SKEIN-1658): a box's branches that no remote has, as a git bundle the
//! browser saves, from `POST /api/boxes/:name/bundle`.

use super::*;

/// One POST read to its end as bytes, split into the status, the headers in lower case, and the
/// body. [`http_post`] answers text, and a bundle's pack is not text.
fn post_for_bytes(addr: &str, path: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut s = TcpStream::connect(addr).expect("the server takes a connection");
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\
         Connection: close\r\nContent-Length: 0\r\n\r\n"
    )
    .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)
        .expect("the answer is read to its end");
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("the answer has headers");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .expect("a status line");
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    (status, headers, raw[split + 4..].to_vec())
}

fn git(at: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(at)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// **The file the route answers clones with a bare `git clone` and holds the branch no remote
/// has.** A real server, and a stopped box: a placement record in the fixture's `$SKEIN_HOME`
/// naming a checkout that is a real git repository, and the box's directory in the fleet root with
/// no session socket, so the server reads the checkout from outside it the way a stopped box's is
/// read. Its branch `work` has a commit and a file no remote-tracking ref has; `main` is exactly
/// its remote.
///
/// What would make this fail: the route not registered (404), the bundle not sent as a download
/// (no attachment disposition, or the file's name not given), the bytes mangled on the way (the
/// clone refuses them), a bundle of the pushed branch or without `work`, or a box with nothing to
/// save answered with a file rather than a refusal in words.
#[test]
fn a_saved_box_is_a_download_that_clones_and_holds_its_unpushed_branch() {
    if !have("git") {
        return skip("no git, so there is no branch to bundle");
    }
    let home = token_home("savemac");
    let tree = home.join("checkout");
    std::fs::create_dir_all(&tree).unwrap();
    git(&tree, &["init", "-q", "-b", "main"]);
    git(&tree, &["config", "user.email", "t@t"]);
    git(&tree, &["config", "user.name", "t"]);
    git(
        &tree,
        &["commit", "-q", "--allow-empty", "-m", "on the remote"],
    );
    git(&tree, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(&tree, &["checkout", "-q", "-b", "work"]);
    std::fs::write(tree.join("work.txt"), "kept\n").unwrap();
    git(&tree, &["add", "work.txt"]);
    git(&tree, &["commit", "-q", "-m", "not pushed"]);

    const BOX: &str = "thing-save";
    std::fs::write(
        home.join("config.json"),
        r#"{"fleet_sandbox":"skein-fleet"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::write(
        home.join("places").join(format!("{BOX}.json")),
        serde_json::json!({
            "sandbox": "skein-fleet",
            // Unstamped, so the sweep decides by the box's socket rather than by this pid.
            "ns_pid": std::process::id(),
            "home": tree.display().to_string(),
            "tree": tree.display().to_string(),
            "sock": fleet_root_in(&home).join(BOX).join("session.sock").display().to_string(),
        })
        .to_string(),
    )
    .unwrap();
    // Its directory and no server on its socket: stopped, by the fleet sweep's own reading.
    std::fs::create_dir_all(fleet_root_in(&home).join(BOX)).unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let (status, headers, body) = post_for_bytes(&addr, &format!("/api/boxes/{BOX}/bundle"));
    let header = |k: &str| {
        headers
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    assert_eq!(
        status,
        200,
        "{headers:?} {}",
        String::from_utf8_lossy(&body)
    );
    let file = header("x-skein-file");
    assert!(
        file.starts_with(&format!("{BOX}-")) && file.ends_with(".bundle"),
        "the file is not named for the box: {file:?}"
    );
    assert_eq!(
        header("content-disposition"),
        format!("attachment; filename=\"{file}\""),
        "the bundle is not sent as a download the browser saves"
    );
    assert_eq!(header("x-skein-branches"), "work");

    let at = home.join("on-the-mac");
    std::fs::create_dir_all(&at).unwrap();
    std::fs::write(at.join(&file), &body).unwrap();
    let cloned = Command::new("git")
        .arg("clone")
        .arg("-q")
        .arg(at.join(&file))
        .arg(at.join("opened"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git runs");
    assert!(
        cloned.status.success(),
        "git clone of the saved file: {cloned:?}"
    );
    let opened = at.join("opened");
    assert_eq!(
        std::fs::read_to_string(opened.join("work.txt"))
            .ok()
            .as_deref(),
        Some("kept\n"),
        "the clone does not hold the branch's work"
    );
    assert_eq!(git(&opened, &["log", "-1", "--format=%s"]), "not pushed");
    assert_eq!(git(&opened, &["branch", "--show-current"]), "work");

    // Pushed: nothing to save, said in words, and no file.
    git(&tree, &["update-ref", "refs/remotes/origin/work", "work"]);
    let (status, _, body) = post_for_bytes(&addr, &format!("/api/boxes/{BOX}/bundle"));
    let said = String::from_utf8_lossy(&body);
    assert_eq!(status, 409, "{said}");
    assert!(said.contains("nothing to save"), "{said}");
}
