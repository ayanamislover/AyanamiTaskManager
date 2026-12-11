//! 守卫①（WI-01，规格 §2.10、§6.7.4）：对外的编号一律由 `ProjectKeys` 决定。生产代码不许自己按 `-T-`、`-D-`
//! 这类分隔符拼或切编号（同步过的项目里有机器段、`~` 后缀与 `CODE~<ULID>`，手拼手切会错）。
//!
//! 扫工作区每个 crate 的 `src/**/*.rs`（`#[cfg(test)]` 之后的部分不算），白名单逐条写明理由。
//! `sync-protocol` 归 WI-06，它的键校验在那边改（规格 §2.11），这里不扫。

use std::fs;
use std::path::{Path, PathBuf};

/// 生产代码的行：`(行号, 去掉 `//` 注释后的代码, 原行)`。`#[cfg(test)]` 后面的那一项（测试模块或函数）按花括号
/// 配对整段跳过，后面的生产代码照扫。
fn production_lines(text: &str) -> Vec<(usize, &str, &str)> {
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
        out.push((i + 1, code, line));
    }
    out
}

/// 拼或切编号的写法：Rust 字符串里的 `"-T-"`、格式串里的 `-T-{`，SQL 里的 `'-T-'`（各类字母）。
fn violations(text: &str) -> Vec<(usize, String)> {
    const LETTERS: [&str; 6] = ["T", "D", "R", "B", "RR", "RS"];
    production_lines(text)
        .into_iter()
        .filter(|(_, code, _)| {
            LETTERS.iter().any(|l| {
                code.contains(&format!("\"-{l}-\""))
                    || code.contains(&format!("-{l}-{{"))
                    || code.contains(&format!("'-{l}-'"))
            })
        })
        .map(|(n, _, line)| (n, line.trim().to_owned()))
        .collect()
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

// ---------- 守卫②：编号解析只有一个入口（评审第 3 轮） ----------

/// 自己判断键格式或解析编号的函数（`domain/src/keys.rs`、`domain/src/project_keys.rs` 定义的解析器，以及工具层
/// 曾经各写一份的格式判断）。生产代码里调用它们只能在 `service/src/keyring.rs`（编号查询的公共入口 `lookup`）
/// 与下面白名单的具体那一行；别处要判断编号，调用 `keyring::lookup` 或 `Service::task_key_kind`。
const PARSERS: &[&str] = &[
    "parse_task_key(",
    "parse_record_key(",
    "parse_blocker_key(",
    "parse_review_request_key(",
    "parse_review_submission_key(",
    "parse_parts(",
    "project_code_candidates(",
    ".parse_record(",
    "keys.parse(",
    ".parse(KeyClass",
    "parse_synced(",
    "task_key_ok(",
    "synced_task_key_ok(",
    "public_key(",
];

/// 定义这些解析器的文件（它们自己互相调用不算第二个入口）。
const PARSER_HOMES: &[&str] = &["domain/src/keys.rs", "domain/src/project_keys.rs"];

/// `(路径, 该行里的片段, 理由)`，每条恰好命中一行。
const PARSER_ALLOWED: &[(&str, &str, &str)] = &[
    (
        "dispatch/src/launch.rs",
        "pub fn task_key_ok(key: &str) -> bool {",
        "派单入口原写法校验的定义：从未同步的项目在入口报「任务键格式不合法」，必须与原来逐字节相同",
    ),
    (
        "dispatch/src/dispatcher.rs",
        "if !task_key_ok(&input.key)",
        "派单入口：先按原写法校验，不满足时只有同步过的项目经 Service::task_key_kind（公共入口）放行",
    ),
    (
        "dispatch/src/launch.rs",
        "if !task_key_ok(key) && !command_safe_key(key) {",
        "命令行参数的防御性校验：原写法或字符安全，不判断编号语义",
    ),
    (
        "service/src/read/search.rs",
        "fn public_key(query: &str) -> Option<(&'static str, String)> {",
        "精确读取的路由（原写法 → 精确读取哪个项目）：实体定位仍经 lookup；保持从未同步时「像编号就精确读」的旧行为",
    ),
    (
        "service/src/read/search.rs",
        "let legacy = public_key(query);",
        "同上",
    ),
];

#[test]
fn key_parsing_has_one_entry_point() {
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
    let mut found = Vec::new();
    let mut used = vec![0usize; PARSER_ALLOWED.len()];
    for f in &files {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "service/src/keyring.rs" || PARSER_HOMES.contains(&rel.as_str()) {
            continue;
        }
        let text = fs::read_to_string(f).unwrap();
        for (n, code, line) in production_lines(&text) {
            if !PARSERS.iter().any(|p| code.contains(p)) {
                continue;
            }
            match PARSER_ALLOWED
                .iter()
                .position(|(p, frag, _)| *p == rel && line.contains(frag))
            {
                Some(i) => used[i] += 1,
                None => found.push(format!("{rel}:{n}: {}", line.trim())),
            }
        }
    }
    assert!(
        found.is_empty(),
        "parse keys through keyring::lookup / Service::task_key_kind, not here:\n{}",
        found.join("\n")
    );
    for ((p, frag, why), n) in PARSER_ALLOWED.iter().zip(&used) {
        assert_eq!(
            *n, 1,
            "allow-list entry {p} / {frag} ({why}) matched {n} lines"
        );
    }
}

/// 阳性对照：每个解析器名的调用都认得出；注释与测试模块里的不算。
#[test]
fn the_parser_guard_recognises_each_call() {
    for p in PARSERS {
        let line = format!("    let x = foo{p}a, b);");
        let hits = production_lines(&line)
            .into_iter()
            .filter(|(_, code, _)| PARSERS.iter().any(|q| code.contains(q)))
            .count();
        assert_eq!(hits, 1, "{p}");
    }
    let text = "// keys::parse_task_key(code, k)\n#[cfg(test)]\nmod t {\n    fn f() { parse_task_key(a, b); }\n}\n";
    assert!(
        production_lines(text)
            .into_iter()
            .all(|(_, code, _)| !PARSERS.iter().any(|q| code.contains(q)))
    );
}
