//! Landlock, on top of the mount namespace: a second, independent answer to "what may the VMM
//! touch", given by the kernel per access rather than by what the root happens to contain.
//!
//! The rules, in the jail's own paths:
//! - each image entry: read and execute, nothing else;
//! - `/share`: everything but execute and making device nodes;
//! - `/sockets`: the same;
//! - each `/disks/<name>`: read and write, and nothing else (not truncate);
//! - `/proc` (the jail's own, process directories only): read;
//! - `/dev/kvm`: read, write and device ioctls.
//!
//! Every other path, the root directory and `/dev` included, gets nothing. TCP bind and connect are
//! handled with no rule, so both are refused. From ABI 6 the domain is also scoped: it cannot reach
//! an abstract unix socket or signal a process outside itself.
//!
//! Required, not best effort: a kernel without Landlock is refused, since a jail that silently
//! loses a layer reads the same as one that has it.

use std::ffi::CString;

const CREATE_RULESET_VERSION: u32 = 1;
const RULE_PATH_BENEATH: u32 = 1;

const EXECUTE: u64 = 1 << 0;
const WRITE_FILE: u64 = 1 << 1;
const READ_FILE: u64 = 1 << 2;
const READ_DIR: u64 = 1 << 3;
const REMOVE_DIR: u64 = 1 << 4;
const REMOVE_FILE: u64 = 1 << 5;
const MAKE_CHAR: u64 = 1 << 6;
const MAKE_DIR: u64 = 1 << 7;
const MAKE_REG: u64 = 1 << 8;
const MAKE_SOCK: u64 = 1 << 9;
const MAKE_FIFO: u64 = 1 << 10;
const MAKE_BLOCK: u64 = 1 << 11;
const MAKE_SYM: u64 = 1 << 12;
const REFER: u64 = 1 << 13; // ABI 2
const TRUNCATE: u64 = 1 << 14; // ABI 3
const IOCTL_DEV: u64 = 1 << 15; // ABI 5

const NET_BIND_TCP: u64 = 1 << 0; // ABI 4
const NET_CONNECT_TCP: u64 = 1 << 1;

const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0; // ABI 6
const SCOPE_SIGNAL: u64 = 1 << 1;

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct PathBeneath {
    allowed_access: u64,
    parent_fd: i32,
}

/// The Landlock ABI this kernel speaks, or an error when it speaks none.
pub fn abi() -> Result<i64, String> {
    let v = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<RulesetAttr>(),
            0usize,
            CREATE_RULESET_VERSION,
        )
    };
    if v < 1 {
        return Err(format!(
            "this kernel has no Landlock ({}); the jail needs it",
            std::io::Error::last_os_error()
        ));
    }
    Ok(v)
}

/// Every filesystem right this ABI knows.
fn fs_rights(abi: i64) -> u64 {
    let mut all = EXECUTE
        | WRITE_FILE
        | READ_FILE
        | READ_DIR
        | REMOVE_DIR
        | REMOVE_FILE
        | MAKE_CHAR
        | MAKE_DIR
        | MAKE_REG
        | MAKE_SOCK
        | MAKE_FIFO
        | MAKE_BLOCK
        | MAKE_SYM;
    if abi >= 2 {
        all |= REFER;
    }
    if abi >= 3 {
        all |= TRUNCATE;
    }
    if abi >= 5 {
        all |= IOCTL_DEV;
    }
    all
}

/// Apply the rules above to this process and everything it execs.
pub fn restrict<'a>(
    image: impl Iterator<Item = &'a str>,
    disks: impl Iterator<Item = &'a str>,
    kvm: bool,
) -> Result<(), String> {
    let abi = abi()?;
    let handled = fs_rights(abi);
    let attr = RulesetAttr {
        handled_access_fs: handled,
        handled_access_net: if abi >= 4 {
            NET_BIND_TCP | NET_CONNECT_TCP
        } else {
            0
        },
        scoped: if abi >= 6 {
            SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL
        } else {
            0
        },
    };
    let size = if abi >= 6 {
        24
    } else if abi >= 4 {
        16
    } else {
        8
    };
    let ruleset = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &attr as *const RulesetAttr,
            size as usize,
            0u32,
        )
    };
    if ruleset < 0 {
        return Err(format!(
            "landlock_create_ruleset: {}",
            std::io::Error::last_os_error()
        ));
    }
    let ruleset = ruleset as i32;

    let file_rights = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV;
    let read_exec = READ_FILE | READ_DIR | EXECUTE;
    let writable = handled & !(EXECUTE | MAKE_CHAR | MAKE_BLOCK | IOCTL_DEV);

    let mut rules: Vec<(String, u64)> = image.map(|n| (format!("/{n}"), read_exec)).collect();
    rules.push(("/share".into(), writable));
    rules.push(("/sockets".into(), writable));
    rules.extend(disks.map(|n| (format!("/disks/{n}"), READ_FILE | WRITE_FILE)));
    rules.push(("/proc".into(), READ_FILE | READ_DIR));
    if kvm {
        rules.push(("/dev/kvm".into(), READ_FILE | WRITE_FILE | IOCTL_DEV));
    }
    for (path, want) in rules {
        let c = CString::new(path.clone()).expect("no NUL in a jail path");
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(format!(
                "landlock: open {path}: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        unsafe { libc::fstat(fd, &mut st) };
        let mut allowed = want & handled;
        if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
            allowed &= file_rights;
        }
        let rule = PathBeneath {
            allowed_access: allowed,
            parent_fd: fd,
        };
        let r = unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                ruleset,
                RULE_PATH_BENEATH,
                &rule as *const PathBeneath,
                0u32,
            )
        };
        unsafe { libc::close(fd) };
        if r != 0 {
            return Err(format!(
                "landlock_add_rule {path}: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    let r = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset, 0u32) };
    unsafe { libc::close(ruleset) };
    if r != 0 {
        return Err(format!(
            "landlock_restrict_self: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}
