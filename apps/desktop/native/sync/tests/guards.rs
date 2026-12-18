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

/// 评审 WI-03 R5-P1-02/03、R6-P3-01、R7-P1-02：对中继的写与删只能经 `src/outbound.rs`（同步暂停的唯一出口）。
/// 别的源码文件出现写中继、删中继的调用即红——方法调用（`.name(`）与关联函数调用（`::name(`）都算；`space.rs`
/// 是这些方法的定义处（内部互相调用 `write_object` / `delete_object` / `put_document` / `delete_document`），
/// `relay.rs` 定义 `put_document` / `delete_document`。注释里的同名文字不算。
const RELAY_WRITES: &[&str] = &[
    "write_head(",
    "write_project(",
    "write_ack(",
    "write_device(",
    "write_revoked(",
    "write_command(",
    "write_object(",
    "put_document(",
    "delete_project(",
    "delete_command(",
    "delete_ack(",
    "delete_device(",
    "delete_object(",
    "delete_document(",
];

/// 定义处内部允许的调用。
const RELAY_INTERNAL: &[&str] = &[
    "write_object(",
    "put_document(",
    "delete_object(",
    "delete_document(",
];

fn code_lines(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .map(|(n, l)| (n + 1, l.split("//").next().unwrap_or("").to_owned()))
        .collect()
}

/// 整个文件的代码（行尾注释去掉）去掉空白后再找，跨行、带空白的调用也认得出；行号取 `.` 所在的行。
fn relay_writes(text: &str) -> Vec<String> {
    let (mut compact, mut line_of) = (Vec::new(), Vec::new());
    for (n, line) in code_lines(text) {
        for c in line.chars().filter(|c| !c.is_whitespace()) {
            compact.push(c);
            line_of.push(n);
        }
    }
    let text: String = compact.iter().collect();
    let mut out = Vec::new();
    for name in RELAY_WRITES {
        for w in [format!(".{name}"), format!("::{name}")] {
            let mut at = 0;
            while let Some(found) = text[at..].find(&w) {
                let byte = at + found;
                out.push(format!("{}: {w}", line_of[text[..byte].chars().count()]));
                at = byte + w.len();
            }
        }
    }
    out
}

#[test]
fn everything_sent_to_the_phone_goes_through_the_outbound_gate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    let mut found = Vec::new();
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(f).unwrap();
        let hits = relay_writes(&text);
        match name.as_str() {
            "outbound.rs" => assert!(!hits.is_empty(), "the gate itself writes"),
            // 定义处：space.rs 里的 write_* 互相调用 write_object，write_object 调 put_document。
            "space.rs" | "relay.rs" => {
                for h in hits {
                    assert!(RELAY_INTERNAL.iter().any(|i| h.ends_with(i)), "{name}:{h}");
                }
            }
            _ => found.extend(hits.into_iter().map(|h| format!("{name}:{h}"))),
        }
    }
    assert!(found.is_empty(), "{found:#?}");
    // 阳性对照：换行、空白分开的调用也认得出，注释不算。
    assert_eq!(
        relay_writes("    store\n        .write_ack\n        (&ack)?;").len(),
        1
    );
    assert_eq!(relay_writes("    store . write_ack (&ack)?;").len(), 1);
    assert_eq!(relay_writes("    // store.write_ack(&ack)?;").len(), 0);
    assert_eq!(
        relay_writes("    SpaceStore::write_ack(&store, &ack)?;").len(),
        1
    );
    assert_eq!(
        relay_writes("    pub fn write_ack(&self, doc: &Value) {").len(),
        0
    );
    assert_eq!(
        relay_writes("    self.store.delete_project(&hash)?;").len(),
        1
    );
    assert_eq!(relay_writes("    client.delete_document(&k, r)?;").len(), 1);
}

/// 中继客户端与空间存储只在 atm-sync 里用：别的 crate 的源码出现它们即红（出口守卫只扫 atm-sync）。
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
