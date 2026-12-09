//! COMMIT (§6 step 11) and uninstall's inverse: the Uninstall key, shortcuts (plus the
//! repair entry, "ATM 修复" or "ATM Repair"), and the Run value — only if the user had it, keeping its arguments,
//! now pointing straight at the root launcher instead of through `current`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use atm_install_state::{Transaction, repair};
use atm_locale::Lang;

use crate::env::{self, Env};
use crate::fsx;
use crate::registry::{self, RawValue};
use crate::shortcut::{self, Shortcut};
use crate::snapshot::Snapshot;

const DEFAULT_RUN_ARGS: &str = "--background --random-startup-delay";

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// The arguments of a Run command line after its (possibly quoted) executable.
pub fn run_arguments(command: &str) -> String {
    let command = command.trim();
    let rest = if let Some(stripped) = command.strip_prefix('"') {
        stripped.split_once('"').map(|(_, rest)| rest).unwrap_or("")
    } else {
        command.split_once(' ').map(|(_, rest)| rest).unwrap_or("")
    };
    rest.trim().to_owned()
}

fn today() -> String {
    // Civil date from Unix days (Howard Hinnant's algorithm), local enough for InstallDate.
    let days = (crate::store::now_ms() / 86_400_000) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}")
}

fn uninstall_values(
    env: &Env,
    version: &str,
    previous: Option<&BTreeMap<String, RawValue>>,
) -> BTreeMap<String, RawValue> {
    let root = &env.install_root;
    let kib = (fsx::dir_size(&env.app_dir(version))
        + crate::snapshot::ROOT_FILES
            .iter()
            .map(|relative| fsx::dir_size(&root.join(relative)))
            .sum::<u64>())
        / 1024;
    let mut values = BTreeMap::new();
    let text = |value: String| RawValue::string(&value);
    values.insert("DisplayName".into(), text(env::DISPLAY_NAME.into()));
    values.insert("DisplayVersion".into(), text(version.into()));
    values.insert("Publisher".into(), text(env::PUBLISHER.into()));
    values.insert("InstallLocation".into(), text(root.display().to_string()));
    values.insert(
        "DisplayIcon".into(),
        text(format!("{},0", env.launcher().display())),
    );
    values.insert(
        "UninstallString".into(),
        text(format!("{} --uninstall", quoted(&env.setup()))),
    );
    values.insert(
        "QuietUninstallString".into(),
        text(format!("{} --uninstall --quiet", quoted(&env.setup()))),
    );
    values.insert("NoModify".into(), RawValue::dword(1));
    values.insert("NoRepair".into(), RawValue::dword(1));
    values.insert(
        "EstimatedSize".into(),
        RawValue::dword(kib.min(u64::from(u32::MAX)) as u32),
    );
    // Keep what the first install recorded.
    let kept = |name: &str| previous.and_then(|values| values.get(name)).cloned();
    values.insert(
        "InstallDate".into(),
        kept("InstallDate").unwrap_or_else(|| RawValue::string(&today())),
    );
    if let Some(language) = kept("Language") {
        values.insert("Language".into(), language);
    }
    values
}

fn app_shortcut(env: &Env, toast_clsid: Option<String>) -> Shortcut {
    Shortcut {
        target: env.launcher().display().to_string(),
        arguments: String::new(),
        working_dir: env.install_root.display().to_string(),
        icon_path: env.launcher().display().to_string(),
        icon_index: 0,
        description: env::DISPLAY_NAME.into(),
        app_user_model_id: Some(env::APP_USER_MODEL_ID.into()),
        toast_activator_clsid: toast_clsid,
    }
}

fn repair_shortcut(env: &Env, name: &str) -> Shortcut {
    // The description goes with the entry's own name, not with this run's language.
    let lang = if name == repair::REPAIR_EN {
        Lang::En
    } else {
        Lang::ZhCn
    };
    Shortcut {
        target: env.setup().display().to_string(),
        arguments: "--repair".into(),
        working_dir: env.install_root.display().to_string(),
        icon_path: env.launcher().display().to_string(),
        icon_index: 0,
        description: crate::i18n::REPAIR_SHORTCUT_DESCRIPTION.pick(lang).into(),
        app_user_model_id: None,
        toast_activator_clsid: None,
    }
}

/// The repair entry's name for a registration (ADR-018): the one this transaction fixed at
/// LOCK, else whatever is in the Start menu now (an existing entry keeps its name), else the
/// installer's language. Every writer of the shortcut — COMMIT, the `commitPending` retry and
/// `--repair` — takes its name from here.
pub fn chosen_repair_name(env: &Env, txn: Option<&Transaction>) -> &'static str {
    if let Some(name) = txn
        .and_then(|txn| txn.repair_shortcut.as_deref())
        .and_then(|name| env::REPAIR_CANDIDATES.into_iter().find(|c| *c == name))
    {
        return name;
    }
    repair::repair_entry_in(Some(&env.start_menu_dir), atm_locale::current())
}

/// Write the repair entry under `name`, and never leave two: the other name goes if it is
/// this install's (left by an interrupted transaction or copied by hand). The snapshot covers
/// both names, so an undo puts back whichever was there before.
fn write_repair_entry(env: &Env, name: &str) -> Result<(), String> {
    shortcut::write(&env.repair_shortcut(name), &repair_shortcut(env, name))?;
    for other in env::REPAIR_CANDIDATES.into_iter().filter(|c| *c != name) {
        let path = env.repair_shortcut(other);
        if let Some(value) = shortcut::read(&path)? {
            if ours(env, &value.target) {
                fs::remove_file(&path).map_err(|error| error.to_string())?;
            } else {
                say!("register: {} points elsewhere, kept", path.display());
            }
        }
    }
    Ok(())
}

pub fn commit(
    env: &Env,
    version: &str,
    snapshot: &Snapshot,
    first_install: bool,
    repair_name: &str,
) -> Result<(), String> {
    registry::restore_key(
        &env.uninstall_key,
        &Some(uninstall_values(env, version, snapshot.uninstall.as_ref())),
    )?;
    let previous = |path: &Path| {
        snapshot
            .shortcuts
            .iter()
            .find(|entry| fsx::same_path(&entry.path, path))
            .and_then(|entry| entry.value.clone())
    };
    let start_menu = previous(&env.start_menu_shortcut());
    let desktop = previous(&env.desktop_shortcut());
    let toast = start_menu
        .as_ref()
        .or(desktop.as_ref())
        .and_then(|shortcut| shortcut.toast_activator_clsid.clone())
        .or_else(|| Some(env::TOAST_ACTIVATOR_CLSID.into()));
    shortcut::write(
        &env.start_menu_shortcut(),
        &app_shortcut(env, toast.clone()),
    )?;
    // The desktop shortcut is the user's choice: rewrite it if it was there, create it only
    // on a first install (as Squirrel did), never resurrect one the user deleted.
    if desktop.is_some() || first_install {
        shortcut::write(&env.desktop_shortcut(), &app_shortcut(env, toast))?;
    }
    write_repair_entry(env, repair_name)?;
    if let Some(run) = &snapshot.run {
        let arguments = run
            .as_string()
            .map(|command| run_arguments(&command))
            .filter(|arguments| !arguments.is_empty())
            .unwrap_or_else(|| DEFAULT_RUN_ARGS.into());
        registry::write_value(
            &env.run_key,
            env::RUN_VALUE,
            &RawValue::string(&format!("{} {arguments}", quoted(&env.launcher()))),
        )?;
    }
    crate::keepalive::settle(env, version);
    Ok(())
}

/// One of this install's own entry points, exactly — not merely something under the root.
fn ours(env: &Env, target: &str) -> bool {
    let target = Path::new(target.trim());
    [
        env.launcher(),
        env.setup(),
        env.current_link().join(env::LAUNCHER),
    ]
    .iter()
    .any(|entry| fsx::same_path(target, entry))
}

fn command_exe(command: &str) -> &str {
    let command = command.trim();
    match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => command.split(' ').next().unwrap_or(command),
    }
}

/// Uninstall, first half: the shortcuts and the Run value that start this install. What
/// points elsewhere (the user re-targeted it, another app took the name) stays.
pub fn remove_entries(env: &Env) -> Result<(), String> {
    if let Some(run) = registry::read_value(&env.run_key, env::RUN_VALUE)?
        && let Some(command) = run.as_string()
    {
        if ours(env, command_exe(&command)) {
            registry::delete_value(&env.run_key, env::RUN_VALUE)?;
        } else {
            say!("uninstall: Run value points elsewhere, kept: {command}");
        }
    }
    for path in crate::snapshot::shortcut_paths(env) {
        if let Some(value) = shortcut::read(&path)? {
            if ours(env, &value.target) {
                fs::remove_file(&path).map_err(|error| error.to_string())?;
            } else {
                say!("uninstall: {} points elsewhere, kept", path.display());
            }
        }
    }
    let _ = fs::remove_dir(&env.start_menu_dir);
    crate::keepalive::remove(env)
}

/// Uninstall, last: the Apps-list entry, only when it is this install's (it stays until
/// the files are gone, so an incomplete uninstall can be run again from there).
pub fn remove_uninstall_entry(env: &Env) -> Result<(), String> {
    let Some(values) = registry::read_key(&env.uninstall_key)? else {
        return Ok(());
    };
    let location = values
        .get("InstallLocation")
        .and_then(RawValue::as_string)
        .unwrap_or_default();
    let uninstaller = values
        .get("UninstallString")
        .and_then(RawValue::as_string)
        .unwrap_or_default();
    if fsx::same_path(Path::new(location.trim()), &env.install_root)
        && fsx::same_path(Path::new(command_exe(&uninstaller)), &env.setup())
    {
        registry::restore_key(&env.uninstall_key, &None)
    } else {
        say!("uninstall: the Uninstall entry belongs to another install, kept");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn only_this_installs_exact_entry_points_are_ours() {
        let env = Env {
            install_root: PathBuf::from(r"C:\Users\u\AppData\Local\AyanamiTaskManagerDesktop"),
            data_dir: PathBuf::from(r"C:\Users\u\AppData\Local\AyanamiTaskManager"),
            v3_root: PathBuf::from(r"C:\Users\u\AppData\Local\AyanamiTaskManager3"),
            start_menu_dir: PathBuf::new(),
            desktop_dir: PathBuf::new(),
            uninstall_key: String::new(),
            run_key: String::new(),
            scheduler_dir: None,
            sandbox: true,
        };
        for mine in [
            r"C:\Users\u\AppData\Local\AyanamiTaskManagerDesktop\AyanamiTaskManager.exe",
            r"c:\users\u\appdata\local\ayanamitaskmanagerdesktop\atm-setup.exe",
            r"C:\Users\u\AppData\Local\AyanamiTaskManager\current\AyanamiTaskManager.exe",
        ] {
            assert!(ours(&env, mine), "{mine}");
        }
        for other in [
            r"C:\Users\u\AppData\Local\AyanamiTaskManagerDesktop\..\OtherApp\other.exe",
            r"C:\Users\u\AppData\Local\AyanamiTaskManagerDesktop\tools\other.exe",
            r"C:\Users\u\AppData\Local\AyanamiTaskManagerDesktop\app-2.0.0\AyanamiTaskManager.exe",
        ] {
            assert!(!ours(&env, other), "{other}");
        }
        assert_eq!(
            command_exe(r#""C:\x\a b.exe" --uninstall"#),
            r"C:\x\a b.exe"
        );
        assert_eq!(command_exe(r"C:\x\a.exe --background"), r"C:\x\a.exe");
    }

    fn scratch_env(name: &str) -> Env {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("target")
            .join("setup-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dir = std::path::absolute(dir).unwrap();
        Env {
            install_root: dir.join("install"),
            data_dir: dir.join("data"),
            v3_root: dir.join("v3-data"),
            start_menu_dir: dir.join("start-menu"),
            desktop_dir: dir.join("desktop"),
            uninstall_key: r"Software\AyanamiTaskManagerUnitTest\Uninstall".into(),
            run_key: r"Software\AyanamiTaskManagerUnitTest\Run".into(),
            scheduler_dir: Some(dir.join("scheduler")),
            sandbox: true,
        }
    }

    fn entries(env: &Env) -> Vec<&'static str> {
        env::REPAIR_CANDIDATES
            .into_iter()
            .filter(|name| env.repair_shortcut(name).is_file())
            .collect()
    }

    fn txn_naming(name: Option<&str>) -> Transaction {
        let mut txn = Transaction::new(
            "t".into(),
            Some("3.2.0".into()),
            "3.3.0".into(),
            atm_install_state::TxnKind::Install,
        );
        txn.repair_shortcut = name.map(str::to_owned);
        txn
    }

    /// ADR-018：已有的修复入口不改名；没有时按语言命名；事务里定下的名字续做、撤销都不换；
    /// 写完之后只剩一个入口（另一个名字是本安装的就删掉，指向别处的不动）。
    #[test]
    fn the_repair_entry_keeps_its_name_and_never_doubles() {
        use atm_locale::scoped;
        let (zh, en) = (repair::REPAIR_ZH, repair::REPAIR_EN);
        let env = scratch_env("repair-entry-names");
        let chosen =
            |lang, txn: Option<&Transaction>| scoped(lang, || chosen_repair_name(&env, txn));
        // 都没有：按语言。
        assert_eq!(chosen(Lang::En, None), en);
        assert_eq!(chosen(Lang::ZhCn, None), zh);
        // 中文名 + 英文环境的升级（或 --repair）：沿用中文名，不多出第二个。
        write_repair_entry(&env, zh).unwrap();
        assert_eq!(chosen(Lang::En, None), zh);
        write_repair_entry(&env, chosen(Lang::En, None)).unwrap();
        assert_eq!(entries(&env), [zh]);
        let written = shortcut::read(&env.repair_shortcut(zh)).unwrap().unwrap();
        assert_eq!(written.arguments, "--repair");
        assert_eq!(written.description, "修复 AyanamiTaskManager 的安装");
        // 两个都在（被打断的事务、手工复制）：按语言取一个，写完只剩它。
        fs::copy(env.repair_shortcut(zh), env.repair_shortcut(en)).unwrap();
        assert_eq!(chosen(Lang::En, None), en);
        write_repair_entry(&env, chosen(Lang::En, None)).unwrap();
        assert_eq!(entries(&env), [en]);
        let written = shortcut::read(&env.repair_shortcut(en)).unwrap().unwrap();
        assert_eq!(
            written.description,
            "Repair the AyanamiTaskManager installation"
        );
        // 事务里记下的名字优先于开始菜单里现有的文件与语言（续做、--recover、撤销不换名）。
        assert_eq!(chosen(Lang::En, Some(&txn_naming(Some(zh)))), zh);
        // 旧日志没有这个字段、或写着不认识的名字：现查。
        assert_eq!(chosen(Lang::ZhCn, Some(&txn_naming(None))), en);
        assert_eq!(
            chosen(Lang::ZhCn, Some(&txn_naming(Some(r"..\evil.lnk")))),
            en
        );
        // 另一个名字指向别的程序：不是本安装的，不删。
        let mut foreign = written.clone();
        foreign.target = r"C:\Other\other.exe".into();
        shortcut::write(&env.repair_shortcut(zh), &foreign).unwrap();
        write_repair_entry(&env, en).unwrap();
        assert_eq!(entries(&env), [zh, en]);
        // 快照、回滚与卸载覆盖两个名字。
        let paths = crate::snapshot::shortcut_paths(&env);
        assert!(
            paths.contains(&env.repair_shortcut(zh)) && paths.contains(&env.repair_shortcut(en))
        );
        let _ = fs::remove_dir_all(env.install_root.parent().unwrap());
    }

    #[test]
    fn run_arguments_survive_quoting_styles() {
        assert_eq!(
            run_arguments(
                r#""C:\x\current\AyanamiTaskManager.exe" --background --random-startup-delay"#
            ),
            "--background --random-startup-delay"
        );
        assert_eq!(run_arguments(r"C:\x\a.exe --background"), "--background");
        assert_eq!(run_arguments(r#""C:\x\a.exe""#), "");
    }

    #[test]
    fn install_date_is_a_plausible_calendar_date() {
        let date = today();
        assert_eq!(date.len(), 8);
        let year: u32 = date[..4].parse().unwrap();
        let month: u32 = date[4..6].parse().unwrap();
        let day: u32 = date[6..].parse().unwrap();
        assert!(year >= 2026 && (1..=12).contains(&month) && (1..=31).contains(&day));
    }
}
