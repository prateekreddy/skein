//! The one way a test stands in for `docker` with something that answers (SKEIN-2081).
//!
//! One file, compiled twice, for the reason `github.rs` beside it gives. A test whose subject is
//! not Docker names a `docker` that is not there instead, which every caller has to bear.

/// A stand-in for `docker`, which fails its test when it ends if it was asked for something it was
/// not told of. Hold it no longer than the folder it is in.
#[must_use = "it is dropped at the end of the test, and that is when it says what it was not told of"]
pub(crate) struct DockerStandIn {
    not_told: std::path::PathBuf,
}

/// Put a `docker` at `at` that runs `answers`, a shell script over the arguments it is given.
///
/// **Whatever `answers` does not name goes to `not_told`**, a command this defines: it says so,
/// exits 1, and [`DockerStandIn`] then fails the test with the command. A stand-in that exits 0 for
/// it lets a mistyped or a new docker command pass, and one that only exits 1 leaves a caller that
/// carries on without Docker to do so.
pub(crate) fn docker_stand_in(at: impl AsRef<std::path::Path>, answers: &str) -> DockerStandIn {
    let at = at.as_ref();
    assert!(
        answers.contains("not_told"),
        "a docker stand-in says what it does with a command it does not know: `*) not_told ;;`"
    );
    let not_told = std::path::PathBuf::from(format!("{}.not-told", at.display()));
    super::write_executable(
        at,
        format!(
            "#!/bin/sh\nasked=\"$*\"\nnot_told() {{\n  printf 'docker %s\\n' \"$asked\" | \
             tee -a '{}' >&2\n  exit 1\n}}\n{answers}\n",
            not_told.display()
        ),
    );
    DockerStandIn { not_told }
}

impl Drop for DockerStandIn {
    fn drop(&mut self) {
        let asked = std::fs::read_to_string(&self.not_told).unwrap_or_default();
        if !asked.is_empty() && !std::thread::panicking() {
            panic!("the test's docker was asked for what it was not told of:\n{asked}");
        }
    }
}
