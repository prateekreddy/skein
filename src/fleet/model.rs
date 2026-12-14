//! Where a `claude` that skein starts keeps its scratch directory.

/// Where a `claude` skein starts keeps its scratch: under its own HOME.
///
/// **Why skein decides this rather than the CLI.** Claude Code puts its temp directory at
/// `${os.tmpdir()}/claude-<uid>` and REFUSES to start when that path exists and is not owned by the
/// calling uid — a deliberate guard against a directory somebody else planted. In a fleet that path
/// is the sandbox's SHARED `/tmp`, which everything skein runs there writes into, and on a live
/// fleet something running as root had got there first. Every review summary then came back:
///
/// ```text
/// `claude` exited 1: Temp directory /tmp/claude-1000 is owned by uid 0, expected 1000.
/// Refusing to use it — another user may have pre-created it.
/// ```
///
/// Choosing the HOME and then letting whoever ran first choose the temp directory is how a fleet
/// ends up with a login that works and a model that will not start — and it is not a state anything can
/// recover from by retrying, because the offending directory outlives every call.
///
/// Measured against the real CLI, not inferred from the message: with the derived path poisoned it
/// refuses; with `CLAUDE_CODE_TMPDIR` pointed at a private path the same call answers, and the CLI
/// creates the directory itself, 0700, without being asked.
pub const MODEL_SCRATCH: &str = ".cache/skein/claude";

/// [`MODEL_SCRATCH`] under a HOME that is already known.
pub fn model_scratch_dir(home: &std::path::Path) -> std::path::PathBuf {
    home.join(MODEL_SCRATCH)
}

/// The same rule as shell, for the calls skein hands to a shell instead of spawning.
///
/// **`$HOME` is left for the shell to expand, and that is the point.** [`model_scratch_dir`] can
/// only answer where skein already knows the HOME; a login in the sandbox and a box's agent inside
/// its own mount namespace both run under a HOME this process
/// cannot name — and it is that HOME which holds the credential, so it is that HOME the scratch
/// must sit under. Handing them a path resolved here would name a directory the other side does not
/// have.
///
/// One definition with several users, which is the whole reason this is a function rather than a
/// line repeated per call site. [`MODEL_SCRATCH`] argues why every one of them needs it: the CLI
/// derives `<tmp>/claude-<uid>` and refuses to start when that path belongs to somebody else, a
/// sandbox's `/tmp` is shared by everything skein runs there, and the offending directory outlives
/// every call. The reasoning was applied to skein's own model calls (gone since SKEIN-1802) before
/// it was applied to the calls skein HOSTS — the login terminal and every box session — which is
/// SKEIN-289.
///
/// Guarded on HOME being set, because `$HOME/…` under an unset HOME is `/…`: a scratch directory
/// at the filesystem root is a worse answer than letting the CLI derive its own.
pub fn model_scratch_export() -> String {
    format!(
        "if [ -n \"${{HOME:-}}\" ]; then export CLAUDE_CODE_TMPDIR=\"$HOME/{MODEL_SCRATCH}\"; fi"
    )
}
