//! ADR-018 第 2 节：根启动器读不了安装记录时要给出修复入口，名字按开始菜单里实际存在的文件现查——
//! 中文名的快捷方式配英文环境，提示仍指向「ATM 修复」；英文环境、没有快捷方式时是「ATM Repair」。
//! 启动器拷进一个合成的安装根运行（它以自己所在的目录为安装根），开始菜单经合成的 `APPDATA` 换到用例目录。

use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("target")
        })
        .join("launcher-tests")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::path::absolute(dir).unwrap()
}

/// 安装根里只有启动器与一份写坏的事务日志；没有 atm-setup，恢复拉不起来。
fn broken_install(dir: &Path) -> PathBuf {
    let install = dir.join("install");
    std::fs::create_dir_all(install.join("state")).unwrap();
    std::fs::write(install.join("state").join("install.json"), "{ torn").unwrap();
    let launcher = install.join("AyanamiTaskManager.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_atm-launcher"), &launcher).unwrap();
    launcher
}

fn run(dir: &Path, launcher: &Path, lang: &str) -> (Option<i32>, String) {
    let output = Command::new(launcher)
        .arg("--doctor")
        .env("APPDATA", dir.join("appdata"))
        .env("ATM3_DATA_DIR", dir.join("v3-data"))
        .env("ATM_DATA_DIR", dir.join("data"))
        .env("ATM_LANG", lang)
        .output()
        .unwrap();
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn an_unreadable_journal_names_the_repair_entry_that_exists() {
    let dir = scratch("repair-hint");
    let launcher = broken_install(&dir);
    let start_menu = atm_install_state::repair::start_menu_dir_in(&dir.join("appdata"));
    std::fs::create_dir_all(&start_menu).unwrap();

    // 没有修复入口：按语言。
    let (code, stderr) = run(&dir, &launcher, "en");
    assert_eq!(code, Some(3), "{stderr}");
    assert!(
        stderr.contains("The install state can't be read") && stderr.contains("\"ATM Repair\""),
        "{stderr}"
    );

    // 中文名的快捷方式 + 英文环境：句子是英文，名字是真实存在的那一个。
    std::fs::write(start_menu.join("ATM 修复.lnk"), b"lnk").unwrap();
    let (code, stderr) = run(&dir, &launcher, "en");
    assert_eq!(code, Some(3), "{stderr}");
    assert!(
        stderr.contains("Run \"ATM 修复\" from the Start menu."),
        "{stderr}"
    );

    // 中文环境照旧。
    let (_, stderr) = run(&dir, &launcher, "zh-CN");
    assert!(
        stderr.contains("请运行开始菜单里的「ATM 修复」。"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
