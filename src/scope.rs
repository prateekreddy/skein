//! The wall that keeps a box's signals in: a Landlock domain scoped to `LANDLOCK_SCOPE_SIGNAL`
//! (SKEIN-1898).
//!
//! Every box shares the sandbox's PID namespace and its uid (no `--unshare-pid` on the launcher's
//! `exec bwrap`, `src/box-session.sh`), so `kill(2)` alone let any box signal skein and every other
//! box (SKEIN-964). A Landlock domain with `scoped = LANDLOCK_SCOPE_SIGNAL` changes that one thing:
//! a process in the domain may signal only processes in the same domain or one nested in it. A
//! process outside every domain — skein — may still signal in. Nothing else is restricted: the
//! ruleset handles no file system access and no network access.
//!
//! **Two places put a box in a domain, and they cannot share one.** A domain is made by the process
//! that restricts itself, and is inherited, never joined. The box's session is restricted by the
//! launcher (`"$scope_bin" scope-signals -- bash …` under its `exec bwrap`), and every crossing
//! by [`crate::place`]'s `enter` (`nsenter … -- <skein> scope-signals --quiet -- "$@"`), after the
//! hop. A crossing is therefore a sibling domain of the session: neither may signal the other, or
//! read the other's `/proc/<pid>/environ` or `cwd`, since Landlock refuses ptrace access across
//! domains too. Which is why the in-use scan belongs at fleet scope, outside every domain.
//!
//! **A kernel that cannot scope signals starts the box unscoped and says so**, rather than refusing
//! it. That is how the launcher treats every isolation feature the machine lacks — the `~/.local`
//! overlay falls back to a read-only bind with a sentence — because a fleet whose every box refuses
//! to start with no way in to fix it is the one failure the launcher must never have. A kernel that
//! offers scoping and then refuses it is different: nothing is started, since that is not a
//! missing feature but something wrong.

use std::ffi::CString;

/// The verb of `skein` that runs this: `skein scope-signals [--quiet] -- PROGRAM [ARG...]`, or
/// `skein scope-signals --check`.
pub const VERB: &str = "scope-signals";

/// The stdout fact that says whether a box's session is behind the wall (SKEIN-1901), one line in
/// the launcher's `SKEIN_<KEY> <value>` shape: `scoped`, `unscoped <why>`, or `workshop`.
///
/// `box-session.sh` prints it, beside the launcher revision and before the box's namespace exists,
/// so it is the first such line and the one `fleet::signals_from_launch` reads. The launcher asks
/// `skein scope-signals --check` for the first two, since only this program knows what the kernel
/// offers, and says the rest itself: `unscoped no-skein` when there is no skein to ask, and
/// `workshop` for the box that is given the sandbox as it is.
pub const FACT: &str = "SKEIN_SIGNALS";

/// `LANDLOCK_SCOPE_SIGNAL`, from `include/uapi/linux/landlock.h`.
const LANDLOCK_SCOPE_SIGNAL: u64 = 1 << 1;
/// `LANDLOCK_CREATE_RULESET_VERSION`: ask for the ABI instead of making a ruleset.
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
/// The first Landlock ABI with `scoped` (Linux 6.12).
pub const SCOPE_ABI: i64 = 6;

/// `struct landlock_ruleset_attr` as of ABI 6: three 64-bit fields, and the size passed says
/// how many the caller knows.
#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

/// Whether this kernel can scope signals: `Ok(abi)` when it can, `Err(why)` in words when not.
pub fn support() -> Result<i64, String> {
    // SAFETY: the version query takes no attribute and writes nothing.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<RulesetAttr>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    if abi < 0 {
        let e = std::io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::ENOSYS) => "this kernel has no Landlock".to_string(),
            Some(libc::EOPNOTSUPP) => "Landlock is turned off on this kernel".to_string(),
            _ => format!("this kernel would not say which Landlock it has ({e})"),
        });
    }
    if abi < SCOPE_ABI {
        return Err(format!(
            "this kernel's Landlock is ABI {abi}, and scoping signals needs ABI {SCOPE_ABI} \
             (Linux 6.12)"
        ));
    }
    Ok(abi)
}

/// Put this process in a new Landlock domain that scopes signals and nothing else.
fn restrict() -> Result<(), String> {
    // SAFETY: plain prctl and Landlock syscalls on this process, with an attribute that outlives
    // the call; the descriptor is closed on every path.
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(format!("no_new_privs: {}", std::io::Error::last_os_error()));
        }
        let attr = RulesetAttr {
            handled_access_fs: 0,
            handled_access_net: 0,
            scoped: LANDLOCK_SCOPE_SIGNAL,
        };
        let fd = libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &attr as *const RulesetAttr,
            std::mem::size_of::<RulesetAttr>(),
            0u32,
        );
        if fd < 0 {
            return Err(format!(
                "making the ruleset: {}",
                std::io::Error::last_os_error()
            ));
        }
        let fd = fd as libc::c_int;
        let r = libc::syscall(libc::SYS_landlock_restrict_self, fd, 0u32);
        let e = std::io::Error::last_os_error();
        libc::close(fd);
        if r != 0 {
            return Err(format!("restricting this process: {e}"));
        }
    }
    Ok(())
}

/// `skein scope-signals [--quiet] -- PROGRAM [ARG...]`: scope this process's signals, then become
/// PROGRAM. Never returns. `args` are the words after the verb.
///
/// On a kernel without scoping PROGRAM is run unscoped, with one line on stderr unless `--quiet`
/// (the crossings pass it: the session has already said so, and a crossing's stderr is a
/// command's). A kernel that offers scoping and refuses it runs nothing, and exits 126.
///
/// `--check` runs nothing: it prints what a start through here would be, as [`FACT`]'s value —
/// `scoped`, or `unscoped` and this kernel's reason — and exits 0. The launcher asks it before
/// the session exists and says the answer on its stdout, the channel skein reads, because the line
/// on stderr above is dropped when a start succeeds (SKEIN-846) and a box that could signal skein
/// looked like every other box (SKEIN-1901). Asked rather than printed by the run itself, because
/// the run's stdout is the session's, and the session's output is not skein's to write into.
pub fn run(args: &[String]) -> ! {
    if args.first().map(String::as_str) == Some("--check") {
        match support() {
            Ok(_) => println!("scoped"),
            Err(why) => println!("unscoped {why}"),
        }
        std::process::exit(0);
    }
    let (quiet, rest) = match args.first().map(String::as_str) {
        Some("--quiet") => (true, &args[1..]),
        _ => (false, args),
    };
    let Some(("--", program)) = rest.split_first().map(|(a, b)| (a.as_str(), b)) else {
        eprintln!("usage: skein {VERB} [--quiet] -- PROGRAM [ARG...] | --check");
        std::process::exit(2);
    };
    if program.is_empty() {
        eprintln!("usage: skein {VERB} [--quiet] -- PROGRAM [ARG...] | --check");
        std::process::exit(2);
    }
    match support() {
        Ok(_) => {
            if let Err(e) = restrict() {
                eprintln!(
                    "skein: nothing was started, because this kernel offers Landlock signal \
                     scoping and then refused it ({e}). A box is not run without the wall it \
                     was promised."
                );
                std::process::exit(126);
            }
        }
        Err(why) if !quiet => eprintln!(
            "skein: {why}, so what runs here can signal processes outside this box, skein's \
             among them."
        ),
        Err(_) => {}
    }
    let Ok(argv) = program
        .iter()
        .map(|a| CString::new(a.as_bytes()))
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("skein: an argument holds a NUL byte, so nothing was started");
        std::process::exit(2);
    };
    let mut ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // SAFETY: a NUL-terminated array of NUL-terminated strings that outlive the call.
    unsafe { libc::execvp(ptrs[0], ptrs.as_ptr()) };
    eprintln!(
        "skein: could not run {}: {}",
        program[0],
        std::io::Error::last_os_error()
    );
    std::process::exit(127);
}
