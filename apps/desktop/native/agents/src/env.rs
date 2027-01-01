//! 客户端配置在哪里（2.0 `agent-config/src/mcp-paths.ts`），与写进配置的启动方式（2.0 `mcp-launch.ts`）。
//!
//! 所有路径都从 [`AgentEnv`] 推出：常驻进程按本进程的环境构造（[`AgentEnv::from_process`]），用例给一个合成的家目录，
//! 不碰真实的 `~/.codex`、`~/.claude.json`。

use crate::Launch;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 随产品装的 MCP 桥。
pub const SHIM: &str = if cfg!(windows) {
    "atm-mcp.exe"
} else {
    "atm-mcp"
};
pub const CLAUDE_DESKTOP_CONFIG: &str = "claude_desktop_config.json";

/// 跑 `claude` 命令行（Claude Code 的 user scope 只能由它代写）。失败时返回 stderr 或原因。
pub trait Cli: Send + Sync {
    fn run(&self, cli: &Path, args: &[String]) -> Result<(), String>;
}

/// 真的起进程。`.cmd` / `.bat`（npm 装的 shim）经 `cmd.exe /d /s /c` 跑。
pub struct ProcessCli;

impl Cli for ProcessCli {
    fn run(&self, cli: &Path, args: &[String]) -> Result<(), String> {
        let lower = cli.to_string_lossy().to_ascii_lowercase();
        let mut command = if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let mut line = quote(&cli.to_string_lossy());
            for a in args {
                line.push(' ');
                line.push_str(&quote(a));
            }
            let mut c = std::process::Command::new("cmd.exe");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                c.arg("/d")
                    .arg("/s")
                    .arg("/c")
                    .raw_arg(format!("\"{line}\""));
            }
            #[cfg(not(windows))]
            c.arg("/c").arg(line);
            c
        } else {
            let mut c = std::process::Command::new(cli);
            c.args(args);
            // npm 装的 claude 是 `#!/usr/bin/env node` 脚本，node 就在它旁边；登录时启动的程序 PATH 里没有那个目录。
            #[cfg(unix)]
            if let Some(dir) = cli.parent() {
                let inherited = std::env::var_os("PATH").unwrap_or_default();
                let path =
                    std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&inherited));
                if let Ok(path) = std::env::join_paths(path) {
                    c.env("PATH", path);
                }
            }
            c
        };
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let out = command
            .output()
            .map_err(|e| format!("CLAUDE_CODE_CLI_FAILED: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(format!(
                "CLAUDE_CODE_CLI_FAILED: {}",
                if stderr.is_empty() {
                    format!("exit {:?}", out.status.code())
                } else {
                    stderr
                }
            ))
        }
    }
}

/// Windows 命令行的一个参数（C 运行库的解析规则：反斜杠只在引号前要成对）。
fn quote(arg: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
                continue;
            }
            _ => {}
        }
        if c != '\\' {
            out.push_str(&"\\".repeat(slashes));
            slashes = 0;
            out.push(c);
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

#[derive(Clone)]
pub struct AgentEnv {
    /// 用户目录（`~`）。
    pub home: PathBuf,
    pub appdata: PathBuf,
    pub localappdata: PathBuf,
    /// 找 `claude` 用的 PATH。
    pub path: Option<OsString>,
    /// 共享的 Agent 文档目录（00 §5 #6）：指南、文档与 Skills 的来源，由运行中的版本维护；`current` 链接也在这里。
    pub docs_root: PathBuf,
    /// 写进配置的启动方式（不带 `--profile`），见 [`launch_for`]。
    pub launch: Launch,
    pub cli: Arc<dyn Cli>,
}

/// 桥的启动方式：`<文档目录>\current\resources\atm-mcp.exe`（安装事务维护的目录链接，路径不随版本变，客户端拿着
/// 多久以前的配置都能起来）；链接还没建（开发构建）时用正在运行的这份安装里的 shim。
/// macOS 没有这个链接：升级就地换掉 `.app`，里面的路径本来就不变。
pub fn launch_for(docs_root: &Path, installed_shim: &Path) -> Launch {
    let linked = docs_root.join("current").join("resources").join(SHIM);
    let command = if linked.exists() {
        linked
    } else {
        installed_shim.to_path_buf()
    };
    Launch::new(command.to_string_lossy().into_owned())
}

impl AgentEnv {
    /// 按本进程的环境：`USERPROFILE`、`APPDATA`、`LOCALAPPDATA`、`PATH`；macOS 上是家目录与它下面的
    /// `Library/Application Support`。
    pub fn from_process(docs_root: &Path, installed_shim: &Path) -> AgentEnv {
        #[cfg(windows)]
        let (home, appdata, localappdata) = {
            let var = |k: &str| {
                std::env::var_os(k)
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            };
            let home = var("USERPROFILE")
                .or_else(|| var("HOME"))
                .unwrap_or_else(|| PathBuf::from("."));
            (
                home.clone(),
                var("APPDATA").unwrap_or_else(|| home.join("AppData").join("Roaming")),
                var("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData").join("Local")),
            )
        };
        #[cfg(not(windows))]
        let (home, appdata, localappdata) = {
            let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
            let support = home.join("Library").join("Application Support");
            (home, support.clone(), support)
        };
        AgentEnv {
            appdata,
            localappdata,
            path: std::env::var_os("PATH"),
            launch: launch_for(docs_root, installed_shim),
            docs_root: docs_root.to_path_buf(),
            home,
            cli: Arc::new(ProcessCli),
        }
    }

    pub fn codex_config(&self) -> PathBuf {
        self.home.join(".codex").join("config.toml")
    }
    pub fn codex_rule(&self) -> PathBuf {
        self.home.join(".codex").join("AGENTS.md")
    }
    pub fn codex_skills(&self) -> PathBuf {
        self.home.join(".codex").join("skills")
    }
    pub fn claude_rule(&self) -> PathBuf {
        self.home.join(".claude").join("CLAUDE.md")
    }
    pub fn claude_skills(&self) -> PathBuf {
        self.home.join(".claude").join("skills")
    }
    pub fn claude_code_config(&self) -> PathBuf {
        self.home.join(".claude.json")
    }
    pub fn kimi_dir(&self) -> PathBuf {
        self.home.join(".kimi-code")
    }
    pub fn kimi_config(&self) -> PathBuf {
        self.kimi_dir().join("mcp.json")
    }
    pub fn kimi_rule(&self) -> PathBuf {
        self.kimi_dir().join("AGENTS.md")
    }
    pub fn kimi_skills(&self) -> PathBuf {
        self.kimi_dir().join("skills")
    }
    pub fn grok_dir(&self) -> PathBuf {
        self.home.join(".grok")
    }
    pub fn grok_config(&self) -> PathBuf {
        self.grok_dir().join("config.toml")
    }
    pub fn grok_rule(&self) -> PathBuf {
        self.grok_dir().join("AGENTS.md")
    }
    pub fn grok_skills(&self) -> PathBuf {
        self.grok_dir().join("skills")
    }
    /// Skills 的来源：`<文档目录>\skills`（Agent 文档安装维护）。
    pub fn skills_source(&self) -> PathBuf {
        self.docs_root.join("skills")
    }

    /// Claude Desktop 的配置：经典安装与 MSIX 容器里父目录已存在的那些（MSIX 在前，按名字排序）；一个都没有时
    /// 回落到经典路径（2.0 `claudeDesktopConfigPaths`）。
    pub fn claude_desktop_configs(&self) -> Vec<PathBuf> {
        let classic = self.appdata.join("Claude").join(CLAUDE_DESKTOP_CONFIG);
        let packages = self.localappdata.join("Packages");
        let mut packaged: Vec<PathBuf> = std::fs::read_dir(&packages)
            .map(|it| {
                it.flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("Claude_"))
                    .map(|e| {
                        e.path()
                            .join("LocalCache")
                            .join("Roaming")
                            .join("Claude")
                            .join(CLAUDE_DESKTOP_CONFIG)
                    })
                    .collect()
            })
            .unwrap_or_default();
        packaged.sort();
        let live: Vec<PathBuf> = packaged
            .into_iter()
            .chain(std::iter::once(classic.clone()))
            .filter(|p| p.parent().is_some_and(Path::exists))
            .collect();
        if live.is_empty() { vec![classic] } else { live }
    }

    /// `claude` 命令行：`~/.local/bin/claude(.exe)`、`%APPDATA%\npm\claude(.cmd)`，macOS 上还有 Homebrew 的两个目录
    /// （登录时启动的程序 PATH 里没有它们），再按 PATH 找；找不到是 `None`，不会回落到直接改写 `~/.claude.json`。
    pub fn find_claude_cli(&self) -> Option<PathBuf> {
        let fixed = [
            self.home.join(".local").join("bin").join("claude.exe"),
            self.home.join(".local").join("bin").join("claude"),
            #[cfg(windows)]
            self.appdata.join("npm").join("claude.cmd"),
            #[cfg(windows)]
            self.appdata.join("npm").join("claude"),
            #[cfg(not(windows))]
            PathBuf::from("/opt/homebrew/bin/claude"),
            #[cfg(not(windows))]
            PathBuf::from("/usr/local/bin/claude"),
        ];
        if let Some(found) = fixed.into_iter().find(|p| p.is_file()) {
            return Some(found);
        }
        let path = self.path.as_ref()?;
        for dir in std::env::split_paths(path) {
            for ext in [".exe", ".cmd", ".bat", ""] {
                let candidate = dir.join(format!("claude{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// 评审派单用的 codex（ATM-T-1286）：官方安装器的 `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe`、
    /// npm 全局装法的 `%APPDATA%\npm\codex.cmd`，其次 PATH 上的 `codex.exe` / `codex.cmd` / `codex.bat` / `codex`。
    pub fn find_codex_cli(&self) -> Option<PathBuf> {
        let fixed = [
            self.localappdata
                .join("Programs")
                .join("OpenAI")
                .join("Codex")
                .join("bin")
                .join("codex.exe"),
            self.appdata.join("npm").join("codex.cmd"),
            self.home.join(".local").join("bin").join("codex.exe"),
        ];
        if let Some(found) = fixed.into_iter().find(|p| p.is_file()) {
            return Some(found);
        }
        let path = self.path.as_ref()?;
        for dir in std::env::split_paths(path) {
            for ext in [".exe", ".cmd", ".bat", ""] {
                let candidate = dir.join(format!("codex{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted_for_the_c_runtime() {
        assert_eq!(quote("plain"), "\"plain\"");
        assert_eq!(quote(r#"{"a":"C:\x\"}"#), r#""{\"a\":\"C:\x\\\"}""#);
        assert_eq!(quote(r"C:\dir\"), r#""C:\dir\\""#);
    }

    /// Mac 上各客户端真实的配置位置；桥就是 `.app` 里的那一个。
    #[test]
    #[cfg(target_os = "macos")]
    fn a_mac_keeps_client_configs_under_the_home_folder() {
        let shim = Path::new("/Applications/AyanamiTaskManager.app/Contents/MacOS/atm-mcp");
        let env = AgentEnv::from_process(Path::new("/nowhere"), shim);
        let home = std::env::home_dir().unwrap();
        assert_eq!(
            env.claude_desktop_configs(),
            [home.join("Library/Application Support/Claude/claude_desktop_config.json")]
        );
        assert_eq!(env.claude_code_config(), home.join(".claude.json"));
        assert_eq!(env.codex_config(), home.join(".codex/config.toml"));
        assert_eq!(env.launch.command, shim.to_string_lossy());
    }

    /// npm 装的 `claude` 要靠同目录的 `node`：PATH 里没有那个目录也起得来。
    #[test]
    #[cfg(unix)]
    fn a_script_cli_finds_the_interpreter_beside_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/agents-tests/cli-path");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, body) in [
            ("atm-fake-node", "#!/bin/sh\nexit 0\n"),
            ("claude", "#!/usr/bin/env atm-fake-node\n"),
        ] {
            let file = dir.join(name);
            std::fs::write(&file, body).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        ProcessCli.run(&dir.join("claude"), &[]).unwrap();
    }
}
