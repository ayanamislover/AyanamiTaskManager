//! Command line of the host. Unknown arguments are an error, never a guess (§3.1).

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    pub background: bool,
    pub random_startup_delay: bool,
    pub agent_wake: bool,
    pub txn_start: Option<String>,
    pub health_probe: Option<String>,
    /// `--cli <args…>` and `--doctor`: handed to atm.exe (06 §6, W6a) with inherited stdio,
    /// instead of the GUI.
    pub cli: Option<Vec<String>>,
    #[cfg(feature = "smoke")]
    pub smoke_quit: bool,
    /// lifecycle / 看门狗冒烟要发给主实例的命令（W5g）。
    #[cfg(feature = "smoke")]
    pub smoke_command: Option<atm_install_state::ipc::Command>,
}

fn is_txn_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    match argv.first().map(String::as_str) {
        Some("--cli") => {
            args.cli = Some(argv[1..].to_vec());
            return Ok(args);
        }
        Some("--doctor") if argv.len() == 1 => {
            args.cli = Some(vec!["doctor".into()]);
            return Ok(args);
        }
        _ => {}
    }
    let mut iter = argv.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--background" => args.background = true,
            "--random-startup-delay" => args.random_startup_delay = true,
            "--agent-wake" => args.agent_wake = true,
            "--txn-start" => match iter.next() {
                Some(id) if is_txn_id(id) => args.txn_start = Some(id.clone()),
                _ => return Err("TXN_ID_INVALID".into()),
            },
            "--health-probe" => {}
            "--txn" => match iter.next() {
                Some(id) if is_txn_id(id) => args.health_probe = Some(id.clone()),
                _ => return Err("TXN_ID_INVALID".into()),
            },
            #[cfg(feature = "smoke")]
            "--smoke-quit" => args.smoke_quit = true,
            #[cfg(feature = "smoke")]
            "--smoke-stall-ui" => {
                args.smoke_command = Some(atm_install_state::ipc::Command::SmokeStallUi)
            }
            #[cfg(feature = "smoke")]
            "--smoke-stall-writer" => {
                args.smoke_command = Some(atm_install_state::ipc::Command::SmokeStallWriter)
            }
            // 保活冒烟（W8c）：托盘「完全退出」的分支，与 setup 发的那条 QUIT。
            #[cfg(feature = "smoke")]
            "--smoke-tray-quit" => {
                args.smoke_command = Some(atm_install_state::ipc::Command::SmokeTrayQuit)
            }
            #[cfg(feature = "smoke")]
            "--smoke-setup-quit" => {
                args.smoke_command = Some(atm_install_state::ipc::Command::Quit)
            }
            other => return Err(format!("ARGUMENT_UNKNOWN: {other}")),
        }
    }
    if argv.iter().any(|arg| arg == "--health-probe") != args.health_probe.is_some() {
        return Err("HEALTH_PROBE_REQUIRES_TXN".into());
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn gui_flags_and_transaction_ids() {
        let args = parse(&v(&["--background", "--random-startup-delay"])).unwrap();
        assert!(args.background && args.random_startup_delay && !args.agent_wake);
        assert_eq!(
            parse(&v(&["--txn-start", "t-1"]))
                .unwrap()
                .txn_start
                .as_deref(),
            Some("t-1")
        );
        assert_eq!(
            parse(&v(&["--health-probe", "--txn", "t1"]))
                .unwrap()
                .health_probe
                .as_deref(),
            Some("t1")
        );
        assert!(parse(&v(&["--health-probe"])).is_err());
        assert!(parse(&v(&["--txn-start", "../x"])).is_err());
        assert!(parse(&v(&["--open-devtools"])).is_err());
    }

    #[test]
    fn cli_commands_are_handed_over_whole() {
        assert_eq!(parse(&v(&["--doctor"])).unwrap().cli, Some(v(&["doctor"])));
        assert_eq!(
            parse(&v(&["--cli", "project", "list"])).unwrap().cli,
            Some(v(&["project", "list"]))
        );
    }
}
