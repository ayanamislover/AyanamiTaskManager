//! 守卫③（ADR-019 §14、§2.1 出口表；WI-03）：每个会改复制数据的提交出口都落账，其余出口各有理由；每个提交出口
//! 另有一种外部修改证据（`sync_touch`，评审 R7-P1-03、R8-P2-02）的处置——任何受监视表的写入都会留下证据，没
//! 收回就会让出站整体暂停，所以不分是否复制数据：经 flush/settle 收回、按标记收回、或写的库里不会有捕获范围。
//!
//! 静态部分扫 `store/src` 与 `service/src` 的生产代码。源码先经 WI-01 守卫的词法切分（`domain/tests/rust_lex`）：
//! `#[cfg(test)]` 的项整段去掉；**调用只在代码里认**（注释、字符串里的同名文字不算），**SQL 只在字符串里认**，
//! 大小写不敏感（评审 R1-P2-01）。
//! - **提交出口**：代码里的 `.commit()`，以及字符串里的 `BEGIN [IMMEDIATE|EXCLUSIVE|DEFERRED|TRANSACTION]`、
//!   `COMMIT`、`END TRANSACTION`，每个都要在 [`EXITS`] 里有一行处置。`FLUSH` 的提交之前 20 行内必须有一次
//!   实际调用 `sync::flush` / `sync::settle`；`REFUSE` 之前 8 行内必须调用 `refuse_synced_in`；调用不能在
//!   `if false` 这类不会执行的块里。`MAINTENANCE` 所在函数**及它调用的同文件函数**里不得有写复制表的 SQL。
//! - **连接**：生产代码里自己打开的连接，要么立即 `configure`（注册了钩子），要么是只读的，要么在
//!   [`UNHOOKED`] 里登记为维护连接并写明理由；维护连接所在函数（连同它调用的同文件函数）同样不得写复制表。
//! - **保存点**：生产代码不用保存点（`.savepoint(`、`savepoint_with_name(`，字符串里的 `SAVEPOINT`、
//!   `ROLLBACK TO`）。`ROLLBACK TO` 不会回滚连接上的本事务捕获状态（`sync_hooks` 模块说明）。
//! - **迁移**：迁移不得修改复制列的值（§2.1 出口表「迁移」）：迁移 SQL（去掉触发器正文）里没有写复制表的语句。
//!
//! 运行时部分在 `sync_capture.rs`（commit_hook 否决忘了 flush 的事务）与各出口自己的用例里（见 [`EXITS`]）。

#[path = "../../domain/tests/rust_lex/mod.rs"]
mod rust_lex;

use atm_store::MIGRATIONS;
use atm_store::sync_schema::UNITS;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// 提交前落账。
    Flush,
    /// 已同步的范围在事务里拒绝（N7）。
    Refuse,
    /// 维护：不写复制表（静态核对函数体）。
    Maintenance,
    /// 不会改同步中项目的复制数据（新库、新项目、转换）：理由见登记；commit_hook 兜底。
    Untouched,
}

/// 外部修改证据（`sync_touch`）的处置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Touch {
    /// 提交前经 `sync::flush` / `sync::settle`（收回本连接的那一行）。
    Settle,
    /// 没有钩子的连接：写之前 `touch_mark`、提交前 `drop_touch_after`（只删自己多出来的那一行，原有的留着）。
    Mark,
    /// 写的库里不会有捕获范围（新建的导出库、2.x 转换出的新库）：触发器条件为假，不留证据。
    NewDatabase,
    /// 迁移：0002（建同步表的那一次）之后的迁移不得写受监视的表，`migrations_leave_no_evidence` 核对。
    Migration,
}

/// `(文件, 提交出口数, 复制数据的处置, 证据的处置, 理由与用例)`。
const EXITS: &[(&str, usize, How, Touch, &str)] = &[
    (
        "store/src/engine.rs",
        1,
        How::Flush,
        Touch::Settle,
        "run_write：服务层全部写入。作业返回后、提交前 settle。用例 service/tests/sync_capture.rs",
    ),
    (
        "store/src/package.rs",
        3,
        How::Flush,
        Touch::Settle,
        "知识导入、项目导入：提交前 flush / settle（用例 package.rs 的 sync 用例，含「导入后不暂停」）；导出见下一行",
    ),
    (
        "store/src/sync/apply/mod.rs",
        2,
        How::Flush,
        Touch::Settle,
        "应用器的驱动 apply_ready（WI-04）：每条事务、每次改号各一个写事务，提交前 settle（收回写业务表留下的证据、发出改号）。用例 sync_apply.rs",
    ),
    (
        "store/src/restore.rs",
        2,
        How::Refuse,
        Touch::Settle,
        "按范围恢复：已同步的项目或知识库拒绝（N7）；别的范围在捕获时，提交前 settle 收回证据。用例 restore.rs 的 sync 用例",
    ),
    (
        "store/src/recover.rs",
        1,
        How::Maintenance,
        Touch::Mark,
        "整库恢复的收尾：只改 app_meta、手机账本与 backups 登记（暂存库，换入之前）；没有钩子，按标记收回。用例 recover.rs",
    ),
    (
        "store/src/lib.rs",
        1,
        How::Untouched,
        Touch::Migration,
        "迁移：规定不得修改复制列的值，本文件 migrations_do_not_write_replicated_tables 核对",
    ),
    (
        "store/src/legacy.rs",
        2,
        How::Untouched,
        Touch::NewDatabase,
        "2.x 转换：写的是转换出的新库，那时还没有同步",
    ),
    (
        "store/src/legacy/jsonfiles.rs",
        1,
        How::Untouched,
        Touch::NewDatabase,
        "2.x 转换（同上）",
    ),
    (
        "store/src/legacy/root.rs",
        1,
        How::Untouched,
        Touch::NewDatabase,
        "2.x 转换（同上）",
    ),
    (
        "store/src/legacy/settle.rs",
        2,
        How::Untouched,
        Touch::NewDatabase,
        "2.x 转换的收尾（同上；手写的 BEGIN IMMEDIATE 与 COMMIT 各算一处）",
    ),
];

/// package.rs 里不落账的那一处提交：哪一处、为什么（复制数据与证据都按「新库」处置）。
const PACKAGE_UNFLUSHED: &[(&str, &str)] = &[(
    "extract_project",
    "项目导出：写的是新建的导出库（crate::open 新文件），不碰在用的库，也没有捕获范围",
)];

/// 没有注册钩子的读写连接：`(文件, 所在函数（`*` = 整个文件）, 打开的是别的 schema 的库, 理由)`。
/// 打开本程序 schema 的库的，函数体里不得写复制表（静态核对）；`*` 与别的 schema 的不核对。
const UNHOOKED: &[(&str, &str, bool, &str)] = &[
    (
        "store/src/backup.rs",
        "migrate_in_place",
        false,
        "迁移本程序独占的库副本（恢复前的暂存、旧备份的副本）；只跑迁移，迁移本身由本文件核对",
    ),
    (
        "store/src/recover.rs",
        "finish_staged",
        false,
        "整库恢复的暂存库收尾：只改 app_meta、手机账本与 backups 登记",
    ),
    (
        "store/src/lib.rs",
        "backup_before_migration",
        false,
        "迁移前探测是否需要备份：只读 schema_migrations",
    ),
    (
        "store/src/detached.rs",
        "read_patiently",
        false,
        "读冻结源库的一份私有拷贝（只读用途，写模式只为让 SQLite 能处理拷贝里的 -wal）",
    ),
    (
        "store/src/package.rs",
        "synthetic_registry",
        true,
        "2.x 包导入：合成一份只有 2.x 迁移的 registry 给转换器当来源（新文件）",
    ),
    (
        "store/src/conversion.rs",
        "*",
        true,
        "2.x 转换：操作的是转换出的新库",
    ),
    (
        "store/src/legacy.rs",
        "*",
        true,
        "2.x 转换：读源库、写转换出的新库",
    ),
    (
        "store/src/legacy/settle.rs",
        "*",
        true,
        "2.x 转换：源库探测与新库收尾",
    ),
];

/// 只在测试里编进来的文件（`lib.rs` 的 `#[cfg(all(test, windows))] mod …`）。
const TEST_ONLY: &[&str] = &["store/src/late_links.rs", "store/src/sweep_budget.rs"];

fn native() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// 一个源文件的生产部分：只有代码的行（注释、字符串换成空格），与各字符串字面量 `(行号, 内容)`。行号从 0 起。
struct Src {
    code: Vec<String>,
    strings: Vec<(usize, String)>,
}

impl Src {
    fn of(text: &str) -> Src {
        let b: Vec<char> = rust_lex::production_text(text).chars().collect();
        let kinds = rust_lex::classify(&b);
        let code: String = rust_lex::skeleton(&b, &kinds).into_iter().collect();
        let mut strings = Vec::new();
        let (mut i, mut line) = (0usize, 0usize);
        while i < b.len() {
            if kinds[i] == rust_lex::Kind::Str {
                let (start_line, mut s) = (line, String::new());
                while i < b.len() && kinds[i] == rust_lex::Kind::Str {
                    if b[i] == '\n' {
                        line += 1;
                    }
                    s.push(b[i]);
                    i += 1;
                }
                strings.push((start_line, literal_value(&s)));
                continue;
            }
            if b[i] == '\n' {
                line += 1;
            }
            i += 1;
        }
        Src {
            code: code.lines().map(str::to_owned).collect(),
            strings,
        }
    }

    fn strings_in(&self, from: usize, to: usize) -> impl Iterator<Item = &String> {
        self.strings
            .iter()
            .filter(move |(l, _)| *l >= from && *l <= to)
            .map(|(_, s)| s)
    }
}

/// 字符串字面量的值（评审 R2-P2-02）：去掉前缀（`b`、`c`、`r`、`br`、`cr`）、`#` 与引号；普通字符串按转义解码。
/// 不解码时 `r#"COMMIT"#` 会被切成 `R COMMIT`，语句首词就认不出来了。
fn literal_value(lit: &str) -> String {
    let t = lit.trim_start_matches(['b', 'c']);
    if let Some(raw) = t.strip_prefix('r') {
        let body = raw.trim_start_matches('#');
        let hashes = raw.len() - body.len();
        let body = body.strip_prefix('"').unwrap_or(body);
        let body = body.strip_suffix(&"#".repeat(hashes)).unwrap_or(body);
        return body.strip_suffix('"').unwrap_or(body).to_owned();
    }
    let body = t
        .strip_prefix('"')
        .and_then(|b| b.strip_suffix('"'))
        .unwrap_or(t);
    unescape(body)
}

/// Rust 普通字符串的转义（`\n`、`\t`、`\x41`、`\u{41}`、行尾 `\` 续行……）。
fn unescape(s: &str) -> String {
    let backslash = char::from(92u8);
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != backslash {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push(char::from(10u8)),
            Some('t') => out.push(char::from(9u8)),
            Some('r') => out.push(char::from(13u8)),
            Some('0') => out.push(char::from(0u8)),
            Some('x') => {
                let hex: String = it.by_ref().take(2).collect();
                if let Some(ch) = u8::from_str_radix(&hex, 16).ok().map(char::from) {
                    out.push(ch);
                }
            }
            Some('u') => {
                let hex: String = it
                    .by_ref()
                    .skip_while(|c| *c == '{')
                    .take_while(|c| *c != '}')
                    .collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            // 续行：反斜杠、换行与下一行开头的空白都不算。
            Some('\n') | Some('\r') => {
                while it.peek().is_some_and(|c| c.is_whitespace()) {
                    it.next();
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// 代码里对 `name` 的方法或路径调用（`.name(`、`::name(`）所在的行：整个文件的代码去掉空白后再找，所以
/// `tx . commit ()`、`tx.commit` 换行再 `()`、`tx` 换行再 `.savepoint()` 都认得出（评审 R2-P2-02、R3-P2-01）。
/// 行号取 `.` 或 `::` 所在的行。
fn call_lines(src: &Src, name: &str) -> Vec<usize> {
    let (mut compact, mut line_of) = (Vec::new(), Vec::new());
    for (i, l) in src.code.iter().enumerate() {
        for c in l.chars().filter(|c| !c.is_whitespace()) {
            compact.push(c);
            line_of.push(i);
        }
    }
    let text: String = compact.iter().collect();
    let mut out = Vec::new();
    for prefix in [".", "::"] {
        let needle = format!("{prefix}{name}(");
        let mut at = 0;
        while let Some(found) = text[at..].find(&needle) {
            let byte = at + found;
            out.push(line_of[text[..byte].chars().count()]);
            at = byte + needle.len();
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// 去掉 SQL 的注释（`-- …` 到行尾、`/* … */`），单引号字符串的内容换成空格（里面的 `;`、`COMMIT` 不是语句）；
/// 双引号、反引号是标识符，保留（评审 R3-P2-01）。
fn sql_code(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let (mut i, mut quote) = (0, None::<char>);
    while i < c.len() {
        let ch = c[i];
        if let Some(q) = quote {
            if ch == q {
                quote = None;
                out.push(ch);
            } else {
                out.push(if q == '\'' { ' ' } else { ch });
            }
            i += 1;
        } else if ch == '\'' || ch == '"' || ch == '`' {
            quote = Some(ch);
            out.push(ch);
            i += 1;
        } else if ch == '-' && c.get(i + 1) == Some(&'-') {
            while i < c.len() && c[i] != char::from(10u8) {
                i += 1;
            }
            out.push(' ');
        } else if ch == '/' && c.get(i + 1) == Some(&'*') {
            i += 2;
            while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(c.len());
            out.push(' ');
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

/// 生产代码：相对路径（`/` 分隔）→ [`Src`]。
fn production() -> BTreeMap<String, Src> {
    let root = native();
    let mut files = Vec::new();
    for d in ["store/src", "service/src"] {
        walk(&root.join(d), &mut files);
    }
    let mut out = BTreeMap::new();
    for f in files {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if TEST_ONLY.contains(&rel.as_str()) {
            continue;
        }
        out.insert(rel, Src::of(&std::fs::read_to_string(&f).unwrap()));
    }
    out
}

fn sql_words(s: &str) -> Vec<String> {
    s.to_ascii_uppercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// SQL 文本按 `;` 切成的语句，每条是大写的词。
fn statements(s: &str) -> Vec<Vec<String>> {
    sql_code(s)
        .split(';')
        .map(sql_words)
        .filter(|w| !w.is_empty())
        .collect()
}

/// SQL 文本里开、提交事务的语句（大小写不敏感）：以 `BEGIN [IMMEDIATE|EXCLUSIVE|DEFERRED|TRANSACTION]`、`COMMIT`、
/// `END TRANSACTION` 开头的语句。裸 `BEGIN` 只在带 `;` 的 SQL 里算（字符串 `"begin"` 是操作名）；触发器正文的
/// `BEGIN INSERT …` / `BEGIN SELECT …` 不算。
fn sql_tx_statement(s: &str) -> bool {
    let sql = s.contains(';');
    statements(s).iter().any(|w| match w[0].as_str() {
        "COMMIT" => true,
        "END" => w.get(1).is_some_and(|n| n == "TRANSACTION"),
        "BEGIN" => match w.get(1) {
            None => sql,
            Some(n) => ["IMMEDIATE", "EXCLUSIVE", "DEFERRED", "TRANSACTION"].contains(&n.as_str()),
        },
        _ => false,
    })
}

/// 以 `SAVEPOINT`、`ROLLBACK TO`、`RELEASE` 开头的语句（大小写不敏感）。
fn sql_savepoint(s: &str) -> bool {
    statements(s).iter().any(|w| match w[0].as_str() {
        "SAVEPOINT" => true,
        "RELEASE" => w.len() > 1,
        "ROLLBACK" => w.get(1).is_some_and(|n| n == "TO"),
        _ => false,
    })
}

/// 提交出口所在的行：代码里的 `.commit()`（含 `Transaction::commit(tx)`），字符串里的事务语句。
fn commit_sites(src: &Src) -> Vec<usize> {
    let mut out = call_lines(src, "commit");
    out.extend(
        src.strings
            .iter()
            .filter(|(_, s)| sql_tx_statement(s))
            .map(|(l, _)| *l),
    );
    out.sort_unstable();
    out
}

/// `at` 所在函数的名字与开始行（只看代码，注释里的 `fn` 不算）。
fn enclosing_fn(src: &Src, at: usize) -> (String, usize) {
    for i in (0..=at).rev() {
        if let Some(name) = fn_name(&src.code[i]) {
            return (name, i);
        }
    }
    (String::new(), 0)
}

fn fn_name(line: &str) -> Option<String> {
    let t = line.trim_start();
    let t = t
        .strip_prefix("pub(crate) ")
        .or_else(|| t.strip_prefix("pub "))
        .unwrap_or(t);
    let rest = t.strip_prefix("fn ")?;
    Some(
        rest.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect(),
    )
}

/// 从 `start` 行的函数签名起，到它的 `{` 配对的 `}` 所在的行。
fn fn_end(src: &Src, start: usize) -> usize {
    let mut depth = 0i64;
    let mut opened = false;
    for (i, line) in src.code.iter().enumerate().skip(start) {
        for c in line.chars() {
            match c {
                '{' => {
                    depth += 1;
                    opened = true;
                }
                '}' => depth -= 1,
                _ => {}
            }
        }
        if opened && depth <= 0 {
            return i;
        }
    }
    src.code.len().saturating_sub(1)
}

/// `[from, to]` 行里有一次真正会执行的调用 `needle`：在代码里（不是注释、字符串），且不在 `if false`、
/// `#[cfg(any())]` 这类永远不执行的块里。
fn reachable_call(src: &Src, from: usize, to: usize, needle: &str) -> bool {
    let text: Vec<char> = src.code[from..=to].join("\n").chars().collect();
    let joined: String = text.iter().collect();
    let mut at = 0;
    while let Some(found) = joined[at..].find(needle) {
        let pos = joined[..at + found].chars().count();
        at += found + needle.len();
        // 往回找每一层没闭合的 `{`，看它前面的块头。
        let mut depth = 0i64;
        let mut dead = false;
        for j in (0..pos).rev() {
            match text[j] {
                '}' => depth += 1,
                '{' if depth > 0 => depth -= 1,
                '{' => {
                    let head: String = text[j.saturating_sub(60)..j].iter().collect();
                    let head = head.split([';', '}', '{']).next_back().unwrap_or("");
                    let compact: String = head.split_whitespace().collect::<Vec<_>>().join(" ");
                    if compact.ends_with("if false") || compact.contains("cfg(any())") {
                        dead = true;
                    }
                }
                _ => {}
            }
        }
        if !dead {
            return true;
        }
    }
    false
}

fn replicated_tables() -> BTreeSet<&'static str> {
    UNITS.iter().map(|u| u.table).collect()
}

/// 文本里写复制表的语句（`UPDATE t`、`INSERT [OR x] INTO t`、`DELETE FROM t`、`REPLACE INTO t`），大小写不敏感。
fn writes_to_replicated(text: &str) -> Vec<String> {
    writes_to(text, &replicated_tables())
}

/// 文本里写 `tables` 里的表的语句。
fn writes_to(text: &str, tables: &BTreeSet<&str>) -> Vec<String> {
    let words = sql_words(&sql_code(text));
    let mut hits = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let target = match w.as_str() {
            "UPDATE" | "INTO" => words.get(i + 1),
            "FROM" if i > 0 && words[i - 1] == "DELETE" => words.get(i + 1),
            _ => None,
        };
        if let Some(t) = target {
            let t = t.rsplit('.').next().unwrap().to_ascii_lowercase();
            if tables.contains(t.as_str()) {
                hits.push(format!("{w} {t}"));
            }
        }
    }
    hits
}

/// 函数 `start` 及它（递归）调用的同文件函数里写复制表的 SQL。
fn fn_writes(src: &Src, start: usize) -> Vec<String> {
    let fns: BTreeMap<String, usize> = src
        .code
        .iter()
        .enumerate()
        .filter_map(|(i, l)| fn_name(l).map(|n| (n, i)))
        .collect();
    let (mut todo, mut seen, mut hits) = (vec![start], BTreeSet::new(), Vec::new());
    while let Some(s) = todo.pop() {
        if !seen.insert(s) {
            continue;
        }
        let e = fn_end(src, s);
        for text in src.strings_in(s, e) {
            hits.extend(writes_to_replicated(text));
        }
        let body = src.code[s + 1..=e.max(s + 1).min(src.code.len() - 1)].join("\n");
        for (name, at) in &fns {
            if body.contains(&format!("{name}(")) {
                todo.push(*at);
            }
        }
    }
    hits
}

/// 一个文件里提交出口的证据处置问题。
fn touch_problems(rel: &str, src: &Src, touch: Touch) -> Vec<String> {
    let mut problems = Vec::new();
    for at in commit_sites(src) {
        let (name, start) = enclosing_fn(src, at);
        let exempt =
            rel == "store/src/package.rs" && PACKAGE_UNFLUSHED.iter().any(|(f, _)| *f == name);
        match touch {
            _ if exempt => {}
            Touch::Settle => {
                let from = at.saturating_sub(20).max(start);
                if !(reachable_call(src, from, at, "sync::flush(")
                    || reachable_call(src, from, at, "sync::settle("))
                {
                    problems.push(format!(
                        "{rel}:{} ({name}) 提交前没有收回外部修改证据",
                        at + 1
                    ));
                }
            }
            Touch::Mark => {
                if !(reachable_call(src, start, at, "touch_mark(")
                    && reachable_call(src, start, at, "drop_touch_after("))
                {
                    problems.push(format!(
                        "{rel}:{} ({name}) 没有按标记收回外部修改证据",
                        at + 1
                    ));
                }
            }
            Touch::NewDatabase | Touch::Migration => {}
        }
    }
    problems
}

/// 一个文件里提交出口的问题。
fn exit_problems(rel: &str, src: &Src, how: How) -> Vec<String> {
    let mut problems = Vec::new();
    for at in commit_sites(src) {
        let (name, start) = enclosing_fn(src, at);
        let from = at.saturating_sub(20).max(start);
        match how {
            How::Flush
                if rel == "store/src/package.rs"
                    && PACKAGE_UNFLUSHED.iter().any(|(f, _)| *f == name) => {}
            How::Flush => {
                if !(reachable_call(src, from, at, "sync::flush(")
                    || reachable_call(src, from, at, "sync::settle("))
                {
                    problems.push(format!("{rel}:{} ({name}) 提交前没有落账", at + 1));
                }
            }
            How::Refuse => {
                if !reachable_call(
                    src,
                    at.saturating_sub(8).max(start),
                    at,
                    "refuse_synced_in(",
                ) {
                    problems.push(format!("{rel}:{} ({name}) 没有拒绝已同步的范围", at + 1));
                }
            }
            How::Maintenance => {
                let hits = fn_writes(src, start);
                if !hits.is_empty() {
                    problems.push(format!(
                        "{rel}:{} ({name}) 维护出口写了复制表 {hits:?}",
                        at + 1
                    ));
                }
            }
            How::Untouched => {}
        }
    }
    problems
}

#[test]
fn every_commit_exit_is_registered_and_flushes_or_has_a_reason() {
    let files = production();
    let mut found: BTreeMap<&str, usize> = BTreeMap::new();
    let mut problems = Vec::new();
    for (rel, src) in &files {
        let sites = commit_sites(src);
        if sites.is_empty() {
            continue;
        }
        found.insert(rel.as_str(), sites.len());
        let Some((_, n, how, touch, _)) = EXITS.iter().find(|(f, ..)| f == rel) else {
            problems.push(format!("{rel}: {} 个提交出口没有登记处置", sites.len()));
            continue;
        };
        if *n != sites.len() {
            problems.push(format!("{rel}: 登记 {n} 个提交出口，实际 {}", sites.len()));
        }
        problems.extend(exit_problems(rel, src, *how));
        problems.extend(touch_problems(rel, src, *touch));
    }
    // package.rs：不落账的提交正好是登记的那个函数。
    if let Some(src) = files.get("store/src/package.rs") {
        let names: BTreeSet<String> = commit_sites(src)
            .into_iter()
            .map(|at| enclosing_fn(src, at).0)
            .collect();
        for (f, _) in PACKAGE_UNFLUSHED {
            if !names.contains(*f) {
                problems.push(format!("store/src/package.rs: 登记的 {f} 已经没有提交出口"));
            }
        }
    }
    for (f, ..) in EXITS {
        if !found.contains_key(f) {
            problems.push(format!("{f}: 登记了，但已经没有提交出口"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// 一个文件里没注册钩子的读写连接：`(所在函数, 开始行, 问题)`。
fn unhooked_connections(src: &Src) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for (at, line) in src.code.iter().enumerate() {
        // 内存库只用来算 JSON 或 ULID，不是库文件。
        if !line.contains("Connection::open") || line.contains("open_in_memory") {
            continue;
        }
        let after = src.code[at..(at + 6).min(src.code.len())].join("\n");
        if after.contains("configure(") || after.contains("SQLITE_OPEN_READ_ONLY") {
            continue;
        }
        out.push(enclosing_fn(src, at));
    }
    out
}

#[test]
fn connections_without_sync_hooks_are_registered_maintenance_only() {
    let files = production();
    let mut problems = Vec::new();
    let mut used = BTreeSet::new();
    for (rel, src) in &files {
        for (name, start) in unhooked_connections(src) {
            let Some(entry) = UNHOOKED
                .iter()
                .find(|(f, n, ..)| f == rel && (*n == "*" || *n == name))
            else {
                problems.push(format!(
                    "{rel}:{} ({name}) 读写连接没有注册钩子，也没有登记",
                    start + 1
                ));
                continue;
            };
            used.insert((entry.0, entry.1));
            if !entry.2 {
                let hits = fn_writes(src, start);
                if !hits.is_empty() {
                    problems.push(format!("{rel} ({name}) 维护连接写了复制表 {hits:?}"));
                }
            }
        }
    }
    for (f, n, ..) in UNHOOKED {
        if !used.contains(&(*f, *n)) {
            problems.push(format!("{f} ({n}) 登记了，但已经没有这样的连接"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

fn savepoints(src: &Src) -> Vec<usize> {
    let mut out = call_lines(src, "savepoint");
    out.extend(call_lines(src, "savepoint_with_name"));
    out.extend(
        src.strings
            .iter()
            .filter(|(_, s)| sql_savepoint(s))
            .map(|(l, _)| *l),
    );
    out.sort_unstable();
    out
}

#[test]
fn production_code_uses_no_savepoints() {
    let mut hits = Vec::new();
    for (rel, src) in production() {
        hits.extend(
            savepoints(&src)
                .into_iter()
                .map(|l| format!("{rel}:{}", l + 1)),
        );
    }
    assert!(hits.is_empty(), "{hits:?}");
}

/// 去掉 `CREATE TRIGGER … END;` 正文（触发器里的 INSERT 是捕获本身，不是迁移改值）。
fn without_triggers(sql: &str) -> String {
    let upper = sql.to_ascii_uppercase();
    let mut out = String::new();
    let mut at = 0;
    while let Some(start) = upper[at..].find("CREATE TRIGGER") {
        let start = at + start;
        out.push_str(&sql[at..start]);
        let end = upper[start..]
            .find("END;")
            .map_or(sql.len(), |e| start + e + 4);
        at = end;
    }
    out.push_str(&sql[at..]);
    out
}

#[test]
fn migrations_do_not_write_replicated_tables() {
    for m in MIGRATIONS {
        let hits = writes_to_replicated(&without_triggers(m.sql));
        assert!(hits.is_empty(), "{} writes {hits:?}", m.name);
    }
}

/// 评审 R8-P2-02：建同步表的那次迁移（0002）之后，迁移可能跑在已经有捕获范围的库上，写任何受监视的表都会留下
/// 外部修改证据、让出站整体暂停。所以之后的迁移 SQL（去掉触发器正文）不得写 `WATCHED` 里的表；确实要写时，
/// 先在迁移里设计好证据的收回，再改这条守卫。
#[test]
fn migrations_leave_no_evidence() {
    let watched: BTreeSet<&str> = atm_store::sync_schema::WATCHED.iter().copied().collect();
    let sync = MIGRATIONS
        .iter()
        .find(|m| m.name == atm_store::sync_schema::MIGRATION_NAME)
        .unwrap()
        .version;
    for m in MIGRATIONS.iter().filter(|m| m.version > sync) {
        let hits = writes_to(&without_triggers(m.sql), &watched);
        assert!(hits.is_empty(), "{} writes {hits:?}", m.name);
    }
    // 阳性对照。
    assert_eq!(
        writes_to(
            "UPDATE settings SET x = 1; INSERT INTO sync_touch VALUES (1)",
            &watched
        ),
        ["UPDATE settings"]
    );
}

/// 阳性对照：扫描器认得出违规写法，也不被注释、字符串、死分支骗过（评审 R1-P2-01）。
#[test]
fn the_scanners_see_through_comments_strings_and_dead_branches() {
    assert_eq!(
        writes_to_replicated(
            "update work_items SET x = 1; INSERT OR IGNORE INTO main.records VALUES (1)"
        ),
        ["UPDATE work_items", "INTO records"]
    );
    assert_eq!(
        writes_to_replicated("DELETE FROM work_item_relations"),
        ["FROM work_item_relations"]
    );
    assert!(
        writes_to_replicated("UPDATE app_meta SET a = 1; INSERT INTO sync_dirty VALUES (1)")
            .is_empty()
    );
    assert!(
        without_triggers("CREATE TRIGGER t AFTER INSERT ON x BEGIN INSERT INTO records VALUES (1); END; UPDATE app_meta")
            .trim()
            .eq("UPDATE app_meta")
    );
    let flushed = |body: &str| {
        let src = Src::of(&format!(
            "fn job(c: &mut Connection) -> R {{\n    let tx = c.transaction()?;\n{body}\n    tx.commit()?;\n    Ok(())\n}}\n"
        ));
        exit_problems("x.rs", &src, How::Flush).is_empty()
    };
    assert!(flushed("    crate::sync::flush(&tx)?;"), "a real call");
    assert!(
        !flushed("    // crate::sync::flush(&tx)?;"),
        "only a comment left"
    );
    assert!(
        !flushed("    /* crate::sync::flush(&tx)?; */"),
        "a block comment"
    );
    assert!(
        !flushed("    let _ = \"crate::sync::flush(&tx)\";"),
        "inside a string"
    );
    assert!(
        !flushed("    if false {\n        crate::sync::flush(&tx)?;\n    }"),
        "a dead branch"
    );
    assert!(
        flushed("    if dirty {\n        crate::sync::settle(&tx)?;\n    }"),
        "a live branch counts"
    );
    // 提交与保存点：代码里的 API，字符串里的 SQL，大小写都认；注释与触发器正文不算。
    let src = Src::of(
        "fn a(c: &C) {\n    c.execute_batch(\"begin immediate;\")?;\n    c.execute_batch(\"Commit\")?;\n    // tx.commit()?;\n    c.execute_batch(\"CREATE TRIGGER t AFTER INSERT ON x BEGIN SELECT 1; END;\")?;\n    let s = c.savepoint()?;\n    c.execute_batch(\"rollback to s\")?;\n}\n",
    );
    assert_eq!(commit_sites(&src), [1, 2]);
    assert_eq!(savepoints(&src), [5, 6]);
    // 等价写法（评审 R2-P2-02）：原始字符串、转义开头的语句、路径调用、带空白的方法调用。
    let src = Src::of(
        "fn b(c: &C) {\n    c.execute_batch(r#\"COMMIT\"#)?;\n    c.execute_batch(r\"savepoint s\")?;\n    c.execute_batch(\"\\nEND TRANSACTION\")?;\n    Transaction::commit(tx)?;\n    tx . commit ()?;\n    c.execute_batch(br##\"Release s\"##)?;\n    let s = tx . savepoint ()?;\n}\n",
    );
    assert_eq!(commit_sites(&src), [1, 3, 4, 5]);
    assert_eq!(savepoints(&src), [2, 6, 7]);
    assert_eq!(literal_value("r#\"a\"b\"#"), "a\"b");
    // 跨行的调用、前面带 SQL 注释的语句（评审 R3-P2-01）；SQL 字符串里的 `;`、`COMMIT` 不算。
    let src = Src::of(
        "fn c(t: T) {\n    tx.commit\n        ()?;\n    let s = tx\n        .savepoint()?;\n    c.execute_batch(\"/* stage */ SAVEPOINT s\")?;\n    c.execute_batch(\"-- finish\\nCOMMIT\")?;\n    c.execute(\"SELECT '/* x */; COMMIT'\", [])?;\n}\n",
    );
    assert_eq!(commit_sites(&src), [1, 6]);
    assert_eq!(savepoints(&src), [4, 5]);
    assert!(writes_to_replicated("SELECT 1 -- UPDATE work_items\n").is_empty());
    assert_eq!(literal_value("\"\\x41\\u{42}\\\n    C\""), "ABC");
    // 维护函数自己不写，经同文件的辅助函数写复制表：照样认出来。
    let src = Src::of(
        "fn finish(db: &Path) -> R {\n    let c = Connection::open(db)?;\n    let tx = c.transaction()?;\n    bump(&tx)?;\n    tx.commit()?;\n}\n\nfn bump(tx: &Tx) -> R {\n    tx.execute(\"UPDATE work_items SET title = title\", [])?;\n}\n",
    );
    assert_eq!(unhooked_connections(&src), [("finish".to_string(), 0)]);
    assert_eq!(fn_writes(&src, 0), ["UPDATE work_items"]);
    assert_eq!(exit_problems("x.rs", &src, How::Maintenance).len(), 1);
    // 注释掉的 configure 不算注册了钩子。
    let src = Src::of(
        "fn open(db: &Path) -> R {\n    let c = Connection::open(db)?;\n    // configure(&c)?;\n}\n",
    );
    assert_eq!(unhooked_connections(&src).len(), 1);
}

/// 阳性对照：证据处置的核对认得出没收回的出口（评审 R8-P2-02）。
#[test]
fn the_evidence_check_sees_an_exit_that_does_not_reclaim() {
    let exit = |body: &str, touch: Touch| {
        let src = Src::of(&format!(
            "fn job(c: &mut Connection) -> R {{\n    let tx = c.transaction()?;\n{body}\n    tx.commit()?;\n    Ok(())\n}}\n"
        ));
        touch_problems("x.rs", &src, touch).len()
    };
    assert_eq!(exit("    write(&tx)?;", Touch::Settle), 1);
    assert_eq!(
        exit(
            "    write(&tx)?;\n    crate::sync::settle(&tx)?;",
            Touch::Settle
        ),
        0
    );
    assert_eq!(
        exit("    if false { crate::sync::settle(&tx)?; }", Touch::Settle),
        1
    );
    assert_eq!(
        exit(
            "    let m = crate::sync::touch_mark(&tx)?;\n    write(&tx)?;",
            Touch::Mark
        ),
        1
    );
    assert_eq!(
        exit(
            "    let m = crate::sync::touch_mark(&tx)?;\n    write(&tx)?;\n    crate::sync::drop_touch_after(&tx, m)?;",
            Touch::Mark
        ),
        0
    );
    assert_eq!(exit("    write(&tx)?;", Touch::NewDatabase), 0);
}
