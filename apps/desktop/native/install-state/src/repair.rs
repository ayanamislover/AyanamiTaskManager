//! 开始菜单里的修复入口（ADR-018 第 2 节「开始菜单『ATM 修复』快捷方式」）。
//!
//! 新安装按安装器的生效语言命名（`ATM 修复.lnk` / `ATM Repair.lnk`），已有安装不改名。名字不另存：
//! 以开始菜单里实际存在的文件为准，每次现查。安装器、根启动器、宿主与 `jobs` 都从这里取，
//! 所以「请运行开始菜单里的『…』」这类提示指向的总是真实存在的那一个——英文界面配中文名快捷方式时也一样，
//! 读不了安装记录时也一样（这条路径只看文件）。

use atm_locale::Lang;
use std::path::{Path, PathBuf};

/// Squirrel 用过的开始菜单文件夹（`Programs\ayanami`），安装器沿用。
pub const START_MENU_FOLDER: &str = "ayanami";
/// 中文名（3.3 之前的安装都是这个名字）。
pub const REPAIR_ZH: &str = "ATM 修复.lnk";
pub const REPAIR_EN: &str = "ATM Repair.lnk";
/// 两个候选。快照、回滚、卸载都覆盖这两个路径。
pub const REPAIR_CANDIDATES: [&str; 2] = [REPAIR_ZH, REPAIR_EN];

/// 开始菜单里本产品的文件夹：`%APPDATA%\Microsoft\Windows\Start Menu\Programs\ayanami`。
/// 演练沙箱（`ATM_SETUP_SANDBOX`）里是 `<沙箱>\start-menu\ayanami`，与安装器的沙箱布局相同。
/// 这里只用来查名字（只读），所以生产构建也认沙箱变量：它最多让提示里的名字换一个候选。
pub fn start_menu_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(sandbox) = var("ATM_SETUP_SANDBOX") {
        return Some(
            PathBuf::from(sandbox)
                .join("start-menu")
                .join(START_MENU_FOLDER),
        );
    }
    var("APPDATA").map(|appdata| start_menu_dir_in(Path::new(&appdata)))
}

/// `appdata` 下的开始菜单文件夹（安装器自己算 `APPDATA` 时用同一个拼法）。
pub fn start_menu_dir_in(appdata: &Path) -> PathBuf {
    appdata
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join(START_MENU_FOLDER)
}

/// 这种语言下新建的修复入口叫什么。
pub const fn default_repair_name(lang: Lang) -> &'static str {
    match lang {
        Lang::ZhCn => REPAIR_ZH,
        Lang::En => REPAIR_EN,
    }
}

/// 现查修复入口的文件名（含 `.lnk`）：恰好有一个候选就用它；两个都在（被打断的事务或手工复制之后）
/// 用与 `lang` 相符的那个，下一次安装或修复会删掉另一个；都不在（便携版、被用户删掉）用 `lang` 的默认名。
pub fn repair_entry_in(dir: Option<&Path>, lang: Lang) -> &'static str {
    let present = |name: &str| dir.is_some_and(|dir| dir.join(name).is_file());
    match (present(REPAIR_ZH), present(REPAIR_EN)) {
        (true, false) => REPAIR_ZH,
        (false, true) => REPAIR_EN,
        _ => default_repair_name(lang),
    }
}

/// [`repair_entry_in`]：本机的开始菜单、进程的当前语言。
pub fn repair_entry() -> &'static str {
    repair_entry_in(start_menu_dir().as_deref(), atm_locale::current())
}

/// 开始菜单项显示的名字：文件名去掉 `.lnk`（「ATM 修复」或「ATM Repair」）。
pub fn repair_label(name: &str) -> &str {
    name.strip_suffix(".lnk").unwrap_or(name)
}

/// 提示里用的名字：[`repair_entry`] 去掉扩展名。
pub fn repair_entry_label() -> &'static str {
    repair_label(repair_entry())
}

/// 事务日志里记下的名字是不是两个候选之一（读来的值要拼路径，别的一律不认）。
pub fn is_repair_name(name: &str) -> bool {
    REPAIR_CANDIDATES.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        // 放在 target 下，不在 %TEMP% 里留东西（与 durable 的用例同一处）。
        let dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("..")
                    .join("target")
            })
            .join("install-state-unit")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_existing_entry_wins_over_the_language() {
        let dir = scratch("repair-existing");
        std::fs::write(dir.join(REPAIR_ZH), b"lnk").unwrap();
        assert_eq!(repair_entry_in(Some(&dir), Lang::En), REPAIR_ZH);
        assert_eq!(repair_entry_in(Some(&dir), Lang::ZhCn), REPAIR_ZH);
        std::fs::remove_file(dir.join(REPAIR_ZH)).unwrap();
        std::fs::write(dir.join(REPAIR_EN), b"lnk").unwrap();
        assert_eq!(repair_entry_in(Some(&dir), Lang::ZhCn), REPAIR_EN);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn both_or_neither_follow_the_language() {
        let dir = scratch("repair-both");
        assert_eq!(repair_entry_in(Some(&dir), Lang::En), REPAIR_EN);
        assert_eq!(repair_entry_in(Some(&dir), Lang::ZhCn), REPAIR_ZH);
        assert_eq!(repair_entry_in(None, Lang::En), REPAIR_EN);
        for name in REPAIR_CANDIDATES {
            std::fs::write(dir.join(name), b"lnk").unwrap();
        }
        assert_eq!(repair_entry_in(Some(&dir), Lang::En), REPAIR_EN);
        assert_eq!(repair_entry_in(Some(&dir), Lang::ZhCn), REPAIR_ZH);
        // 同名目录不是快捷方式。
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(REPAIR_ZH)).unwrap();
        assert_eq!(repair_entry_in(Some(&dir), Lang::En), REPAIR_EN);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn labels_drop_the_extension_and_names_are_checked() {
        assert_eq!(repair_label(REPAIR_ZH), "ATM 修复");
        assert_eq!(repair_label(REPAIR_EN), "ATM Repair");
        assert!(is_repair_name(REPAIR_ZH) && is_repair_name(REPAIR_EN));
        for bad in ["", "ATM 修复", r"..\ATM Repair.lnk", "atm repair.lnk"] {
            assert!(!is_repair_name(bad), "{bad}");
        }
        assert_eq!(
            start_menu_dir_in(Path::new(r"C:\Users\u\AppData\Roaming")),
            Path::new(r"C:\Users\u\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\ayanami")
        );
    }
}
