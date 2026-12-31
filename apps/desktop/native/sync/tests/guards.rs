//! NS-5（子进程）与 NS-7（Agent 配置）：atm-sync 根本没有这两条通道，集成用例只能验「拒绝后没变化」，
//! 验不出「通道不存在」。所以由这里看着源码与依赖：出现即红。

use std::path::Path;

/// 开子进程或碰 Agent 配置的写法（`std::process::id()` 只取进程号，不算）。
const FORBIDDEN: &[&str] = &[
    "process::Command",
    "process::Child",
    "process::Stdio",
    "process::{",
    "std::process;",
    "std::process as",
    "Command::new",
    "CreateProcess",
    "ShellExecute",
    "WinExec",
    ".codex",
    ".claude",
    "mcp_servers",
    "atm_agents",
];

fn hits(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        for f in FORBIDDEN {
            if line.contains(f) {
                out.push(format!("{}: {f}", n + 1));
            }
        }
    }
    out
}

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn the_sync_crate_has_no_subprocess_or_agent_config_channel() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    assert!(files.len() >= 15, "{files:?}");
    let mut found = Vec::new();
    for f in &files {
        for h in hits(&std::fs::read_to_string(f).unwrap()) {
            found.push(format!("{}:{h}", f.display()));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
    // 依赖里也没有 atm-agents。
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(
        !manifest.contains("atm-agents"),
        "atm-sync 不依赖 atm-agents"
    );
}

/// 阳性对照：每一种写法都认得出来。
#[test]
fn the_guard_recognises_every_forbidden_form() {
    for f in FORBIDDEN {
        assert_eq!(
            hits(&format!("let x = 1;\n    {f}(\"node\");\n")),
            [format!("2: {f}")],
            "{f}"
        );
    }
    assert_eq!(
        hits("let x = std::process::Command::new(\"node\");").len(),
        2
    );
    assert_eq!(hits("use std::process::{Command, Stdio};").len(), 1);
    assert_eq!(hits("use std::process as p;").len(), 1);
    assert!(hits("temporary.push(format!(\".{}.tmp\", std::process::id()));").is_empty());
    assert!(hits("let dir = home.join(\".codex\").join(\"config.toml\");").len() == 1);
}

fn code_lines(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .map(|(n, l)| (n + 1, l.split("//").next().unwrap_or("").to_owned()))
        .collect()
}

/// 中继客户端与空间存储只在 atm-sync 里用：别的 crate 的源码出现它们即红。
#[test]
fn no_other_crate_talks_to_the_relay() {
    let native = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for e in std::fs::read_dir(native).unwrap().flatten() {
        let src = e.path().join("src");
        if src.is_dir() && e.file_name() != "sync" {
            sources(&src, &mut files);
        }
    }
    assert!(files.len() > 50, "{}", files.len());
    let mut found = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        for word in ["SpaceStore", "RelayClient", "put_document"] {
            if text.contains(word) {
                found.push(format!("{}: {word}", f.display()));
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// 评审 vault-sync R3-1：密钥库这一步的每个中继请求都经自带有界 429 等待重试的 `relay::Patient`。它只拿到
/// `Patient`，源码里（注释不算）出现 `RelayClient` 或 `.client` 即红——不会再有「某个方向没接重试」。
#[test]
fn the_vault_step_only_talks_to_the_relay_through_the_patient_handle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("src").join("desk_vault.rs")).unwrap();
    let code: String = code_lines(&text)
        .into_iter()
        .map(|(_, l)| l)
        .collect::<Vec<_>>()
        .join("\n");
    for banned in ["RelayClient", ".client"] {
        assert!(!code.contains(banned), "desk_vault.rs uses {banned}");
    }
    assert!(code.contains("Patient"), "positive control");
    // 写与删的出口也只收 `Patient`。
    let outbound = std::fs::read_to_string(root.join("src").join("outbound.rs")).unwrap();
    for f in ["pub fn desk_object_missing(", "pub fn desk_remove("] {
        let at = outbound.find(f).unwrap();
        let sig = &outbound[at..at + outbound[at..].find(") ->").unwrap()];
        assert!(sig.contains("&Patient<'_>"), "{f}");
        assert!(!sig.contains("RelayClient"), "{f}");
    }
}
