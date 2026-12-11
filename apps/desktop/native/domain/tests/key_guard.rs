//! 守卫①（WI-01，规格 §2.10、§6.7.4）：对外的编号一律由 `ProjectKeys` 决定。生产代码不许自己按 `-T-`、`-D-`
//! 这类分隔符拼或切编号（同步过的项目里有机器段、`~` 后缀与 `CODE~<ULID>`，手拼手切会错）。
//!
//! 扫工作区每个 crate 的 `src/**/*.rs`（`#[cfg(test)]` 之后的部分不算），白名单逐条写明理由。
//! `sync-protocol` 归 WI-06，它的键校验在那边改（规格 §2.11），这里不扫。

use std::fs;
use std::path::{Path, PathBuf};

/// 拼或切编号的写法：Rust 字符串里的 `"-T-"`、格式串里的 `-T-{`，SQL 里的 `'-T-'`（各类字母）。
fn violations(text: &str) -> Vec<(usize, String)> {
    const LETTERS: [&str; 6] = ["T", "D", "R", "B", "RR", "RS"];
    let mut out = Vec::new();
    // `#[cfg(test)]` 后面的那一项（测试模块或函数）按花括号配对整段跳过，后面的生产代码照扫。
    let (mut pending, mut depth) = (false, 0i64);
    for (i, line) in text.lines().enumerate() {
        let code = line.split("//").next().unwrap_or_default();
        if code.trim_start().starts_with("#[cfg(test)]") {
            pending = true;
            continue;
        }
        if pending || depth > 0 {
            let opens = code.matches('{').count() as i64;
            let closes = code.matches('}').count() as i64;
            if pending && opens > 0 {
                pending = false;
            }
            depth += opens - closes;
            continue;
        }
        let hit = LETTERS.iter().any(|l| {
            code.contains(&format!("\"-{l}-\""))
                || code.contains(&format!("-{l}-{{"))
                || code.contains(&format!("'-{l}-'"))
        });
        if hit {
            out.push((i + 1, line.trim().to_owned()));
        }
    }
    out
}

/// `(相对工作区根的路径, 理由)`。
const ALLOWED: &[(&str, &str)] = &[
    (
        "domain/src/keys.rs",
        "旧写法的格式化与解析本身（只在 ProjectKeys 里用）",
    ),
    (
        "dispatch/src/launch.rs",
        "派单键进命令行前的字符白名单校验，不解析编号",
    ),
    (
        "service/src/read/lists.rs",
        "跨项目 key 查询的旧规则兜底：本机没有这个代码的项目时照原来切（resolve_cross 优先）",
    ),
    (
        "store/src/package.rs",
        "CSV 导出：从未同步的项目逐字节保持原来的 SQL 拼法，同步过的由 ProjectKeys 覆盖",
    ),
    (
        "store/src/legacy.rs",
        "2.x 数据转换：转换来的项目从未同步，编号就是旧写法",
    ),
    ("store/src/legacy/jsonfiles.rs", "2.x 数据转换：同上"),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn production_code_never_splices_or_splits_keys_by_hand() {
    let root = workspace();
    let mut files = Vec::new();
    for krate in fs::read_dir(&root).unwrap().flatten() {
        let name = krate.file_name();
        let name = name.to_string_lossy();
        if name == "target" || name == "sync-protocol" || name.starts_with('.') {
            continue;
        }
        rust_files(&krate.path().join("src"), &mut files);
    }
    assert!(
        files.len() > 100,
        "the scan found the sources ({})",
        files.len()
    );
    let mut found = Vec::new();
    let mut allowed_seen = Vec::new();
    for f in &files {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let hits = violations(&fs::read_to_string(f).unwrap());
        if hits.is_empty() {
            continue;
        }
        if ALLOWED.iter().any(|(p, _)| *p == rel) {
            allowed_seen.push(rel);
            continue;
        }
        for (line, text) in hits {
            found.push(format!("{rel}:{line}: {text}"));
        }
    }
    assert!(
        found.is_empty(),
        "build keys through ProjectKeys (domain/src/project_keys.rs), not by hand:\n{}",
        found.join("\n")
    );
    // 白名单不留死条目：每一条都还真的有命中。
    for (p, why) in ALLOWED {
        assert!(
            allowed_seen.iter().any(|s| s == p),
            "stale allow-list entry {p} ({why})"
        );
    }
}

/// 阳性对照：每种写法都会被认出来；注释与测试模块里的不算。
#[test]
fn the_guard_recognises_each_form() {
    for bad in [
        r#"let (code, n) = key.rsplit_once("-T-")?;"#,
        r#"format!("{code}-D-{no:03}")"#,
        r#"format!("{}-RR-{:04}", code, no)"#,
        "SELECT p.code || '-B-' || printf('%04d', b.local_no)",
        r#"key.split_once("-RS-")"#,
    ] {
        assert_eq!(violations(bad).len(), 1, "{bad}");
    }
    for fine in [
        r#"// 例如 "ATM-T-0001" 按 "-T-" 切"#,
        "keys.task(no)",
        "let s = \"ATM-T-0001\";",
    ] {
        assert!(violations(fine).is_empty(), "{fine}");
    }
    assert!(violations("fn a() {}\n#[cfg(test)]\nmod t { const K: &str = \"-T-\"; }").is_empty());
    // 测试模块之后的生产代码照扫。
    assert_eq!(
        violations("#[cfg(test)]\nmod t {\n    fn x() {}\n}\nfn after(c: &str) -> String {\n    format!(\"{c}-T-{}\", 1)\n}")
            .len(),
        1
    );
}
