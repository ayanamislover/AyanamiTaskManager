//! `--cli` and `--doctor`: run atm.exe (06 §6, W6a: the host itself carries no CLI) with
//! inherited stdio and pass its exit code through (§3.1).

use std::fs::OpenOptions;
use std::process::{Command, Stdio};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
};

use crate::child_env::scrub_environment;
use crate::paths::Layout;

/// A GUI-subsystem exe started from a terminal has no std handles; attach to the parent
/// console and hand the child explicit console handles so output is not lost.
fn console_stdio() -> Option<(Stdio, Stdio, Stdio)> {
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            return None;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return None;
        }
    }
    let output = OpenOptions::new().write(true).open("CONOUT$").ok()?;
    let error = output.try_clone().ok()?;
    let input = OpenOptions::new().read(true).open("CONIN$").ok()?;
    Some((Stdio::from(input), Stdio::from(output), Stdio::from(error)))
}

/// Creation flags of the entry. Not attached to the caller's terminal (stdio are pipes, as for an
/// Agent or a script, or there is no terminal): the release host is a GUI program without a console,
/// so the console entry it starts would open a visible window of its own. Give it a console without
/// one (W8k). Attached: it shares the caller's terminal, as before.
fn entry_flags(attached: bool) -> u32 {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if attached { 0 } else { CREATE_NO_WINDOW }
}

pub fn run(layout: &Layout, args: &[String]) -> i32 {
    let mut command = Command::new(&layout.cli);
    command.args(args);
    scrub_environment(&mut command);
    command.env("ATM_DATA_DIR", &layout.docs_root);
    let attached = match console_stdio() {
        Some((input, output, error)) => {
            command.stdin(input).stdout(output).stderr(error);
            true
        }
        None => false,
    };
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(entry_flags(attached));
    }
    match command.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("ATM_ENTRY_FAILED: {}: {error}", layout.cli.display());
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::entry_flags;

    /// An entry not attached to a terminal gets a console without a window; one attached shares it.
    #[test]
    fn an_entry_without_a_terminal_gets_a_console_without_a_window() {
        assert_eq!(entry_flags(false), 0x0800_0000);
        assert_eq!(entry_flags(true), 0);
    }
}
