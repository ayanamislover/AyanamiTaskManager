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

// ---------- 守卫②：编号解析只有一个入口（评审第 3 轮；第 4 轮改为按词法单元识别） ----------
//
// 第 3 轮的版本按整行「包含片段」匹配：换个接收者名（`formatter.parse(class, input)`）、接收者与 `.parse(` 分行、
// `use … as …` 改名、经函数指针调用都认不出，白名单整行放行也让同一行的第二个调用混过去。这里先把生产代码切成
// 词法单元（去掉注释、字符串与字符字面量，跨行无关），再按标识符认：解析器的名字（`PARSERS`）任何出现都算
// 一次使用，不论接收者叫什么、实参是什么、分几行写，也不论是调用、路径、`use`（含 `as` 改名）还是函数指针。
//
// 为此解析器都用专有的名字：`ProjectKeys::parse` 改名为 `parse_key`（通用名 `parse` 和 `Timestamp::parse`、
// `str::parse` 这类撞名，按名字认不出）。定义解析器的文件里，名字以 `parse` 开头或含 `candidate` 的函数必须都在
// `PARSERS` 里（`every_parser_in_the_key_modules_is_guarded`），重新加一个叫 `parse` 的方法会先在那里变红。
//
// 每次使用记成「名字 + 去掉空白的实参」（`as` 改名记成「名字 as 别名」）。白名单按**完整的那一次使用**放行，
// 每条必须恰好命中一次：同一行多出的第二个调用、改了实参或改名的调用都会变红。

/// 自己判断键格式或解析编号的函数（`domain/src/keys.rs`、`domain/src/project_keys.rs` 定义的解析器，以及工具层
/// 曾经各写一份的格式判断）。生产代码里使用它们只能在 `service/src/keyring.rs`（编号查询的公共入口 `lookup`）
/// 与下面白名单的那一次使用；别处要判断编号，调用 `keyring::lookup` 或 `Service::task_key_kind`。
const PARSERS: &[&str] = &[
    "parse_task_key",
    "parse_record_key",
    "parse_blocker_key",
    "parse_review_request_key",
    "parse_review_submission_key",
    "parse_parts",
    "parse_key",
    "project_code_candidates",
    "legacy_code_candidate",
    "parse_record",
    "parse_synced",
    "full_id",
    "task_key_ok",
    "synced_task_key_ok",
    "command_safe_key",
    "public_key",
];

/// 定义这些解析器的文件（它们自己互相调用不算第二个入口）。
const PARSER_HOMES: &[&str] = &["domain/src/keys.rs", "domain/src/project_keys.rs"];

/// `(路径, 那一次使用, 理由)`，每条恰好命中一次。
const PARSER_ALLOWED: &[(&str, &str, &str)] = &[
    (
        "dispatch/src/launch.rs",
        "task_key_ok(key:&str)",
        "派单入口原写法校验的定义：从未同步的项目在入口报「任务键格式不合法」，必须与原来逐字节相同",
    ),
    (
        "dispatch/src/launch.rs",
        "command_safe_key(key:&str)",
        "命令行字符安全校验的定义（只看字符，不判断编号语义）",
    ),
    (
        "dispatch/src/launch.rs",
        "task_key_ok(key)",
        "claude_arguments：命令行参数的防御性校验，原写法照原来",
    ),
    (
        "dispatch/src/launch.rs",
        "command_safe_key(key)",
        "claude_arguments：规范编号的字符安全与长度上限",
    ),
    ("dispatch/src/dispatcher.rs", "task_key_ok", "导入"),
    ("dispatch/src/dispatcher.rs", "command_safe_key", "导入"),
    (
        "dispatch/src/dispatcher.rs",
        "task_key_ok(&input.key)",
        "派单入口：先按原写法校验，不满足时只有同步过的项目经 Service::task_key_kind（公共入口）放行",
    ),
    (
        "dispatch/src/dispatcher.rs",
        "command_safe_key(&input.key)",
        "同上：扩展准入前的字符安全校验",
    ),
    (
        "service/src/read/search.rs",
        "public_key(query:&str)",
        "精确读取的路由（原写法 → 精确读取哪个项目）：实体定位仍经 lookup；保持从未同步时「像编号就精确读」的旧行为",
    ),
    ("service/src/read/search.rs", "public_key(query)", "同上"),
    (
        "store/src/numbering.rs",
        "parse_key(class,canon)",
        "装配 ProjectKeys 的过程本身：把对照表里同步写入的规范编号（不是用户输入）换成现在的持有者；store 在 service 之下，调不到 keyring",
    ),
];

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Punct(char),
}

/// 生产代码的全文：`#[cfg(test)]` 的那一项换成空行（行号不变）。
fn production_text(text: &str) -> String {
    let keep: std::collections::BTreeSet<usize> = production_lines(text)
        .into_iter()
        .map(|(n, _, _)| n)
        .collect();
    text.lines()
        .enumerate()
        .map(|(i, l)| if keep.contains(&(i + 1)) { l } else { "" })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 切成 `(行号, 词法单元)`：去掉 `//`、`/* */`（可嵌套）注释；字符串（含 `b"…"`、`r#"…"#`）与字符字面量换成一个
/// `"` 标点；生命周期的 `'` 丢掉。
fn lex(src: &str) -> Vec<(usize, Tok)> {
    let b: Vec<char> = src.chars().collect();
    let at = |i: usize| b.get(i).copied().unwrap_or('\0');
    let (mut i, mut line, mut out) = (0usize, 1usize, Vec::new());
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '/' && at(i + 1) == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if b[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if let Some(end) = raw_string_end(&b, i) {
            line += b[i..end].iter().filter(|&&x| x == '\n').count();
            out.push((line, Tok::Punct('"')));
            i = end;
        } else if c == '"' || (c == 'b' && at(i + 1) == '"') {
            let start_line = line;
            i += if c == 'b' { 2 } else { 1 };
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                if at(i) == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i += 1;
            out.push((start_line, Tok::Punct('"')));
        } else if c == '\'' {
            if at(i + 1) == '\\' {
                i += 3;
                while i < b.len() && b[i] != '\'' {
                    i += 1;
                }
                i += 1;
                out.push((line, Tok::Punct('"')));
            } else if at(i + 2) == '\'' {
                i += 3;
                out.push((line, Tok::Punct('"')));
            } else {
                i += 1; // 生命周期
            }
        } else if c.is_alphanumeric() || c == '_' {
            let s = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            out.push((line, Tok::Ident(b[s..i].iter().collect())));
        } else {
            out.push((line, Tok::Punct(c)));
            i += 1;
        }
    }
    out
}

/// `r"…"`、`r#"…"#`、`br"…"` 从 `i` 开始时返回结尾之后的位置。
fn raw_string_end(b: &[char], i: usize) -> Option<usize> {
    let mut j = i;
    if b.get(j) == Some(&'b') {
        j += 1;
    }
    if b.get(j) != Some(&'r') {
        return None;
    }
    if i > 0 && (b[i - 1].is_alphanumeric() || b[i - 1] == '_') {
        return None;
    }
    j += 1;
    let mut hashes = 0;
    while b.get(j) == Some(&'#') {
        hashes += 1;
        j += 1;
    }
    if b.get(j) != Some(&'"') {
        return None;
    }
    j += 1;
    while j < b.len() {
        if b[j] == '"' && (1..=hashes).all(|k| b.get(j + k) == Some(&'#')) {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(b.len())
}

fn show(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => s.clone(),
        Tok::Punct(c) => c.to_string(),
    }
}

/// `toks[open]` 是 `(`：返回配对的 `)` 之后的位置。
fn call_end(toks: &[(usize, Tok)], open: usize) -> usize {
    let mut depth = 0i64;
    for (j, (_, t)) in toks.iter().enumerate().skip(open) {
        match t {
            Tok::Punct('(' | '[' | '{') => depth += 1,
            Tok::Punct(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
    }
    toks.len()
}

/// 生产代码里每一次使用解析器：`(行号, 名字 + 去掉空白的实参 / 名字 as 别名 / 名字)`。
fn parser_uses(src: &str) -> Vec<(usize, String)> {
    let toks = lex(&production_text(src));
    let punct = |k: usize, c: char| toks.get(k).is_some_and(|(_, t)| *t == Tok::Punct(c));
    let mut out = Vec::new();
    for i in 0..toks.len() {
        let (line, Tok::Ident(name)) = &toks[i] else {
            continue;
        };
        if !PARSERS.contains(&name.as_str()) {
            continue;
        }
        let end = if punct(i + 1, '(') {
            call_end(&toks, i + 1)
        } else {
            i + 1
        };
        let text = if toks
            .get(i + 1)
            .is_some_and(|(_, t)| *t == Tok::Ident("as".into()))
        {
            format!(
                "{name} as {}",
                toks.get(i + 2).map(|(_, t)| show(t)).unwrap_or_default()
            )
        } else {
            toks[i..end].iter().map(|(_, t)| show(t)).collect()
        };
        out.push((*line, text));
    }
    out
}

/// 按白名单逐次放行：返回 (没放行的使用, 每条白名单命中的次数)。
fn parser_violations(files: &[(String, String)]) -> (Vec<String>, Vec<usize>) {
    let mut found = Vec::new();
    let mut used = vec![0usize; PARSER_ALLOWED.len()];
    for (rel, text) in files {
        if rel == "service/src/keyring.rs" || PARSER_HOMES.contains(&rel.as_str()) {
            continue;
        }
        for (n, call) in parser_uses(text) {
            match PARSER_ALLOWED
                .iter()
                .position(|(p, allowed, _)| p == rel && *allowed == call)
            {
                Some(i) => used[i] += 1,
                None => found.push(format!("{rel}:{n}: {call}")),
            }
        }
    }
    (found, used)
}

#[test]
fn key_parsing_has_one_entry_point() {
    let root = workspace();
    let mut paths = Vec::new();
    for krate in fs::read_dir(&root).unwrap().flatten() {
        let name = krate.file_name();
        let name = name.to_string_lossy();
        if name == "target" || name == "sync-protocol" || name.starts_with('.') {
            continue;
        }
        rust_files(&krate.path().join("src"), &mut paths);
    }
    assert!(
        paths.len() > 100,
        "the scan found the sources ({})",
        paths.len()
    );
    let files: Vec<(String, String)> = paths
        .iter()
        .map(|f| {
            let rel = f
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (rel, fs::read_to_string(f).unwrap())
        })
        .collect();
    let (found, used) = parser_violations(&files);
    assert!(
        found.is_empty(),
        "parse keys through keyring::lookup / Service::task_key_kind, not here:\n{}",
        found.join("\n")
    );
    for ((p, call, why), n) in PARSER_ALLOWED.iter().zip(&used) {
        assert_eq!(
            *n, 1,
            "allow-list entry {p} / {call} ({why}) matched {n} times"
        );
    }
}

/// 阳性对照：独立写的真实调用形式（不从 `PARSERS` 拼）都认得出；注释、字符串、测试模块与撞名的 `parse` 不算。
#[test]
fn the_parser_guard_recognises_each_call() {
    let hits = |src: &str| {
        parser_uses(src)
            .into_iter()
            .map(|(_, t)| t)
            .collect::<Vec<_>>()
    };
    for (src, want) in [
        // 普通调用、带模块路径的调用。
        (
            "fn f() { let n = keys::parse_task_key(&code, &input); }",
            "parse_task_key(&code,&input)",
        ),
        // 变量接收者的方法调用（不叫 keys）、实参是变量。
        (
            "fn f() { let r = formatter.parse_key(class, input); }",
            "parse_key(class,input)",
        ),
        // 接收者、方法名、实参分几行写。
        (
            "fn f() {\n    let r = keys\n        .parse_key(\n            KeyClass::Task,\n            &text,\n        );\n}",
            "parse_key(KeyClass::Task,&text,)",
        ),
        // 完整路径形式（类型改了名也一样）。
        (
            "fn f() { PK::parse_key(&k, KeyClass::Task, s); }",
            "parse_key(&k,KeyClass::Task,s)",
        ),
        // 函数指针。
        ("fn f() { let g = ProjectKeys::parse_key; }", "parse_key"),
        (
            "fn f() { xs.iter().map(keys::project_code_candidates); }",
            "project_code_candidates",
        ),
        // `use … as …` 改名：导入那一处就红。
        (
            "use atm_domain::keys::parse_record_key as split;",
            "parse_record_key as split",
        ),
        // 模块改名后经路径调用。
        (
            "fn f() { k::parse_blocker_key(c, i); }",
            "parse_blocker_key(c,i)",
        ),
        // 方法形式的记录解析、实参是变量。
        (
            "fn f() { let x = pk.parse_record(text); }",
            "parse_record(text)",
        ),
    ] {
        assert_eq!(hits(src), vec![want.to_owned()], "{src}");
    }
    for fine in [
        "// keys::parse_task_key(code, k)\nfn f() {}",
        "/* formatter.parse_key(a, b) /* 嵌套 */ parse_task_key(a, b) */ fn f() {}",
        "fn f() { let s = \"parse_task_key(a, b)\"; let t = r#\"keys.parse_key(a, b)\"#; }",
        "fn f() { let n: i64 = s.parse().unwrap(); let m = s.parse::<u8>(); }",
        "fn f() { let u = Url::parse(s); let t = x.and_then(Timestamp::parse); let c = '\\''; }",
        "fn f() { let parse_task_keys = 1; let my_public_key = 2; }",
        "fn f<'a>(x: &'a str) -> &'a str { x }",
        "fn a() {}\n#[cfg(test)]\nmod t {\n    fn f() { parse_task_key(a, b); }\n}\n",
    ] {
        assert!(hits(fine).is_empty(), "{fine}: {:?}", hits(fine));
    }
    // 测试模块之后的生产代码照扫，行号按原文。
    assert_eq!(
        parser_uses(
            "#[cfg(test)]\nmod t {\n    fn x() {}\n}\nfn after() {\n    keys::parse_parts(c, k, t);\n}"
        ),
        vec![(6, "parse_parts(c,k,t)".to_owned())]
    );

    // 白名单按完整的那一次使用放行：同一行多出的第二个调用、实参不同的调用都不放行；
    // 同样的调用写两次，那一条命中两次（主用例要求恰好一次）。
    let rel = "dispatch/src/dispatcher.rs".to_owned();
    let entry = PARSER_ALLOWED
        .iter()
        .position(|(p, c, _)| *p == rel && *c == "task_key_ok(&input.key)")
        .unwrap();
    let one_line = "fn f() { if !task_key_ok(&input.key) && !task_key_ok(&input.other) {} }";
    let (found, used) = parser_violations(&[(rel.clone(), one_line.to_owned())]);
    assert_eq!(found, vec![format!("{rel}:1: task_key_ok(&input.other)")]);
    assert_eq!(used[entry], 1);
    let twice = "fn f() { if !task_key_ok(&input.key) || task_key_ok(&input.key) {} }";
    let (found, used) = parser_violations(&[(rel.clone(), twice.to_owned())]);
    assert!(found.is_empty());
    assert_eq!(used[entry], 2);
    // 同一个调用放在别的文件里不放行。
    let (found, _) = parser_violations(&[(
        "http/src/write.rs".to_owned(),
        "fn f() { task_key_ok(&input.key); }".to_owned(),
    )]);
    assert_eq!(found.len(), 1);
}

/// 定义解析器的文件里名字像解析器、却不解析输入的函数：`(名字, 理由)`。
const NOT_PARSERS: &[(&str, &str)] = &[(
    "candidates",
    "ProjectKeys::candidates：按已经算好的规范编号取歧义候选（map 查询），不读输入",
)];

/// 定义解析器的文件里，名字以 `parse` 开头或含 `candidate` 的函数都在 `PARSERS` 里（守卫②按名字认，名单漏一个
/// 就是漏一个入口），例外逐个写在 `NOT_PARSERS`。阳性对照：没登记的名字会被列出来。
#[test]
fn every_parser_in_the_key_modules_is_guarded() {
    fn unlisted(src: &str) -> Vec<String> {
        let toks = lex(src);
        toks.windows(2)
            .filter_map(|w| match (&w[0].1, &w[1].1) {
                (Tok::Ident(f), Tok::Ident(name)) if f == "fn" => Some(name.clone()),
                _ => None,
            })
            .filter(|n| n.starts_with("parse") || n.contains("candidate"))
            .filter(|n| !PARSERS.contains(&n.as_str()))
            .filter(|n| !NOT_PARSERS.iter().any(|(x, _)| x == n))
            .collect()
    }
    let root = workspace();
    let mut seen = 0;
    for home in PARSER_HOMES {
        let text = fs::read_to_string(root.join(home)).unwrap();
        let src = production_text(&text);
        seen += lex(&src)
            .windows(2)
            .filter(|w| matches!((&w[0].1, &w[1].1), (Tok::Ident(f), Tok::Ident(n)) if f == "fn" && PARSERS.contains(&n.as_str())))
            .count();
        assert_eq!(unlisted(&src), Vec::<String>::new(), "{home}");
    }
    assert!(
        seen >= 10,
        "the key modules define the listed parsers ({seen})"
    );
    assert_eq!(
        unlisted(
            "impl ProjectKeys { pub fn parse(&self, c: KeyClass, s: &str) {} fn split_candidates() {} }"
        ),
        vec!["parse".to_owned(), "split_candidates".to_owned()]
    );
}
