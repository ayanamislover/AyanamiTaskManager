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

/// `(相对工作区根的路径, 该行里的片段, 理由)`：按**具体那一行**放行，同一个文件里新加的手拼手切照样变红
/// （评审第 1 轮 P2-02）。每一条都必须还真的命中。
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "domain/src/keys.rs",
        r#"format!("{project_code}-T-{local_no:04}")"#,
        "旧写法的格式化本身（只在 ProjectKeys 里用）",
    ),
    (
        "domain/src/keys.rs",
        r#"format!("{project_code}-B-{local_no:04}")"#,
        "同上",
    ),
    (
        "domain/src/keys.rs",
        r#"format!("{project_code}-RR-{local_no:04}")"#,
        "同上",
    ),
    (
        "domain/src/keys.rs",
        r#"format!("{project_code}-RS-{local_no:04}")"#,
        "同上",
    ),
    (
        "cli/src/main.rs",
        r#"upper.rfind("-T-")"#,
        "CLI 本地按原规则拆项目代码；同步写法留给 WI-13（TODO(WI-13)）",
    ),
    (
        "dispatch/src/launch.rs",
        r#"key.split_once("-T-")"#,
        "派单键进命令行前的字符白名单（原写法），不解析编号",
    ),
    (
        "dispatch/src/launch.rs",
        r#"body.split_once("-T-")"#,
        "派单键进命令行前的字符白名单（同步写法），不解析编号",
    ),
    (
        "service/src/read/lists.rs",
        r#"k.rsplit_once("-T-")"#,
        "跨项目 key 查询的旧规则兜底：本机没有这个代码的项目时照原来切（resolve_cross 优先）",
    ),
    (
        "store/src/package.rs",
        "\"SELECT p.code, p.code || '-T-'",
        "CSV 导出：从未同步的项目逐字节保持原来的 SQL 拼法，同步过的由 ProjectKeys 覆盖",
    ),
    (
        "store/src/package.rs",
        "ELSE p.code || '-T-'",
        "同上（父任务列）",
    ),
    (
        "store/src/legacy.rs",
        "promoted_work_item_key = p.code || '-T-'",
        "2.x 数据转换：转换来的项目从未同步，编号就是旧写法",
    ),
    ("store/src/legacy.rs", "meta.project_code || '-T-'", "同上"),
    (
        "store/src/legacy/jsonfiles.rs",
        "dispatch_runs.task_key = p.code || '-T-'",
        "同上",
    ),
    (
        "store/src/legacy/jsonfiles.rs",
        "d.task_key = p.code || '-T-'",
        "同上",
    ),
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
    let mut used = vec![0usize; ALLOWED.len()];
    for f in &files {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        for (line, text) in violations(&fs::read_to_string(f).unwrap()) {
            match ALLOWED
                .iter()
                .position(|(p, frag, _)| *p == rel && text.contains(frag))
            {
                Some(i) => used[i] += 1,
                None => found.push(format!("{rel}:{line}: {text}")),
            }
        }
    }
    assert!(
        found.is_empty(),
        "build keys through ProjectKeys (domain/src/project_keys.rs), not by hand:\n{}",
        found.join("\n")
    );
    // 白名单不留死条目、也不一条放行多行：每一条恰好命中一行。
    for ((p, frag, why), n) in ALLOWED.iter().zip(&used) {
        assert_eq!(
            *n, 1,
            "allow-list entry {p} / {frag} ({why}) matched {n} lines"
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
