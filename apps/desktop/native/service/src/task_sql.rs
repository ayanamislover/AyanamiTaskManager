//! 任务归谁、能不能接：各处查询共用的 SQL 条件，任务的别名都是 `w`。条件只写在这里（用例
//! `the_rules_about_a_task_are_written_once` 拦着），brief、列表、对账、界面、领取与自动搁置才不会各说各的。

macro_rules! deps_done {
    () => {
        "NOT EXISTS (SELECT 1 FROM work_item_relations r
           JOIN work_items d ON d.project_id = r.project_id AND d.id = r.source_id
          WHERE r.project_id = w.project_id AND r.target_id = w.id AND r.relation_type = 'BLOCKS' AND d.status <> 'DONE')"
    };
}

macro_rules! shelved {
    () => {
        "EXISTS (SELECT 1 FROM work_item_shelf sh
          WHERE sh.project_id = w.project_id AND sh.work_item_id = w.id AND sh.state = 'SHELVED')"
    };
}

macro_rules! elsewhere {
    () => {
        "EXISTS (SELECT 1 FROM sync_space sp WHERE sp.state = 'ACTIVE' AND w.assigned_site <> sp.site)"
    };
}

/// 前置任务都做完了。
pub(crate) const DEPS_DONE: &str = deps_done!();

/// 正搁置着（ATM-T-1336）。
pub(crate) const SHELVED: &str = shelved!();

/// 到日子自己回来了，之后还没人动过（ATM-T-1348）。
pub(crate) const BACK: &str = "EXISTS (SELECT 1 FROM work_item_shelf sh
    WHERE sh.project_id = w.project_id AND sh.work_item_id = w.id AND sh.state = 'KEPT' AND sh.until IS NOT NULL)";

/// 归别的电脑（ADR-021）。没开同步或已经退出时恒为假。
pub(crate) const ELSEWHERE: &str = elsewhere!();

/// 归这台电脑。没指定的两样都不是。
pub(crate) const HERE: &str =
    "EXISTS (SELECT 1 FROM sync_space sp WHERE sp.state = 'ACTIVE' AND w.assigned_site = sp.site)";

/// 可以开工：READY，前置都做完了，没搁置，不归别的电脑。
pub(crate) const READY: &str = concat!(
    "w.status = 'READY' AND ",
    deps_done!(),
    " AND NOT ",
    shelved!(),
    " AND NOT ",
    elsewhere!()
);

/// 领着它的会话在这台电脑上在线。别的电脑的会话在这台上一直记着 ONLINE，看不出在不在，不算（ADR-021）。
pub(crate) const HELD: &str = "EXISTS (SELECT 1 FROM agent_sessions s
    WHERE s.project_id = w.project_id AND s.id = w.claimed_by_session_id
      AND s.connection_state = 'ONLINE' AND s.origin_site IS NULL)";

/// 由别的会话领着、不能接手：租约没过期（没写租约的不会过期），或会话还在线（[`HELD`]）。`line` 是问的会话的接续线
/// （JSON 数组），`now` 是现在，两个都是参数名。
pub(crate) fn taken(line: &str, now: &str) -> String {
    format!(
        "(w.claimed_by_session_id IS NOT NULL
          AND w.claimed_by_session_id NOT IN (SELECT value FROM json_each({line}))
          AND (w.claim_lease_until IS NULL OR w.claim_lease_until > {now} OR {HELD}))"
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// 每条规则的一段特征。空白归一之后比，换行、缩进不同也认得出。
    const RULES: [&str; 5] = [
        "EXISTS (SELECT 1 FROM work_item_shelf sh",
        "IN (SELECT work_item_id FROM work_item_shelf",
        "NOT EXISTS (SELECT 1 FROM work_item_relations",
        "sp.state = 'ACTIVE' AND w.assigned_site",
        "s.id = w.claimed_by_session_id AND s.connection_state",
    ];

    fn found(source: &str) -> Vec<&'static str> {
        let words = source.split_whitespace().collect::<Vec<_>>().join(" ");
        let flat = words.replace("( ", "(");
        RULES.into_iter().filter(|r| flat.contains(r)).collect()
    }

    fn scan(dir: &Path, seen: &mut usize, bad: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, seen, bad);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("task_sql.rs")
            {
                *seen += 1;
                for rule in found(&std::fs::read_to_string(&path).unwrap()) {
                    bad.push(format!("{}: {rule}", path.display()));
                }
            }
        }
    }

    #[test]
    fn the_rules_about_a_task_are_written_once() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut seen, mut bad) = (0, Vec::new());
        scan(&src, &mut seen, &mut bad);
        assert!(seen > 40, "only {seen} files");
        assert!(
            bad.is_empty(),
            "use crate::task_sql instead:\n{}",
            bad.join("\n")
        );
        // 特征还认得出规则本身：改了写法，这里会先红。
        let here = std::fs::read_to_string(src.join("task_sql.rs")).unwrap();
        let rules = here.split("mod tests").next().unwrap();
        assert_eq!(found(rules).len(), RULES.len() - 1);
        // 以前真有过的两种写法。
        for (sql, rule) in [
            (
                "w.id NOT IN (SELECT work_item_id\n  FROM work_item_shelf",
                1,
            ),
            ("NOT EXISTS (\n  SELECT 1 FROM work_item_relations", 2),
        ] {
            assert_eq!(found(sql), [RULES[rule]]);
        }
    }
}
