//! 服务没在服务时窗口得到什么：接不了请求的回答，恢复页要的备份列表。Windows 与 macOS 的宿主共用这一份。

use std::time::Duration;

use atm_store::recover::Candidate;
use serde_json::{Value, json};

use crate::i18n;

/// The published database could not be read (07 S5'): look again after these waits before telling
/// the user to restore. Another program (antivirus, backup software) may hold the file for a moment;
/// a damaged database stays damaged, so a few seconds are all this costs.
const DAMAGED_RETRY: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(5)];

/// 宿主眼里服务走到了哪一步：只用来决定要服务的界面调用怎么答。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    LegacyData,
    Unavailable,
    Damaged,
    /// `open`：入口还开着。
    Serving {
        open: bool,
    },
}

/// 服务接不了时，要服务的界面调用得到什么（07 §7）。`None`：还在启动（先排队）或在服务。
pub fn unavailable_in(phase: Phase) -> Option<(&'static str, &'static str)> {
    match phase {
        Phase::Starting | Phase::Serving { open: true } => None,
        Phase::LegacyData => Some(("LEGACY_DATA_ONLY", i18n::BRIDGE_LEGACY_DATA.get())),
        Phase::Unavailable | Phase::Serving { open: false } => Some((
            "SERVICE_UNAVAILABLE",
            i18n::BRIDGE_SERVICE_UNAVAILABLE.get(),
        )),
        Phase::Damaged => Some(("DATABASE_DAMAGED", i18n::BRIDGE_DATABASE_DAMAGED.get())),
    }
}

/// The Damaged page's `backups` and `backupsError` (W8h): both null while the list is still being checked.
pub fn damaged_backups(listed: Option<&Result<Vec<Candidate>, String>>) -> (Value, Value) {
    match listed {
        None => (Value::Null, Value::Null),
        Some(Err(e)) => (Value::Null, json!(e)),
        Some(Ok(list)) => (
            list.iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "kind": c.kind,
                        "createdAt": c.created_at,
                        "status": if c.problem.is_none() { "USABLE" } else { "UNUSABLE" },
                        "problem": c.problem,
                    })
                })
                .collect(),
            Value::Null,
        ),
    }
}

/// The wait before the next look at an unreadable database (counting it in `attempts`), or `None` once
/// the user has to act.
pub fn damaged_retry(attempts: &mut usize) -> Option<Duration> {
    let wait = DAMAGED_RETRY.get(*attempts).copied()?;
    *attempts += 1;
    Some(wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_service_answers_every_call_and_starting_queues_them() {
        let code = |phase| unavailable_in(phase).map(|(code, _)| code);
        assert_eq!(code(Phase::LegacyData), Some("LEGACY_DATA_ONLY"));
        assert_eq!(code(Phase::Unavailable), Some("SERVICE_UNAVAILABLE"));
        // 入口撤下了：不能当成还在服务。
        assert_eq!(
            code(Phase::Serving { open: false }),
            Some("SERVICE_UNAVAILABLE")
        );
        // 库读不出：等恢复，不排队（排着也等不到服务）。
        assert_eq!(code(Phase::Damaged), Some("DATABASE_DAMAGED"));
        assert_eq!(code(Phase::Starting), None);
        assert_eq!(code(Phase::Serving { open: true }), None);
    }

    /// 库读不出时先再看两次（2 s、5 s），之后才停下等用户恢复。
    #[test]
    fn an_unreadable_database_is_looked_at_twice_more_before_the_user_is_asked() {
        let mut attempts = 0;
        assert_eq!(damaged_retry(&mut attempts), Some(Duration::from_secs(2)));
        assert_eq!(damaged_retry(&mut attempts), Some(Duration::from_secs(5)));
        assert_eq!(damaged_retry(&mut attempts), None);
        assert_eq!(damaged_retry(&mut attempts), None);
        assert_eq!(attempts, 2);
    }

    /// 恢复页的备份列表（W8h）：还在核对时两项都是 null；列不出时给原因；列出来时每份带能不能用和问题。
    #[test]
    fn the_damaged_page_lists_each_backup_with_whether_it_can_be_used() {
        assert_eq!(damaged_backups(None), (Value::Null, Value::Null));
        assert_eq!(
            damaged_backups(Some(&Err("io: denied".into()))),
            (Value::Null, json!("io: denied"))
        );
        let listed = Ok(vec![
            Candidate {
                id: "B2".into(),
                kind: "DAILY".into(),
                created_at: "2026-10-13T00:00:00.000Z".into(),
                problem: None,
            },
            Candidate {
                id: "B1".into(),
                kind: "MANUAL".into(),
                created_at: "2026-10-12T00:00:00.000Z".into(),
                problem: Some("hash mismatch".into()),
            },
        ]);
        assert_eq!(
            damaged_backups(Some(&listed)),
            (
                json!([
                    {"id": "B2", "kind": "DAILY", "createdAt": "2026-10-13T00:00:00.000Z", "status": "USABLE", "problem": null},
                    {"id": "B1", "kind": "MANUAL", "createdAt": "2026-10-12T00:00:00.000Z", "status": "UNUSABLE", "problem": "hash mismatch"},
                ]),
                Value::Null
            )
        );
    }
}
