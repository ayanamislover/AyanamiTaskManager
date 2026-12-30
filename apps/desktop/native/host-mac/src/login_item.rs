//! 登录时启动：`~/Library/LaunchAgents` 里的一个 LaunchAgent（ADR-021 第 5 节）。
//!
//! 这里只写、删那个文件，下次登录生效。不叫 launchd 立即装上或撤下：正在跑的往往就是它拉起来的，一撤就把自己停了。
//! 安装脚本装完时自己装上（scripts/install-mac.sh）。

use std::io;
use std::path::{Path, PathBuf};

pub const LABEL: &str = "com.ayanamislover.atm";

/// 指到别处的数据根跟着登录项走：不然登录后起来的是另一份数据。
const ROOTS: [&str; 2] = ["ATM3_DATA_DIR", "ATM_DATA_DIR"];

fn file() -> io::Result<PathBuf> {
    std::env::home_dir()
        .map(|home| {
            home.join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist"))
        })
        .ok_or_else(|| io::Error::other("no home folder"))
}

pub fn enabled(exe: &Path) -> bool {
    file()
        .and_then(std::fs::read_to_string)
        .is_ok_and(|text| text.contains(&string(&exe.to_string_lossy())))
}

pub fn set(exe: &Path, on: bool) -> io::Result<()> {
    let file = file()?;
    if on {
        let roots: Vec<(&str, String)> = ROOTS
            .into_iter()
            .filter_map(|key| Some((key, std::env::var(key).ok().filter(|v| !v.is_empty())?)))
            .collect();
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        return std::fs::write(file, plist(exe, &roots));
    }
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn string(text: &str) -> String {
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<string>{text}</string>")
}

/// `KeepAlive`：崩溃了由 launchd 重新拉起；正常退出（用户点了退出）不拉。`Interactive`：不按后台任务限速。
fn plist(exe: &Path, roots: &[(&str, String)]) -> String {
    let mut environment = String::new();
    if !roots.is_empty() {
        environment.push_str("\t<key>EnvironmentVariables</key>\n\t<dict>\n");
        for (key, value) in roots {
            environment.push_str(&format!("\t\t<key>{key}</key>\n\t\t{}\n", string(value)));
        }
        environment.push_str("\t</dict>\n");
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	{label}
	<key>ProgramArguments</key>
	<array>
		{exe}
		<string>--background</string>
	</array>
{environment}	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
        label = string(LABEL),
        exe = string(&exe.to_string_lossy()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 系统自己的 plutil 认这份文件，读出来的就是要的内容；路径里的特殊字符不会弄坏它。
    #[test]
    fn launchd_reads_back_what_was_meant() {
        let exe = Path::new("/Applications/A & <B>.app/Contents/MacOS/AyanamiTaskManager");
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/host-mac-unit");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("login-item.plist");
        std::fs::write(&file, plist(exe, &[("ATM3_DATA_DIR", "/tmp/a b".into())])).unwrap();
        let out = std::process::Command::new("/usr/bin/plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(&file)
            .output()
            .unwrap();
        let read: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            read,
            serde_json::json!({
                "Label": LABEL,
                "ProgramArguments": [exe.to_str().unwrap(), "--background"],
                "EnvironmentVariables": { "ATM3_DATA_DIR": "/tmp/a b" },
                "RunAtLoad": true,
                "KeepAlive": { "SuccessfulExit": false },
                "ProcessType": "Interactive",
            })
        );
        assert!(!plist(exe, &[]).contains("EnvironmentVariables"));
    }
}
