//! The one way a test writes a script it, or a program it starts, is going to run (SKEIN-1933).
//!
//! One file, compiled twice, for the reason `github.rs` beside it gives: as `testutil::executable`
//! in the library's tests, and `#[path]`-included by `tests/common/mod.rs` for the integration
//! binaries. Plain `std`, nothing from the library.
//!
//! **Why not `fs::write` and then `set_permissions`.** An exec of a file that some process still
//! holds open for writing fails `ETXTBSY` ("Text file busy"), and the process holding it need not be
//! this test. `cargo test` runs tests on many threads of one process, and every `Command::spawn`
//! copies the whole descriptor table into the child, which keeps it until its own exec closes the
//! close-on-exec ones. So when another thread spawns anything while this thread's `fs::write` has
//! the file open, that child holds a write descriptor to the script for a moment after
//! `fs::write` has returned, and an exec of the script in that moment fails. CI run 49576015347
//! failed `health::repair::tests::doctor_reports_the_last_starts_repair_and_whose_it_was` exactly
//! so, at its spawn of the script it had just written. SKEIN-584 (`tests/git_write_request.rs`)
//! and SKEIN-1783 (`probes.rs`) were the same race in two single tests.
//!
//! Writing to a temporary name and renaming it into place does not help here: the inherited
//! descriptor is to the inode, and the rename moves that same inode to the path that is run. What
//! does is never having the descriptor in this process at all: a child shell writes the file, and
//! nothing forks from that shell. When it has exited, no descriptor to the file is open anywhere.
//! `/bin/sh` by path and `PATH` given, because a test may have narrowed this process's `PATH` to a
//! directory of stubs, `cat` among them.

/// Put `body` at `path` as a file of mode 0755, written by a child process rather than this one,
/// so no thread of this process can leak a write descriptor to it (the module's header says why).
/// Replaces whatever is at `path`. Panics if it cannot, as the `fs::write(..).unwrap()` it stands
/// in for did.
pub(crate) fn write_executable(path: impl AsRef<std::path::Path>, body: impl AsRef<[u8]>) {
    use std::io::Write;
    let path = path.as_ref();
    let mut writer = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"cat > "$1" && chmod 755 "$1""#)
        .arg("sh")
        .arg(path)
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("starting a shell to write {}: {e}", path.display()));
    let fed = writer.stdin.take().unwrap().write_all(body.as_ref());
    let status = writer.wait().unwrap();
    assert!(
        fed.is_ok() && status.success(),
        "writing the executable {} failed ({status}; {fed:?})",
        path.display()
    );
}

/// A private copy, at `path`, of the test executable this process is running, for a test that
/// runs this binary again (SKEIN-1979).
///
/// `std::env::current_exe()` names the file in the shared build folder, and every lane's build
/// writes the same name: another lane's `cargo test` replaces or deletes it while this test runs,
/// and the second run then execs a binary that is gone or is someone else's. The copy is read from
/// `/proc/<this pid>/exe`, which is the inode this process was started from whatever has since
/// happened to its name, and written by a child shell for the reason [`write_executable`] gives.
pub(crate) fn private_copy_of_this_test(path: impl AsRef<std::path::Path>) -> std::path::PathBuf {
    private_copy(format!("/proc/{}/exe", std::process::id()), path)
}

/// A private copy, at `to`, of the executable `from`, for a test that runs a binary of the shared
/// build folder over and over: `env!("CARGO_BIN_EXE_skein")` names a file every lane's build
/// rewrites, so a long test that runs it at each step can find it gone, or another lane's, half
/// way through. Taken once, at the start, every step runs the same binary. Written by a child
/// shell for the reason [`write_executable`] gives.
pub(crate) fn private_copy(
    from: impl AsRef<std::path::Path>,
    to: impl AsRef<std::path::Path>,
) -> std::path::PathBuf {
    let (from, to) = (from.as_ref(), to.as_ref());
    let status = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"cat "$2" > "$1" && chmod 755 "$1""#)
        .arg("sh")
        .arg(to)
        .arg(from)
        .env("PATH", "/usr/bin:/bin")
        .status()
        .unwrap_or_else(|e| {
            panic!(
                "starting a shell to copy {} to {}: {e}",
                from.display(),
                to.display()
            )
        });
    assert!(
        status.success(),
        "copying the executable {} to {} failed ({status})",
        from.display(),
        to.display()
    );
    to.to_path_buf()
}
