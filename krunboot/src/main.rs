//! `skein-krun`: boot skein's fleet image under libkrun, with the VMM inside `skein-vmmjail`.
//!
//! ```text
//! skein-krun up --release DIR --state DIR --share DIR [options]   start the fleet VM, and wait
//! skein-krun status --sockets DIR                                  ask a running VM how it is
//! skein-krun stop --sockets DIR [--wait SECONDS | --force]         power it off (or end it now)
//! skein-krun handoff ...                                           a move's folder in the share
//! skein-krun vmm ...                                               the VMM itself; `up` starts it
//! ```
//!
//! One binary plays two parts. `up` runs on the host as the person: it lays out the state
//! directory, makes the data volumes that are missing, starts the network helper (passt on Linux,
//! gvproxy on macOS), and starts the jail with this same binary inside it as `vmm`. `vmm` is the
//! only part that touches libkrun, and it runs only inside the jail, where it sees the jail's
//! paths: `/fleet.*` for the image, `/disks/*` for the volumes, `/share` for the one host share
//! and `/sockets` for the control and network sockets. docs/decisions/the-vmm-is-booted-by-skein-krun.md
//! says why it is built this way.

mod control;
mod handoff;
mod host;
mod kernel;
mod letin;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod vmm;
mod volumes;

use std::process::ExitCode;

const USAGE: &str = "usage:
  skein-krun up --release DIR --state DIR --share DIR [--sockets DIR] [--cpus N] [--memory MIB]
                [--volume-size GIB] [--port N]... [--cmdline-append STR] [--jail PATH]
                [--seccomp enforce|log] [--passt PATH] [--gvproxy PATH]
                [--no-scope | --delegated]
  skein-krun status --sockets DIR
  skein-krun stop --sockets DIR [--wait SECONDS | --force]";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    let result = match cmd.as_str() {
        "up" => host::parse(rest).and_then(|cfg| host::up(&cfg)),
        "status" => control::client(rest, control::Request::Status),
        "stop" => {
            let force = rest.iter().any(|a| a == "--force");
            let rest = rest.into_iter().filter(|a| a != "--force").collect();
            let req = if force {
                control::Request::Kill
            } else {
                control::Request::Stop
            };
            control::client(rest, req)
        }
        "handoff" => handoff::main(rest),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        "vmm" => vmm::parse(rest).and_then(vmm::run),
        "-h" | "--help" | "help" => {
            println!("{USAGE}\n{}", handoff::USAGE);
            Ok(0)
        }
        other => Err(format!("unknown command {other:?}\n{USAGE}")),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("skein-krun: {e}");
            ExitCode::from(125)
        }
    }
}
