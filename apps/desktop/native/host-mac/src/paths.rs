//! 东西都在哪。程序只从装好的 `<名字>.app` 里跑：命令行、MCP 桥和它同一个目录，界面与 Agent 文档在 `Resources`。

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub exe: PathBuf,
    pub resources: PathBuf,
    /// Agent 文档与 Skills 装进去的目录。Windows 上它也是 2.x 的数据根，Mac 上只放这些。
    pub docs_root: PathBuf,
    pub v3_root: PathBuf,
}

impl Layout {
    pub fn resolve() -> Result<Layout, String> {
        let exe = std::env::current_exe()
            .and_then(|exe| exe.canonicalize())
            .map_err(|error| error.to_string())?;
        let (exe, resources) = bundle(&exe).ok_or("LAYOUT_UNKNOWN: not inside an .app")?;
        Ok(Layout {
            exe,
            resources,
            docs_root: atm_install_state::data_dir()?,
            v3_root: atm_install_state::startup::v3_root()?,
        })
    }

    pub fn renderer(&self) -> PathBuf {
        self.resources.join("renderer")
    }

    pub fn beside(&self, name: &str) -> PathBuf {
        self.exe.with_file_name(name)
    }
}

fn bundle(exe: &Path) -> Option<(PathBuf, PathBuf)> {
    let contents = exe.parent()?.parent()?;
    let resources = contents.join("Resources");
    resources
        .join("renderer")
        .join("index.html")
        .is_file()
        .then(|| (exe.to_path_buf(), resources))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 规则块写给 Agent 的路径就是文档真正装进去的地方。
    #[test]
    fn agents_are_pointed_at_the_guide_that_gets_installed() {
        let home = std::env::home_dir().unwrap();
        let root = atm_install_state::app_data()
            .unwrap()
            .join("AyanamiTaskManager");
        let written = atm_agents::rules::GUIDE_PATH.strip_prefix("~/").unwrap();
        assert_eq!(home.join(written), root.join(atm_agents::docs::GUIDE));
    }

    #[test]
    fn only_a_bundle_with_the_interface_counts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/host-mac-unit/layout");
        let _ = std::fs::remove_dir_all(&root);
        let contents = root.join("ATM.app/Contents");
        let exe = contents.join("MacOS/AyanamiTaskManager");
        assert_eq!(bundle(&exe), None);
        std::fs::create_dir_all(contents.join("Resources/renderer")).unwrap();
        std::fs::write(contents.join("Resources/renderer/index.html"), "").unwrap();
        assert_eq!(
            bundle(&exe),
            Some((exe.clone(), contents.join("Resources")))
        );
    }
}
