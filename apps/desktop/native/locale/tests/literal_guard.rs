//! 原生侧的中文字面量守卫（ADR-018 第 5 节）。
//!
//! 扫的是直接把文字给人看的 crate：宿主、根启动器、安装器、CLI，以及 jobs 里的通知与更新提示。
//! 文字只许写在各 crate 的 `src/i18n.rs` 里（`atm_locale::Text` 成对给出中英文）。注释、`#[cfg(test)]` 模块不算。
//!
//! **刻意不扫**的 crate 写在 [`EXCLUDED`] 里并附理由：它们的中文是 Agent 路径的内容（MCP / Agent HTTP 拿到的字节），
//! 或是界面按错误码渲染时的中文原文。顺手「修掉」它们会改动 Agent 看到的内容。
//!
//! 迁移期（T-1235 之前）还没迁走的文件列在 `tests/literal-pending.txt`：清单里的文件可以有中文；
//! 清单里的文件已经干净、路径不存在、重复或没排序都报红；不在清单里的文件不许有中文。

use atm_locale::has_cjk;
use std::path::{Path, PathBuf};

/// 扫描面：`(crate 目录, 只扫这些文件；空 = 整个 src)`。
const SCANNED: &[(&str, &[&str])] = &[
    ("host", &[]),
    ("launcher", &[]),
    ("setup", &[]),
    ("cli", &[]),
    ("jobs", &["src/notify.rs", "src/update.rs"]),
];

/// 不扫的 crate 与理由（断言它们确实没进扫描面）。
const EXCLUDED: &[(&str, &str)] = &[
    ("domain", "DomainError 的中文 message 是 Agent 信封的内容"),
    (
        "service",
        "服务错误与 brief 的中文给 Agent；界面按错误码渲染",
    ),
    ("store", "存储层的诊断原文，界面放进「详情」区不翻译"),
    ("http", "Agent HTTP 与 MCP 工具表，字节不变"),
    ("ui-bridge", "界面信封里的 message 是中文原文，界面按码渲染"),
    ("dispatch", "派单历史的原文；界面按 errorCode 渲染"),
    ("sync", "手机端在范围外"),
];

fn native_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// 扫描面里的全部文件，相对 `apps/desktop/native`、用 `/` 分隔。`i18n.rs` 是文字的家，不扫。
fn scanned_files() -> Vec<(String, String)> {
    let root = native_root();
    let mut files = Vec::new();
    for (krate, only) in SCANNED {
        let mut paths = Vec::new();
        if only.is_empty() {
            rust_files(&root.join(krate).join("src"), &mut paths);
        } else {
            paths.extend(only.iter().map(|p| root.join(krate).join(p)));
        }
        for path in paths {
            if path.file_name().is_some_and(|n| n == "i18n.rs") {
                continue;
            }
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{rel}: {e}"));
            files.push((rel, text));
        }
    }
    files.sort();
    files
}

/// 源码里的字符串与字符字面量（不含注释与 `#[cfg(test)]` 模块），返回含中文的那些所在的行号。
fn cjk_literal_lines(source: &str) -> Vec<usize> {
    let b = source.as_bytes();
    let mut hits = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let mut depth = 0usize;
    // `#[cfg(test)] mod x {` 的大括号深度：在它里面的字面量不算。
    let mut test_mod: Option<usize> = None;
    let mut pending_test_attr = false;
    let bump =
        |slice: &[u8], line: &mut usize| *line += slice.iter().filter(|&&c| c == b'\n').count();
    while i < b.len() {
        let c = b[i];
        // 注释。
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            let end = b[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(b.len(), |p| i + p);
            i = end;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let mut nest = 1;
            let start = i;
            i += 2;
            while i < b.len() && nest > 0 {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    nest += 1;
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    nest -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            bump(&b[start..i], &mut line);
            continue;
        }
        // 原始字符串：r"…"、r#"…"#、br#"…"#。
        let raw_start = if c == b'r' && (b.get(i + 1) == Some(&b'"') || b.get(i + 1) == Some(&b'#'))
        {
            Some(i + 1)
        } else if c == b'b'
            && b.get(i + 1) == Some(&b'r')
            && matches!(b.get(i + 2), Some(b'"' | b'#'))
        {
            Some(i + 2)
        } else {
            None
        };
        let ident_before = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        if let (Some(mut j), false) = (raw_start, ident_before) {
            let mut hashes = 0;
            while b.get(j) == Some(&b'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) == Some(&b'"') {
                let body_start = j + 1;
                let mut k = body_start;
                let end = loop {
                    if k >= b.len() {
                        break b.len();
                    }
                    if b[k] == b'"'
                        && b[k + 1..]
                            .iter()
                            .take(hashes)
                            .filter(|&&h| h == b'#')
                            .count()
                            == hashes
                    {
                        break k;
                    }
                    k += 1;
                };
                if test_mod.is_none() && has_cjk(&b[body_start..end]) {
                    hits.push(line);
                }
                bump(&b[i..end.min(b.len())], &mut line);
                i = (end + 1 + hashes).min(b.len());
                continue;
            }
        }
        // 普通字符串与字节字符串。
        if c == b'"' {
            let start = i + 1;
            let mut k = start;
            while k < b.len() && b[k] != b'"' {
                k += if b[k] == b'\\' { 2 } else { 1 };
            }
            let end = k.min(b.len());
            if test_mod.is_none() && has_cjk(&b[start..end]) {
                hits.push(line);
            }
            bump(&b[start..end], &mut line);
            i = end + 1;
            continue;
        }
        // 字符字面量与生命周期：`'\n'`、`'中'` 是字符；`'a` 后面没有紧跟的 `'` 是生命周期。
        if c == b'\'' {
            if b.get(i + 1) == Some(&b'\\') {
                let end = b[i + 2..]
                    .iter()
                    .position(|&c| c == b'\'')
                    .map_or(b.len(), |p| i + 2 + p);
                i = end + 1;
                continue;
            }
            let ch_len = std::str::from_utf8(&b[i + 1..])
                .ok()
                .and_then(|s| s.chars().next())
                .map_or(1, char::len_utf8);
            if b.get(i + 1 + ch_len) == Some(&b'\'') {
                if test_mod.is_none() && has_cjk(&b[i + 1..i + 1 + ch_len]) {
                    hits.push(line);
                }
                i += ch_len + 2;
                continue;
            }
            i += 1;
            continue;
        }
        if source[i..].starts_with("#[cfg(test)]") {
            pending_test_attr = true;
            i += "#[cfg(test)]".len();
            continue;
        }
        match c {
            b'\n' => line += 1,
            b'{' => {
                depth += 1;
                if pending_test_attr && test_mod.is_none() {
                    test_mod = Some(depth);
                }
                pending_test_attr = false;
            }
            b'}' => {
                if test_mod == Some(depth) {
                    test_mod = None;
                }
                depth = depth.saturating_sub(1);
            }
            b';' => pending_test_attr = false,
            _ => {}
        }
        i += 1;
    }
    hits
}

fn pending_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/literal-pending.txt")
}

fn read_pending() -> Vec<String> {
    std::fs::read_to_string(pending_path())
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// 守卫的判定：返回所有问题（空 = 通过）。
fn audit(files: &[(String, String)], pending: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut sorted = pending.to_vec();
    sorted.sort();
    sorted.dedup();
    if sorted.len() != pending.len() {
        problems.push("literal-pending.txt has duplicates".to_owned());
    }
    if sorted != pending {
        problems.push("literal-pending.txt is not sorted".to_owned());
    }
    for entry in pending {
        match files.iter().find(|(rel, _)| rel == entry) {
            None => problems.push(format!("{entry}: listed as pending but not a scanned file")),
            Some((_, text)) if cjk_literal_lines(text).is_empty() => problems.push(format!(
                "{entry}: already clean, remove it from literal-pending.txt"
            )),
            Some(_) => {}
        }
    }
    for (rel, text) in files {
        if pending.contains(rel) {
            continue;
        }
        for line in cjk_literal_lines(text) {
            problems.push(format!("{rel}:{line}: Chinese literal outside i18n.rs"));
        }
    }
    problems
}

/// 扫描面自检：文件够多、点名的文件都在。扫描根被改错或移走时报红（不然永远是绿的）。
fn surface_problems(files: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    if files.len() <= 40 {
        problems.push(format!("only {} files scanned", files.len()));
    }
    for named in [
        "host/src/tray.rs",
        "host/src/main.rs",
        "launcher/src/main.rs",
        "setup/src/main.rs",
        "cli/src/main.rs",
        "jobs/src/notify.rs",
    ] {
        if !files.iter().any(|(rel, _)| rel == named) {
            problems.push(format!("{named} is not scanned"));
        }
    }
    problems
}

#[test]
fn native_user_facing_crates_keep_their_text_in_i18n_rs() {
    let files = scanned_files();
    assert_eq!(surface_problems(&files), Vec::<String>::new());
    let problems = audit(&files, &read_pending());
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn agent_facing_crates_are_excluded_on_purpose() {
    let scanned: Vec<&str> = SCANNED.iter().map(|(k, _)| *k).collect();
    for (krate, why) in EXCLUDED {
        assert!(
            !scanned.contains(krate),
            "{krate} must not be scanned: {why}"
        );
        assert!(
            native_root().join(krate).join("src").is_dir(),
            "{krate} moved? update EXCLUDED"
        );
    }
}

/// 阳性对照：把真实文件改回违规写法必须变红；注释、测试模块里的中文不报。
#[test]
fn the_guard_turns_red_on_real_regressions() {
    let files = scanned_files();
    let pending = read_pending();
    let (rel, text) = files
        .iter()
        .find(|(rel, text)| !pending.contains(rel) && text.contains("fn "))
        .expect("at least one clean scanned file");
    let with = |extra: &str| {
        let mut changed = files.clone();
        let entry = changed.iter_mut().find(|(r, _)| r == rel).unwrap();
        entry.1 = format!("{text}\n{extra}\n");
        audit(&changed, &pending)
    };
    assert!(
        !with("fn regression() -> &'static str { \"中文\" }").is_empty(),
        "plain string"
    );
    assert!(
        !with("fn regression() -> &'static str { r#\"中文\"# }").is_empty(),
        "raw string"
    );
    assert!(
        !with("fn regression() -> char { '中' }").is_empty(),
        "char literal"
    );
    assert!(
        !with("const X: &str = \"a（b\";").is_empty(),
        "fullwidth punctuation"
    );
    assert!(
        with("// 中文注释\n/* 中文 /* 嵌套 */ 注释 */\n/// 文档").is_empty(),
        "comments"
    );
    assert!(
        with("#[cfg(test)]\nmod t {\n    fn f() -> &'static str { \"中文\" }\n}\nfn after() {}")
            .is_empty(),
        "test module"
    );
    assert!(
        !with("#[cfg(test)]\nmod t {\n    fn f() {}\n}\nfn after() -> &'static str { \"中文\" }")
            .is_empty(),
        "code after a test module is scanned again"
    );
    assert!(
        with("fn f<'a>(x: &'a str) -> &'a str { x }").is_empty(),
        "lifetimes"
    );
}

#[test]
fn the_pending_list_rejects_bad_entries() {
    let files = scanned_files();
    let pending = read_pending();
    let clean = files
        .iter()
        .find(|(rel, _)| !pending.contains(rel))
        .map(|(rel, _)| rel.clone())
        .expect("a clean file");
    let mut with_clean = pending.clone();
    with_clean.push(clean);
    with_clean.sort();
    assert!(
        !audit(&files, &with_clean).is_empty(),
        "a clean file in the list"
    );
    let mut missing = pending.clone();
    missing.push("host/src/nope.rs".into());
    missing.sort();
    assert!(
        !audit(&files, &missing).is_empty(),
        "a path that does not exist"
    );
    if let Some(first) = pending.first() {
        let mut duplicated = pending.clone();
        duplicated.insert(0, first.clone());
        assert!(!audit(&files, &duplicated).is_empty(), "a duplicate");
    }
    if pending.len() > 1 {
        let mut unsorted = pending.clone();
        unsorted.reverse();
        assert!(!audit(&files, &unsorted).is_empty(), "unsorted");
    }
    // 移除扫描根（评审 r1）：空扫描面与缺了点名文件的扫描面都由生产用例用的同一个自检报出来。
    assert!(!surface_problems(&[]).is_empty(), "an empty surface");
    let without_tray: Vec<_> = files
        .iter()
        .filter(|(rel, _)| rel != "host/src/tray.rs")
        .cloned()
        .collect();
    assert_eq!(
        surface_problems(&without_tray),
        ["host/src/tray.rs is not scanned"]
    );
}

/// 各 crate 的 `i18n.rs` 里每个带参数的 `pub fn` 都在它自己的测试 `samples()` 里出现（ADR-018 第 5 节）：
/// 两种语言下都渲染过一遍，英文不混中文、中文不为空由那个测试断言。
fn functions_missing_from_samples(source: &str) -> Vec<String> {
    let Some(at) = source.find("fn samples(") else {
        return vec!["<no samples()>".into()];
    };
    let samples = &source[at..];
    let public = &source[..at];
    public
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("pub fn "))
        .filter_map(|rest| rest.split('(').next())
        .map(str::trim)
        .filter(|name| !samples.contains(&format!("{name}(")))
        .map(String::from)
        .collect()
}

#[test]
fn every_i18n_function_is_rendered_by_its_samples() {
    let root = native_root();
    let mut checked = 0;
    for (krate, _) in SCANNED {
        let path = root.join(krate).join("src").join("i18n.rs");
        let Ok(source) = std::fs::read_to_string(&path) else {
            continue;
        };
        checked += 1;
        assert_eq!(
            functions_missing_from_samples(&source),
            Vec::<String>::new(),
            "{krate}/src/i18n.rs"
        );
    }
    assert!(checked >= 1, "no i18n.rs found under the scanned crates");
    // 阳性对照：漏了一个函数、整个没有 samples() 都报出来。
    let source = "pub fn a(x: u8) -> String { x.to_string() }\npub fn b() -> String { String::new() }\n#[cfg(test)]\nmod tests {\n    fn samples() { a(1); }\n}\n";
    assert_eq!(functions_missing_from_samples(source), ["b"]);
    assert_eq!(
        functions_missing_from_samples("pub fn a() {}"),
        ["<no samples()>"]
    );
}
