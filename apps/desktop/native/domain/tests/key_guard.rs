//! 守卫①（WI-01，规格 §2.10、§6.7.4）：对外的编号一律由 `ProjectKeys` 决定。生产代码不许自己按 `-T-`、`-D-`
//! 这类分隔符拼或切编号（同步过的项目里有机器段、`~` 后缀与 `CODE~<ULID>`，手拼手切会错）。
//! 守卫②：编号解析只有一个入口（`service/src/keyring.rs::lookup`）。
//!
//! 扫工作区每个 crate 的 `src/**/*.rs`，白名单逐次写明理由。`sync-protocol` 归 WI-06，它的键校验在那边改
//! （规格 §2.11），这里不扫。
//!
//! 两个守卫共用同一套字符分类（[`classify`]：代码、注释、字符串、字符字面量）。`#[cfg(test)]` 的那一项按
//! **代码里的真实括号**整段排除（评审第 5 轮 P2-01）：注释、字符串、字符字面量里不配对的括号不会让排除
//! 越过测试项、吞掉后面的生产代码。

use std::fs;
use std::path::{Path, PathBuf};

// ---------- 公共：字符分类与测试项排除 ----------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Code,
    Comment,
    Str,
    Char,
}

/// 每个字符属于代码、注释（`//`、可嵌套的 `/* */`）、字符串（含引号与前缀，`b"…"`、`r#"…"#`）还是字符字面量。
/// 生命周期的 `'` 算代码。
fn classify(b: &[char]) -> Vec<Kind> {
    let at = |i: usize| b.get(i).copied().unwrap_or('\0');
    let mut kinds = vec![Kind::Code; b.len()];
    let mut i = 0usize;
    while i < b.len() {
        let (c, start) = (b[i], i);
        let kind = if c == '/' && at(i + 1) == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            Kind::Comment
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
                    i += 1;
                }
            }
            Kind::Comment
        } else if let Some(end) = raw_string_end(b, i) {
            i = end;
            Kind::Str
        } else if c == '"' || (c == 'b' && at(i + 1) == '"') {
            i += if c == 'b' { 2 } else { 1 };
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            Kind::Str
        } else if c == '\'' && at(i + 1) == '\\' {
            i += 3;
            while i < b.len() && b[i] != '\'' {
                i += 1;
            }
            i += 1;
            Kind::Char
        } else if c == '\'' && at(i + 2) == '\'' {
            i += 3;
            Kind::Char
        } else if c.is_alphanumeric() || c == '_' {
            // 整个标识符按代码跳过，`r`、`b` 开头的标识符不会被当成字符串前缀。
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            continue;
        } else {
            i += 1;
            continue;
        };
        let end = i.min(b.len());
        kinds[start..end].fill(kind);
    }
    kinds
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

/// 只留代码的骨架：注释、字符串、字符字面量换成空格（换行保留）。
fn skeleton(b: &[char], kinds: &[Kind]) -> Vec<char> {
    b.iter()
        .zip(kinds)
        .map(|(&c, &k)| if k == Kind::Code || c == '\n' { c } else { ' ' })
        .collect()
}

/// `#[cfg(test)]` 的那一项占的字符：从属性起，到骨架里第一个顶层 `;`（`#[cfg(test)] use …;`），或第一个 `{`
/// 配对的 `}`（模块、函数）。括号只数骨架里的，注释、字符串、字符字面量里的不算。
fn test_items(b: &[char], kinds: &[Kind]) -> Vec<bool> {
    const ATTR: &str = "#[cfg(test)]";
    let attr: Vec<char> = ATTR.chars().collect();
    let sk = skeleton(b, kinds);
    let mut out = vec![false; b.len()];
    let mut i = 0usize;
    while i + attr.len() <= sk.len() {
        if sk[i..i + attr.len()] != attr[..] {
            i += 1;
            continue;
        }
        let (mut j, mut nest, mut end) = (i + attr.len(), 0i64, sk.len());
        while j < sk.len() {
            match sk[j] {
                '(' | '[' => nest += 1,
                ')' | ']' => nest -= 1,
                ';' if nest == 0 => {
                    end = j + 1;
                    break;
                }
                '{' if nest == 0 => {
                    let mut depth = 0i64;
                    while j < sk.len() {
                        match sk[j] {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    end = (j + 1).min(sk.len());
                    break;
                }
                _ => {}
            }
            j += 1;
        }
        out[i..end].fill(true);
        i = end;
    }
    out
}

/// 生产代码的全文：`#[cfg(test)]` 的那一项换成空白（换行保留，行号与列不变）。
fn production_text(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let kinds = classify(&b);
    let excluded = test_items(&b, &kinds);
    b.iter()
        .zip(&excluded)
        .map(|(&c, &x)| if x && c != '\n' { ' ' } else { c })
        .collect()
}

fn line_of(b: &[char], pos: usize) -> usize {
    b[..pos].iter().filter(|&&c| c == '\n').count() + 1
}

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

/// 工作区里要扫的生产源文件：`(相对工作区根的路径, 全文)`。
fn sources() -> Vec<(String, String)> {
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
    paths
        .iter()
        .map(|f| {
            let rel = f
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (rel, fs::read_to_string(f).unwrap())
        })
        .collect()
}

/// 按白名单逐次放行：`uses` 是每个文件的每一次使用 `(行号, 签名)`；返回 (没放行的, 每条白名单命中的次数)。
fn allow_each(
    files: &[(String, String)],
    allowed: &[(&str, &str, &str)],
    skip: impl Fn(&str) -> bool,
    uses: impl Fn(&str) -> Vec<(usize, String)>,
) -> (Vec<String>, Vec<usize>) {
    let mut found = Vec::new();
    let mut used = vec![0usize; allowed.len()];
    for (rel, text) in files {
        if skip(rel) {
            continue;
        }
        for (n, sig) in uses(text) {
            match allowed.iter().position(|(p, ok, _)| p == rel && *ok == sig) {
                Some(i) => used[i] += 1,
                None => found.push(format!("{rel}:{n}: {sig}")),
            }
        }
    }
    (found, used)
}

// ---------- 守卫①：不手拼手切编号（第 5 轮改为逐次绑定） ----------
//
// 每个字符串字面量单独看：内容恰好是分隔符（`"-T-"`，用来 split / find / replace / 拼接）或格式串里有
// `-T-{`，记一次，签名是**包住它的那个调用**（`名字(实参)`，代码部分去掉空白，字符串原样），没有包住它的调用时
// 是字面量本身；字符串里每一处 SQL 的 `'-T-'` 各记一次，签名是它所在的那一行（去掉首尾空白）。白名单按签名
// 逐次放行，每条恰好命中一次：保留原来允许的表达式、同一行再加一处手工处理（例如在后面接
// `.replace("-T-", "-B-")`），多出的那一处单独变红。

const LETTERS: [&str; 6] = ["T", "D", "R", "B", "RR", "RS"];

/// 包住 `[s, e)` 这个字面量的调用：往回找到没配对的 `(`，取它前面的名字（可带 `!`），到配对的 `)`。
fn enclosing_call(b: &[char], kinds: &[Kind], s: usize) -> Option<String> {
    let code = |j: usize| kinds[j] == Kind::Code;
    let mut depth = 0i64;
    let mut open = None;
    for j in (0..s).rev() {
        if !code(j) {
            continue;
        }
        match b[j] {
            ')' | ']' => depth += 1,
            '(' | '[' if depth > 0 => depth -= 1,
            '(' => {
                open = Some(j);
                break;
            }
            '[' | '{' | '}' | ';' => return None,
            _ => {}
        }
    }
    let open = open?;
    let mut k = open;
    while k > 0 && b[k - 1].is_whitespace() {
        k -= 1;
    }
    if k > 0 && b[k - 1] == '!' {
        k -= 1;
    }
    while k > 0 && (b[k - 1].is_alphanumeric() || b[k - 1] == '_') {
        k -= 1;
    }
    let mut depth = 0i64;
    let mut close = b.len() - 1;
    for (j, &c) in b.iter().enumerate().skip(open) {
        if !code(j) {
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    close = j;
                    break;
                }
            }
            _ => {}
        }
    }
    Some(
        (k..=close)
            .filter(|&j| !(code(j) && b[j].is_whitespace()))
            .map(|j| b[j])
            .collect(),
    )
}

/// 字符串字面量去掉前缀与定界符后的内容：`"x"`、`b"x"`、`r"x"`、`br"x"`、`r#"x"#` 都是 `x`。
fn literal_content(lit: &str) -> &str {
    let body = lit.strip_prefix('b').unwrap_or(lit);
    let Some(raw) = body.strip_prefix('r') else {
        return body
            .strip_prefix('"')
            .and_then(|x| x.strip_suffix('"'))
            .unwrap_or(body);
    };
    let hashes = raw.len() - raw.trim_start_matches('#').len();
    let fence = "#".repeat(hashes);
    raw[hashes..]
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix(&format!("\"{fence}")))
        .unwrap_or(raw)
}

/// 生产代码里每一次手拼手切：`(行号, 签名)`。
fn splices(text: &str) -> Vec<(usize, String)> {
    let b: Vec<char> = production_text(text).chars().collect();
    let kinds = classify(&b);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if kinds[i] != Kind::Str {
            i += 1;
            continue;
        }
        let s = i;
        while i < b.len() && kinds[i] == Kind::Str {
            i += 1;
        }
        let lit: String = b[s..i].iter().collect();
        // 判断看去掉定界符后的内容（`"…"`、`b"…"`、`r"…"`、`r#"…"#`），签名照旧用源码（评审第 6 轮 P2-01）。
        let content = literal_content(&lit);
        let whole = LETTERS
            .iter()
            .any(|l| content == format!("-{l}-") || content.contains(&format!("-{l}-{{")));
        if whole {
            let sig = enclosing_call(&b, &kinds, s).unwrap_or_else(|| lit.clone());
            out.push((line_of(&b, s), sig));
        }
        for l in LETTERS {
            let needle: Vec<char> = format!("'-{l}-'").chars().collect();
            for p in s..i.saturating_sub(needle.len() - 1) {
                if b[p..p + needle.len()] == needle[..] {
                    let n = line_of(&b, p);
                    out.push((n, lines[n - 1].trim().to_owned()));
                }
            }
        }
    }
    out
}

/// `(路径, 那一次的签名, 理由)`：每条恰好命中一次（评审第 1 轮 P2-02 起按具体那一处放行；第 5 轮起按签名逐次）。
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
        r#"rfind("-T-")"#,
        "CLI 本地按原规则拆项目代码；同步写法留给 WI-13（TODO(WI-13)）",
    ),
    (
        "dispatch/src/launch.rs",
        r#"split_once("-T-")"#,
        "派单键进命令行前的字符白名单（原写法），不解析编号",
    ),
    (
        "store/src/package.rs",
        "\"SELECT p.code, p.code || '-T-' || printf('%04d', i.local_no),",
        "CSV 导出：从未同步的项目逐字节保持原来的 SQL 拼法，同步过的由 ProjectKeys 覆盖",
    ),
    (
        "store/src/package.rs",
        "CASE WHEN parent.local_no IS NULL THEN '' ELSE p.code || '-T-' || printf('%04d', parent.local_no) END,",
        "同上（父任务列）",
    ),
    (
        "store/src/legacy.rs",
        "AND quick_tasks.promoted_work_item_key = p.code || '-T-' || printf('%04d', w.local_no))",
        "2.x 数据转换：转换来的项目从未同步，编号就是旧写法",
    ),
    (
        "store/src/legacy.rs",
        "(SELECT meta.project_code || '-T-' || printf('%04d', w.local_no) FROM p.project_meta meta WHERE meta.singleton = 1)",
        "同上",
    ),
    (
        "store/src/legacy/jsonfiles.rs",
        "AND dispatch_runs.task_key = p.code || '-T-' || printf('%04d', w.local_no))\",",
        "同上",
    ),
    (
        "store/src/legacy/jsonfiles.rs",
        "AND d.task_key = p.code || '-T-' || printf('%04d', w.local_no))",
        "同上",
    ),
];

fn splice_violations(files: &[(String, String)]) -> (Vec<String>, Vec<usize>) {
    allow_each(files, ALLOWED, |_| false, splices)
}

#[test]
fn production_code_never_splices_or_splits_keys_by_hand() {
    let (found, used) = splice_violations(&sources());
    assert!(
        found.is_empty(),
        "build keys through ProjectKeys (domain/src/project_keys.rs), not by hand:\n{}",
        found.join("\n")
    );
    for ((p, sig, why), n) in ALLOWED.iter().zip(&used) {
        assert_eq!(
            *n, 1,
            "allow-list entry {p} / {sig} ({why}) matched {n} times"
        );
    }
}

/// 阳性对照：独立写的各种拼法、切法都认得出；注释、测试项与完整示例编号不算。
#[test]
fn the_guard_recognises_each_form() {
    let sigs = |src: &str| splices(src).into_iter().map(|(_, s)| s).collect::<Vec<_>>();
    for (src, want) in [
        (
            r#"fn f() { let (code, n) = key.rsplit_once("-T-")?; }"#,
            vec![r#"rsplit_once("-T-")"#],
        ),
        (
            r#"fn f() { format!("{code}-D-{no:03}") }"#,
            vec![r#"format!("{code}-D-{no:03}")"#],
        ),
        (
            "fn f() {\n    format!(\n        \"{}-RR-{:04}\",\n        code, no\n    )\n}",
            vec![r#"format!("{}-RR-{:04}",code,no)"#],
        ),
        (
            "fn f() { c.query_row(\"SELECT p.code || '-B-' || printf('%04d', b.local_no) FROM b\", [], g) }",
            vec![
                "fn f() { c.query_row(\"SELECT p.code || '-B-' || printf('%04d', b.local_no) FROM b\", [], g) }",
            ],
        ),
        (
            r#"fn f() { key.split_once("-RS-") }"#,
            vec![r#"split_once("-RS-")"#],
        ),
        (r#"const SEP: &str = "-T-";"#, vec![r#""-T-""#]),
        // 第 6 轮 P2-01：原始字符串、字节串的分隔符同样认得出，签名保留源码原样。
        (
            r#"fn f(key: &str) -> Option<(&str, &str)> { key.rsplit_once(r"-T-") }"#,
            vec![r#"rsplit_once(r"-T-")"#],
        ),
        (
            r###"fn f(key: &str) -> Option<(&str, &str)> { key.rsplit_once(r#"-D-"#) }"###,
            vec![r###"rsplit_once(r#"-D-"#)"###],
        ),
        (
            r#"fn f(k: &[u8]) { k.split(b"-RR-") }"#,
            vec![r#"split(b"-RR-")"#],
        ),
        (
            r###"fn f(c: &str) -> String { format!(r#"{c}-T-{}"#, 1) }"###,
            vec![r###"format!(r#"{c}-T-{}"#,1)"###],
        ),
        // 评审第 5 轮 P2-02 的反例：保留允许的表达式，同一行再接一处手工改写。
        (
            r#"fn f() { format!("{project_code}-T-{local_no:04}").replace("-T-", "-B-") }"#,
            vec![
                r#"format!("{project_code}-T-{local_no:04}")"#,
                r#"replace("-T-","-B-")"#,
                r#"replace("-T-","-B-")"#,
            ],
        ),
    ] {
        assert_eq!(sigs(src), want, "{src}");
    }
    for fine in [
        r#"// 例如 "ATM-T-0001" 按 "-T-" 切"#,
        "keys.task(no)",
        "let s = \"ATM-T-0001\";",
        "fn a() {}\n#[cfg(test)]\nmod t { const K: &str = \"-T-\"; }",
        "#[cfg(test)]\nuse x::y;\n#[cfg(test)]\nfn t() { let _ = \"-T-\"; }",
    ] {
        assert!(sigs(fine).is_empty(), "{fine}: {:?}", sigs(fine));
    }
    // 第 5 轮 P2-01：测试项里的注释、字符串、原始字符串、字符字面量含不配对的括号，后面的生产代码照扫。
    for opener in [
        "const OPEN: &str = \"{\";",
        "const OPEN: &str = r#\"{\"#;",
        "// {",
        "/* { */",
        "const OPEN: char = '{';",
        "const CLOSE: &str = \"}}\";",
    ] {
        let src = format!(
            "#[cfg(test)]\nmod tests {{\n    {opener}\n}}\n\nfn later(c: &str) -> String {{\n    format!(\"{{c}}-T-{{}}\", 1)\n}}"
        );
        assert_eq!(
            splices(&src),
            vec![(7, r#"format!("{c}-T-{}",1)"#.to_owned())],
            "{opener}"
        );
    }

    // 白名单按签名逐次放行：允许的那一处照放，同一行多出的手工处理单独列出。
    let rel = "domain/src/keys.rs".to_owned();
    let src = r#"pub fn task_key(project_code: &str, local_no: i64) -> String {
    format!("{project_code}-T-{local_no:04}").replace("-T-", "-B-")
}"#;
    let (found, used) = splice_violations(&[(rel.clone(), src.to_owned())]);
    assert_eq!(
        found,
        vec![
            format!(r#"{rel}:2: replace("-T-","-B-")"#),
            format!(r#"{rel}:2: replace("-T-","-B-")"#),
        ]
    );
    assert_eq!(used[0], 1);
    // SQL 按所在的那一行逐处计数：允许的那一行再抄一遍，那一条命中两次；同一行里多拼一处，行变了就不放行。
    let rel = "store/src/package.rs".to_owned();
    let entry = ALLOWED
        .iter()
        .position(|(p, s, _)| *p == rel && s.starts_with("CASE WHEN"))
        .unwrap();
    let allowed_line = ALLOWED[entry].1;
    let twice = format!("fn f() {{ q(\"x\n    {allowed_line}\n    {allowed_line}\n\") }}");
    let (found, used) = splice_violations(&[(rel.clone(), twice)]);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(used[entry], 2);
    let extra = format!("fn f() {{ q(\"x\n    {allowed_line} p.code || '-D-' ||\n\") }}");
    let (found, used) = splice_violations(&[(rel.clone(), extra)]);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(used[entry], 0);
}

// ---------- 守卫②：编号解析只有一个入口（评审第 3 轮；第 4 轮改为按词法单元识别） ----------
//
// 先把生产代码切成词法单元（去掉注释、字符串与字符字面量，跨行无关），再按标识符认：解析器的名字（`PARSERS`）
// 任何出现都算一次使用，不论接收者叫什么、实参是什么、分几行写，也不论是调用、路径、`use`（含 `as` 改名）还是
// 函数指针。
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
        "精确读取的路由（原写法 → 精确读取哪个项目）：实体定位仍经 lookup；保持从未同步时「像编号就精确读」的旧行为与报错",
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

/// 切成 `(行号, 词法单元)`：注释去掉；字符串与字符字面量各换成一个 `"` 标点；生命周期的 `'` 丢掉。
fn lex(src: &str) -> Vec<(usize, Tok)> {
    let b: Vec<char> = src.chars().collect();
    let kinds = classify(&b);
    let (mut i, mut line, mut out) = (0usize, 1usize, Vec::new());
    while i < b.len() {
        let c = b[i];
        match kinds[i] {
            Kind::Comment => {
                if c == '\n' {
                    line += 1;
                }
                i += 1;
            }
            k @ (Kind::Str | Kind::Char) => {
                out.push((line, Tok::Punct('"')));
                while i < b.len() && kinds[i] == k {
                    if b[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
            Kind::Code => {
                if c == '\n' {
                    line += 1;
                    i += 1;
                } else if c.is_whitespace() || c == '\'' {
                    i += 1;
                } else if c.is_alphanumeric() || c == '_' {
                    let s = i;
                    while i < b.len()
                        && kinds[i] == Kind::Code
                        && (b[i].is_alphanumeric() || b[i] == '_')
                    {
                        i += 1;
                    }
                    out.push((line, Tok::Ident(b[s..i].iter().collect())));
                } else {
                    out.push((line, Tok::Punct(c)));
                    i += 1;
                }
            }
        }
    }
    out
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
    allow_each(
        files,
        PARSER_ALLOWED,
        |rel| rel == "service/src/keyring.rs" || PARSER_HOMES.contains(&rel),
        parser_uses,
    )
}

#[test]
fn key_parsing_has_one_entry_point() {
    let (found, used) = parser_violations(&sources());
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
    // 第 5 轮 P2-01：测试项里的注释、字符串、原始字符串、字符字面量含不配对的括号，后面的生产调用照扫。
    for opener in [
        "const OPEN: &str = \"{\";",
        "const OPEN: &str = r#\"{\"#;",
        "// {",
        "/* { */",
        "const OPEN: char = '{';",
        "const CLOSE: &str = \"}}\";",
    ] {
        let src = format!(
            "#[cfg(test)]\nmod tests {{\n    {opener}\n}}\n\nfn later(keys: &ProjectKeys, class: KeyClass, input: &str) {{\n    let _ = keys.parse_key(class, input);\n}}"
        );
        assert_eq!(
            parser_uses(&src),
            vec![(7, "parse_key(class,input)".to_owned())],
            "{opener}"
        );
    }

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
