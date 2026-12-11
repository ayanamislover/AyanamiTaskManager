//! 守卫③（ADR-019 §14、§2.1 出口表；WI-03）：每个会改复制数据的提交出口都落账，其余出口各有理由。
//!
//! 静态部分扫 `store/src` 与 `service/src` 的生产代码（文件末尾的 `#[cfg(test)] mod …` 之后不算）：
//! - **提交出口**：每个 `.commit()` 与 `BEGIN IMMEDIATE` 都要在 [`EXITS`] 里有一行处置。`FLUSH` 的提交之前
//!   20 行内必须调用 `sync::flush` / `sync::settle`；`REFUSE` 之前 8 行内必须调用 `refuse_synced_in`；
//!   `MAINTENANCE` 所在函数里不得有写复制表的 SQL。新加一个出口而不登记，或者删掉落账调用，都会变红。
//! - **连接**：生产代码里自己打开的连接，要么立即 `configure`（注册了钩子），要么是只读的，要么在
//!   [`UNHOOKED`] 里登记为维护连接并写明理由；维护连接所在函数同样不得写复制表。
//! - **保存点**：生产代码不用保存点。`ROLLBACK TO` 不会回滚连接上的本事务捕获状态（`sync_hooks` 模块说明）。
//! - **迁移**：迁移不得修改复制列的值（§2.1 出口表「迁移」）：迁移 SQL（去掉触发器正文）里没有写复制表的语句。
//!
//! 运行时部分在 `sync_capture.rs`（commit_hook 否决忘了 flush 的事务）与各出口自己的用例里（见 [`EXITS`]）。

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

/// `(文件, 提交出口数, 处置, 理由与用例)`。
const EXITS: &[(&str, usize, How, &str)] = &[
    (
        "store/src/engine.rs",
        1,
        How::Flush,
        "run_write：服务层全部写入。作业返回后、提交前 settle。用例 service/tests/sync_capture.rs",
    ),
    (
        "store/src/package.rs",
        3,
        How::Flush,
        "知识导入（merge_knowledge_tx 之后 flush，用例 package.rs 的 sync 用例）；另两处见下一行",
    ),
    (
        "store/src/restore.rs",
        2,
        How::Refuse,
        "按范围恢复：已同步的项目或知识库拒绝（N7）。用例 restore.rs 的 sync 用例",
    ),
    (
        "store/src/recover.rs",
        1,
        How::Maintenance,
        "整库恢复的收尾：只改 app_meta、手机账本与 backups 登记（暂存库，换入之前）",
    ),
    (
        "store/src/lib.rs",
        1,
        How::Untouched,
        "迁移：规定不得修改复制列的值，本文件 migrations_do_not_write_replicated_tables 核对",
    ),
    (
        "store/src/legacy.rs",
        2,
        How::Untouched,
        "2.x 转换：写的是转换出的新库，那时还没有同步",
    ),
    (
        "store/src/legacy/jsonfiles.rs",
        1,
        How::Untouched,
        "2.x 转换（同上）",
    ),
    (
        "store/src/legacy/root.rs",
        1,
        How::Untouched,
        "2.x 转换（同上）",
    ),
    (
        "store/src/legacy/settle.rs",
        1,
        How::Untouched,
        "2.x 转换的收尾（同上）",
    ),
];

/// package.rs 里不落账的两处提交：哪一处、为什么。按出现顺序与 FLUSH 那一处一起核对。
const PACKAGE_UNFLUSHED: &[(&str, &str)] = &[
    (
        "extract_project",
        "项目导出：写的是新建的导出库（crate::open 新文件），不碰在用的库",
    ),
    (
        "import_in",
        "项目导入：建的是新项目，还没订阅，触发器不标脏；commit_hook 兜底。用例 package.rs",
    ),
];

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

/// 生产代码：相对路径（`/` 分隔）→ 去掉末尾测试模块后的行。
fn production() -> BTreeMap<String, Vec<String>> {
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
        let text = std::fs::read_to_string(&f).unwrap();
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let end = lines
            .windows(2)
            .position(|w| w[0].trim() == "#[cfg(test)]" && w[1].starts_with("mod "))
            .unwrap_or(lines.len());
        out.insert(rel, lines[..end].to_vec());
    }
    out
}

fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("//")
}

fn commit_sites(lines: &[String]) -> Vec<usize> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            !is_comment(l) && (l.contains(".commit()") || l.contains("BEGIN IMMEDIATE"))
        })
        .map(|(i, _)| i)
        .collect()
}

fn window(lines: &[String], at: usize, back: usize) -> String {
    lines[at.saturating_sub(back)..=at].join("\n")
}

/// `at` 所在函数的名字与开始行。
fn enclosing_fn(lines: &[String], at: usize) -> (String, usize) {
    for i in (0..=at).rev() {
        let t = lines[i].trim_start();
        let t = t
            .strip_prefix("pub(crate) ")
            .or_else(|| t.strip_prefix("pub "))
            .unwrap_or(t);
        if let Some(rest) = t.strip_prefix("fn ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            return (name, i);
        }
    }
    (String::new(), 0)
}

fn replicated_tables() -> BTreeSet<&'static str> {
    UNITS.iter().map(|u| u.table).collect()
}

/// 文本里写复制表的语句（`UPDATE t`、`INSERT [OR x] INTO t`、`DELETE FROM t`、`REPLACE INTO t`）。
fn writes_to_replicated(text: &str) -> Vec<String> {
    let tables = replicated_tables();
    let upper = text.to_ascii_uppercase();
    let words: Vec<&str> = upper
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
        .filter(|w| !w.is_empty())
        .collect();
    let mut hits = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let target = match *w {
            "UPDATE" => words.get(i + 1),
            "INTO" => words.get(i + 1),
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

#[test]
fn every_commit_exit_is_registered_and_flushes_or_has_a_reason() {
    let files = production();
    let mut found: BTreeMap<&str, usize> = BTreeMap::new();
    let mut problems = Vec::new();
    for (rel, lines) in &files {
        let sites = commit_sites(lines);
        if sites.is_empty() {
            continue;
        }
        found.insert(rel.as_str(), sites.len());
        let Some((_, n, how, _)) = EXITS.iter().find(|(f, ..)| f == rel) else {
            problems.push(format!("{rel}: {} 个提交出口没有登记处置", sites.len()));
            continue;
        };
        if *n != sites.len() {
            problems.push(format!("{rel}: 登记 {n} 个提交出口，实际 {}", sites.len()));
        }
        for &at in &sites {
            let (name, start) = enclosing_fn(lines, at);
            match how {
                How::Flush
                    if rel == "store/src/package.rs"
                        && PACKAGE_UNFLUSHED.iter().any(|(f, _)| *f == name) => {}
                How::Flush => {
                    let w = window(lines, at, 20);
                    if !(w.contains("sync::flush(") || w.contains("sync::settle(")) {
                        problems.push(format!("{rel}:{} ({name}) 提交前没有落账", at + 1));
                    }
                }
                How::Refuse => {
                    if !window(lines, at, 8).contains("refuse_synced_in(") {
                        problems.push(format!("{rel}:{} ({name}) 没有拒绝已同步的范围", at + 1));
                    }
                }
                How::Maintenance => {
                    let hits = writes_to_replicated(&lines[start..=at].join("\n"));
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
    }
    // package.rs：两处不落账的提交正好是登记的那两个函数。
    if let Some(lines) = files.get("store/src/package.rs") {
        let names: BTreeSet<String> = commit_sites(lines)
            .into_iter()
            .map(|at| enclosing_fn(lines, at).0)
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

#[test]
fn connections_without_sync_hooks_are_registered_maintenance_only() {
    let files = production();
    let mut problems = Vec::new();
    let mut used = BTreeSet::new();
    for (rel, lines) in &files {
        for (at, line) in lines.iter().enumerate() {
            // 内存库只用来算 JSON 或 ULID，不是库文件。
            if is_comment(line)
                || !line.contains("Connection::open")
                || line.contains("open_in_memory")
            {
                continue;
            }
            let after = lines[at..(at + 6).min(lines.len())].join("\n");
            if after.contains("configure(") || after.contains("SQLITE_OPEN_READ_ONLY") {
                continue;
            }
            let (name, start) = enclosing_fn(lines, at);
            let Some(entry) = UNHOOKED
                .iter()
                .find(|(f, n, ..)| f == rel && (*n == "*" || *n == name))
            else {
                problems.push(format!(
                    "{rel}:{} ({name}) 读写连接没有注册钩子，也没有登记",
                    at + 1
                ));
                continue;
            };
            used.insert((entry.0, entry.1));
            if !entry.2 {
                // 登记的都是顶层函数：到第一个顶格的 `}` 为止。
                let end = (start + 1..lines.len())
                    .find(|i| lines[*i] == "}")
                    .unwrap_or(lines.len());
                let hits = writes_to_replicated(&lines[start..end].join("\n"));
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

#[test]
fn production_code_uses_no_savepoints() {
    let mut hits = Vec::new();
    for (rel, lines) in production() {
        for (i, l) in lines.iter().enumerate() {
            if is_comment(l) {
                continue;
            }
            if l.contains("SAVEPOINT") || l.contains(".savepoint(") || l.contains("ROLLBACK TO") {
                hits.push(format!("{rel}:{}", i + 1));
            }
        }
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

/// 阳性对照：上面几个扫描确实认得出违规的写法。
#[test]
fn the_scanners_see_what_they_are_looking_for() {
    assert_eq!(
        writes_to_replicated(
            "UPDATE work_items SET x = 1; INSERT OR IGNORE INTO main.records VALUES (1)"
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
    let lines: Vec<String> = [
        "fn a() {",
        "  let tx = c.transaction()?;",
        "  tx.commit()?;",
        "}",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(commit_sites(&lines), [2]);
    assert_eq!(enclosing_fn(&lines, 2), ("a".to_string(), 0));
    assert!(!window(&lines, 2, 20).contains("sync::flush("));
}
