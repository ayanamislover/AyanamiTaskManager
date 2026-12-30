//! 事件的可读呈现（2.x `event-presentation.ts`）：delta、操作追踪、W-104 的最近变化共用。

use serde_json::{Map, Value};

fn title_of(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "agent.joined" => "Agent 加入",
        "agent.resumed" => "Agent 接回会话",
        "agent.left" => "Agent 离开",
        "agent.force_closed" => "Agent 会话关闭",
        "agent.recovered_stale" => "回收过期 Agent 声明",
        "agent.git_context.updated" => "刷新 Git 上下文",
        "backup.created" => "创建备份",
        "backup.failed" => "备份失败",
        "backup.restored" => "恢复备份",
        "checklist.batch_updated" => "批量更新验收清单",
        "checklist.updated" => "更新验收清单",
        "milestone.created" => "创建里程碑",
        "objective.created" => "创建目标",
        "project.creating" => "开始创建项目",
        "project.created" => "创建项目",
        "project.path.attached" => "关联项目路径",
        "project.update.drafted" => "草拟项目摘要",
        "project.update.published" => "发布项目摘要",
        "project.archived" => "归档项目",
        "project.renamed" => "项目改名",
        "project.restored" => "恢复项目",
        "project.restore_requested" => "请求恢复项目",
        "project.restore_approved" => "授权恢复项目",
        "project.restore_rejected" => "拒绝恢复项目",
        "project.trashed" => "移入回收站",
        "record.created" => "新增记录",
        "setting.updated" => "更新设置",
        "quick.created" => "创建临时任务",
        "quick.updated" => "更新临时任务",
        "quick.promoted" => "提升为项目任务",
        "work.assigned" => "指定电脑",
        "work.blocked" => "任务受阻",
        "work.cancelled" => "取消任务",
        "work.claimed" => "领取任务",
        "work.completed" => "完成任务",
        "work.due" => "搁置的任务到日子了",
        "work.created" => "创建任务",
        "work.moved" => "移动任务",
        "work.progressed" => "更新任务进度",
        "work.readied" => "任务就绪",
        "work.relations_changed" => "调整任务关系",
        "work.released" => "释放任务",
        "work.reopened" => "重新打开任务",
        "work.replied" => "回复 Agent",
        "work.shelved" => "搁置任务",
        "work.started" => "开始任务",
        "work.unshelved" => "取消搁置",
        "work.updated" => "更新任务",
        "work.verification_requested" => "请求任务验收",
        "work.waiting" => "任务进入等待",
        "import.agenttask.applied" => "导入 AgentTask",
        _ => return None,
    })
}

fn fallback_title(kind: &str) -> String {
    title_of(kind).map_or_else(
        || {
            kind.split('.')
                .filter(|p| !p.is_empty())
                .map(|p| {
                    let mut c = p.chars();
                    c.next()
                        .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
                })
                .collect::<Vec<_>>()
                .join(" ")
        },
        str::to_owned,
    )
}

/// JS `typeof v === "string" && v.trim() ? v.trim() : null`（JS trim 的空白集合）。
fn text<'a>(payload: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(atm_domain::text::js_trim)
        .filter(|s| !s.is_empty())
}

fn js_number(v: &Value) -> Option<String> {
    let n = v.as_f64().filter(|f| f.is_finite())?;
    Some(atm_store::jsjson::number_to_string(n))
}

fn percent(v: Option<&Value>) -> Option<String> {
    v.and_then(js_number).map(|n| format!("{n}%"))
}

fn work_detail(kind: &str, key: &str, payload: &Map<String, Value>) -> String {
    let title = text(payload, "title").or_else(|| text(payload, "taskTitle"));
    let label = title.map_or_else(|| key.to_owned(), |t| format!("{key}「{t}」"));
    let status = text(payload, "status");
    let summary = text(payload, "summary");
    let operation = text(payload, "operation");
    let colon = |s: Option<&str>| s.map_or_else(String::new, |s| format!("：{s}"));
    match kind {
        "work.created" => format!(
            "创建任务 {label}{}",
            status.map_or_else(String::new, |s| format!("，初始状态 {s}"))
        ),
        "work.progressed" | "work.blocked" => {
            let from = percent(payload.get("from"));
            let to = percent(payload.get("to"));
            let progress = if from.is_some() || to.is_some() {
                format!(
                    "（{} → {}）",
                    from.as_deref().unwrap_or("—"),
                    to.as_deref().unwrap_or("—")
                )
            } else {
                String::new()
            };
            format!("{label} 更新进度{progress}{}", colon(summary))
        }
        "work.completed" => format!("完成任务 {label}"),
        "work.started" => format!("开始执行 {label}"),
        "work.claimed" => format!("领取任务 {label}"),
        "work.released" => format!("释放任务 {label}"),
        "work.verification_requested" => format!("请求验收 {label}"),
        "work.waiting" => format!("{label} 进入等待{}", colon(summary)),
        "work.cancelled" => format!("取消任务 {label}"),
        "work.reopened" => format!("重新打开 {label}"),
        "work.replied" => format!("回复 {label}{}", colon(summary)),
        "work.shelved" if payload.get("auto") == Some(&Value::Bool(true)) => format!(
            "自动搁置 {} 个 {} 天没动过的任务",
            payload.get("count").and_then(Value::as_i64).unwrap_or(0),
            payload.get("days").and_then(Value::as_i64).unwrap_or(0)
        ),
        "work.shelved" => match payload.get("until").and_then(Value::as_str) {
            Some(until) => format!("搁置 {label}，到 {until}"),
            None => format!("搁置 {label}"),
        },
        "work.due" if payload.contains_key("key") => format!("{label} 到日子了，已恢复"),
        "work.due" => format!(
            "{} 个搁置的任务到日子了，已恢复",
            payload.get("count").and_then(Value::as_i64).unwrap_or(0)
        ),
        "work.unshelved" => format!("取消搁置 {label}"),
        "work.assigned" => match text(payload, "toName") {
            Some(name) => format!("把 {label} 交给 {name}"),
            None => format!("{label} 不再指定电脑"),
        },
        "work.moved" => format!("移动任务 {label}"),
        "work.readied" => format!("{label} 从待办转为就绪"),
        "work.relations_changed" => {
            let relations = payload.get("relations").and_then(Value::as_object);
            let mut parts = Vec::new();
            if let Some(deps) = relations
                .and_then(|r| r.get("dependsOn"))
                .and_then(Value::as_array)
            {
                let list: Vec<String> = deps
                    .iter()
                    .map(|d| d.as_str().map_or_else(|| d.to_string(), str::to_owned))
                    .collect();
                parts.push(format!(
                    "前置依赖 {}",
                    if list.is_empty() {
                        "清空".to_owned()
                    } else {
                        list.join("、")
                    }
                ));
            }
            if let Some(from) = relations.and_then(|r| r.get("discoveredFrom")) {
                let source = from
                    .as_str()
                    .map(atm_domain::text::js_trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("解除");
                parts.push(format!("来源 {source}"));
            }
            format!(
                "调整 {label} 的关系{}",
                if parts.is_empty() {
                    String::new()
                } else {
                    format!("：{}", parts.join("；"))
                }
            )
        }
        _ => format!(
            "{label}{}{}{}",
            operation.map_or_else(String::new, |o| format!("（{o}）")),
            status.map_or_else(String::new, |s| format!("，状态 {s}")),
            colon(summary)
        ),
    }
}

fn detail_for(kind: &str, actor: &str, payload: &Map<String, Value>, key: &str) -> String {
    if kind.starts_with("work.") {
        return work_detail(kind, key, payload);
    }
    let pick = |k: &str| text(payload, k);
    let agent = || pick("agentId").map_or_else(|| actor.to_owned(), str::to_owned);
    match kind {
        "record.created" => {
            let decision = pick("kind") == Some("DECISION");
            format!(
                "{} {key}{}{}",
                if decision {
                    "记录决策"
                } else {
                    "新增记录"
                },
                pick("title").map_or_else(String::new, |t| format!("「{t}」")),
                pick("summary").map_or_else(String::new, |s| format!("：{s}"))
            )
        }
        "project.update.published" | "project.update.drafted" => pick("summary")
            .map_or_else(|| "项目摘要已更新".to_owned(), |s| format!("项目摘要：{s}")),
        "checklist.updated" => format!(
            "验收清单{}{}",
            pick("taskKey").map_or_else(String::new, |k| format!("（{k}）")),
            pick("status").map_or_else(|| "已更新".to_owned(), |s| format!("状态变为 {s}"))
        ),
        "checklist.batch_updated" => {
            let task = pick("taskKey").unwrap_or(key);
            let count = payload.get("items").and_then(Value::as_array).map(Vec::len);
            format!(
                "批量更新验收清单{}{}",
                if task.is_empty() {
                    String::new()
                } else {
                    format!("（{task}）")
                },
                count.map_or_else(String::new, |c| format!("：{c} 项"))
            )
        }
        "agent.joined" => format!(
            "{} 加入{}",
            agent(),
            pick("role").map_or_else(String::new, |r| format!("（{r}）"))
        ),
        "agent.left" | "agent.force_closed" => format!(
            "{} 结束会话{}",
            agent(),
            pick("summary").map_or_else(String::new, |s| format!("：{s}"))
        ),
        "agent.git_context.updated" => {
            let dirty = payload.get("dirty").and_then(Value::as_bool);
            format!(
                "{} 的 Git 上下文{}{}{}",
                agent(),
                pick("branch").map_or_else(String::new, |b| format!("：分支 {b}")),
                pick("head").map_or_else(String::new, |h| format!(
                    "，HEAD {}",
                    super::codec::utf16_prefix(h, 8)
                )),
                match dirty {
                    None => "",
                    Some(true) => "，工作区有改动",
                    Some(false) => "，工作区干净",
                }
            )
        }
        _ if kind.starts_with("backup.") => format!(
            "{}备份{}{}",
            pick("scope").map_or_else(String::new, |s| format!("{s} ")),
            pick("reason").map_or_else(String::new, |r| format!("（{r}）")),
            pick("code").map_or_else(String::new, |c| format!("：{c}"))
        ),
        "objective.created" | "milestone.created" => format!(
            "{}{}",
            fallback_title(kind),
            pick("title").map_or_else(String::new, |t| format!("「{t}」"))
        ),
        _ => pick("summary")
            .or_else(|| pick("title"))
            .or_else(|| pick("name"))
            .map_or_else(
                || {
                    format!(
                        "{}{}",
                        fallback_title(kind),
                        if key.is_empty() {
                            String::new()
                        } else {
                            format!("（{key}）")
                        }
                    )
                },
                str::to_owned,
            ),
    }
}

/// 呈现结果：`(key, actor, title, detail)`；summary 与 detail 相同。
pub(crate) struct Presented {
    pub key: Option<String>,
    pub actor: String,
    pub title: String,
    pub detail: String,
}

pub(crate) fn present(
    kind: &str,
    aggregate_id: Option<&str>,
    actor: Option<&str>,
    payload: &Map<String, Value>,
) -> Presented {
    let aggregate = aggregate_id
        .map(atm_domain::text::js_trim)
        .filter(|s| !s.is_empty());
    let key = text(payload, "key").or(aggregate).map(str::to_owned);
    let actor = actor
        .map(atm_domain::text::js_trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("SYSTEM")
        .to_owned();
    let title = if kind == "record.created" && text(payload, "kind") == Some("DECISION") {
        "记录决策".to_owned()
    } else {
        fallback_title(kind)
    };
    let detail = detail_for(kind, &actor, payload, key.as_deref().unwrap_or_default());
    Presented {
        key,
        actor,
        title,
        detail,
    }
}

/// 界面拼正文用的结构化字段（ATM-T-1240，ADR-018 第 4 节）：[`present`] 读到的 payload 字段，按它的口径
/// 归一（JS trim 后非空的字符串、有限的数字），没有的不写。英文界面按 `type` 与这些字段从目录拼句子，
/// 任务标题、Agent 写的说明原样带出；中文界面照旧显示 `detail`。
///
/// **只进界面应答**（`ui_events`、总览的 `feed_rows`）：Agent 的 delta 与事件页不带它
/// （`http/tests/timeline_equivalence.rs` 逐字节钉住）。
pub(crate) fn facts(kind: &str, actor: &str, payload: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    let mut put = |name: &str, value: Option<&str>| {
        if let Some(v) = value {
            out.insert(name.into(), Value::String(v.to_owned()));
        }
    };
    if kind.starts_with("work.") {
        put(
            "title",
            text(payload, "title").or_else(|| text(payload, "taskTitle")),
        );
        put("operation", text(payload, "operation"));
    } else {
        put("title", text(payload, "title"));
        put("name", text(payload, "name"));
        put("kind", text(payload, "kind"));
        put("taskKey", text(payload, "taskKey"));
        put("role", text(payload, "role"));
        put("branch", text(payload, "branch"));
        put(
            "head",
            text(payload, "head").map(|h| super::codec::utf16_prefix(h, 8)),
        );
        put("scope", text(payload, "scope"));
        put("reason", text(payload, "reason"));
        put("code", text(payload, "code"));
        if kind.starts_with("agent.") {
            put("agent", Some(text(payload, "agentId").unwrap_or(actor)));
        }
    }
    put("status", text(payload, "status"));
    put("summary", text(payload, "summary"));
    let finite = |k: &str| {
        payload
            .get(k)
            .and_then(Value::as_f64)
            .filter(|f| f.is_finite())
    };
    for k in ["from", "to"] {
        if kind.starts_with("work.")
            && let Some(n) = finite(k)
        {
            out.insert(k.into(), Value::from(n));
        }
    }
    // 自动搁置：一条事件说一批（ATM-T-1336）。
    if kind == "work.shelved" && payload.get("auto") == Some(&Value::Bool(true)) {
        out.insert("auto".into(), Value::Bool(true));
        if let Some(n) = payload.get("count").and_then(Value::as_i64) {
            out.insert("count".into(), Value::from(n));
        }
    }
    // 搁到哪天、到日子回来几个（ATM-T-1348）。
    if kind == "work.shelved"
        && let Some(until) = payload.get("until").and_then(Value::as_str)
    {
        out.insert("until".into(), Value::from(until));
    }
    if kind == "work.assigned"
        && let Some(name) = text(payload, "toName")
    {
        out.insert("toName".into(), Value::from(name));
    }
    if kind == "work.due"
        && let Some(n) = payload.get("count").and_then(Value::as_i64)
    {
        out.insert("count".into(), Value::from(n));
    }
    if let Some(dirty) = payload.get("dirty").and_then(Value::as_bool) {
        out.insert("dirty".into(), Value::Bool(dirty));
    }
    if let Some(items) = payload.get("items").and_then(Value::as_array) {
        out.insert("itemCount".into(), Value::from(items.len()));
    }
    if kind.starts_with("work.")
        && let Some(relations) = payload.get("relations").and_then(Value::as_object)
    {
        let mut r = Map::new();
        if let Some(deps) = relations.get("dependsOn").and_then(Value::as_array) {
            let list: Vec<Value> = deps
                .iter()
                .map(|d| Value::String(d.as_str().map_or_else(|| d.to_string(), str::to_owned)))
                .collect();
            r.insert("dependsOn".into(), Value::Array(list));
        }
        if let Some(from) = relations.get("discoveredFrom") {
            let source = from
                .as_str()
                .map(atm_domain::text::js_trim)
                .filter(|s| !s.is_empty());
            r.insert(
                "discoveredFrom".into(),
                source.map_or(Value::Null, |s| Value::String(s.to_owned())),
            );
        }
        out.insert("relations".into(), Value::Object(r));
    }
    super::codec::jsify(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p(kind: &str, payload: Value) -> Presented {
        present(
            kind,
            Some("AGG"),
            Some("claude"),
            payload.as_object().unwrap(),
        )
    }

    #[test]
    fn shelving_assigning_and_replies_read_as_sentences() {
        let auto = json!({ "auto": true, "count": 12, "days": 30 });
        let e = p("work.shelved", auto.clone());
        assert_eq!(e.detail, "自动搁置 12 个 30 天没动过的任务");
        assert_eq!(
            facts("work.shelved", "SYSTEM", auto.as_object().unwrap()),
            json!({ "auto": true, "count": 12 })
        );
        let one = json!({ "key": "ATM-T-1", "title": "一", "count": 3 });
        assert_eq!(p("work.shelved", one.clone()).detail, "搁置 ATM-T-1「一」");
        assert_eq!(
            p("work.unshelved", one.clone()).detail,
            "取消搁置 ATM-T-1「一」"
        );
        assert_eq!(p("work.due", one).detail, "ATM-T-1「一」 到日子了，已恢复");
        let dated = json!({ "key": "ATM-T-1", "title": "一", "count": 1, "until": "2027-01-02" });
        assert_eq!(
            p("work.shelved", dated.clone()).detail,
            "搁置 ATM-T-1「一」，到 2027-01-02"
        );
        assert_eq!(
            facts("work.shelved", "claude", dated.as_object().unwrap())["until"],
            "2027-01-02"
        );
        let many = json!({ "count": 4, "items": [{ "key": "ATM-T-1", "title": "一" }] });
        assert_eq!(
            p("work.due", many.clone()).detail,
            "4 个搁置的任务到日子了，已恢复"
        );
        assert_eq!(
            facts("work.due", "SYSTEM", many.as_object().unwrap())["count"],
            4
        );
        let given = json!({ "key": "ATM-T-1", "title": "一", "toSite": 1, "toName": "mac-mini" });
        assert_eq!(
            p("work.assigned", given.clone()).detail,
            "把 ATM-T-1「一」 交给 mac-mini"
        );
        assert_eq!(
            facts("work.assigned", "claude", given.as_object().unwrap()),
            json!({ "title": "一", "toName": "mac-mini" })
        );
        let cleared = json!({ "key": "ATM-T-1", "title": "一", "toSite": null, "toName": null });
        assert_eq!(
            p("work.assigned", cleared).detail,
            "ATM-T-1「一」 不再指定电脑"
        );
        let reply = json!({ "key": "ATM-T-1", "title": "一", "summary": "用方案二" });
        assert_eq!(
            p("work.replied", reply).detail,
            "回复 ATM-T-1「一」：用方案二"
        );
    }

    #[test]
    fn work_and_record_details() {
        let e = p(
            "work.progressed",
            json!({ "key": "ATM-T-0001", "title": "一", "from": 40.0, "to": 50, "summary": "做了" }),
        );
        assert_eq!(e.detail, "ATM-T-0001「一」 更新进度（40% → 50%）：做了");
        assert_eq!(e.title, "更新任务进度");
        let e = p(
            "record.created",
            json!({ "key": "ATM-D-001", "kind": "DECISION", "title": "选" }),
        );
        assert_eq!(
            (e.title.as_str(), e.detail.as_str()),
            ("记录决策", "记录决策 ATM-D-001「选」")
        );
        let e = p(
            "work.relations_changed",
            json!({ "key": "K", "relations": { "dependsOn": [] } }),
        );
        assert_eq!(e.detail, "调整 K 的关系：前置依赖 清空");
    }

    /// `facts` 按 `present` 的口径取字段：任务事件的标题可以来自 `taskTitle`，空白不算，数字转成 JS 的写法。
    #[test]
    fn facts_follow_what_present_reads() {
        let f = |kind: &str, payload: Value| facts(kind, "claude", payload.as_object().unwrap());
        assert_eq!(
            f(
                "work.blocked",
                json!({ "taskTitle": " 一 ", "summary": "  ", "from": 1.5, "to": "x" })
            ),
            json!({ "title": "一", "from": 1.5 })
        );
        assert_eq!(
            f(
                "checklist.batch_updated",
                json!({ "taskKey": "K", "items": [1, 2] })
            ),
            json!({ "taskKey": "K", "itemCount": 2 })
        );
        assert_eq!(
            f(
                "backup.failed",
                json!({ "scope": "PROJECT", "code": "IO", "from": 3 })
            ),
            json!({ "scope": "PROJECT", "code": "IO" })
        );
        assert_eq!(
            f("agent.left", json!({ "summary": "收工" })),
            json!({ "agent": "claude", "summary": "收工" })
        );
    }

    #[test]
    fn fallbacks() {
        let e = present("custom.thing_done", None, None, &Map::new());
        assert_eq!((e.key, e.actor.as_str()), (None, "SYSTEM"));
        assert_eq!(e.detail, "Custom Thing_done");
        let e = p(
            "agent.joined",
            json!({ "agentId": "codex", "role": "REVIEWER" }),
        );
        assert_eq!(e.detail, "codex 加入（REVIEWER）");
        assert_eq!(e.key.as_deref(), Some("AGG"));
    }
}
