//! 服务层写入的捕获（WI-03；ADR-019 §2.1 出口表「服务层写入」、§2.6；规格 §6.1.1）：
//! - 同步中的项目，读返回视图之前、存回执之前都已落账（回执插入时 `sync_dirty` 为空，用库里的探针触发器核对）；
//! - 同 `op_id` 重放拿回原回执，不再产生事务记录；
//! - ④ 的守卫：存回执前的那次 flush 报告投影又变了 → `INTERNAL_ERROR`，整笔回滚（SYNC_FLUSH_ORDER）；
//! - 从未开启同步的项目：同样的写入不产生任何同步状态。

mod support;

#[path = "../../domain/tests/rust_lex/mod.rs"]
mod rust_lex;

use atm_domain::capability::Capability;
use atm_domain::error::ErrorCode;
use atm_domain::work::Operation;
use atm_service::fp::JsValue;
use atm_service::knowledge::{AgentSave, Content, SourceRef, UserSave};
use atm_service::memory::RecordRequest;
use atm_service::receipts::ReceiptScope;
use atm_service::work::Target;
use atm_service::work::{EditFields, PatchItem};
use atm_service::write::{FpInput, Rebind, SessionRef, WriteRequest};
use atm_store::sync::outbox;
use atm_store::sync_hooks;
use serde_json::{Value, json};
use support::*;

const INC: &str = "0123456789abcdef";

/// 本机加入机器空间，项目 PA 开 base。
fn sync_pa(w: &World) {
    w.exec(&format!(
        "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, 'SP', 'pc-000000000001', 2, '{INC}', 1, '0000000000000000', 'ACTIVE', '{T0}');
         INSERT INTO sync_scope VALUES ('PA', 'base');"
    ));
}

/// 探针：回执插入的那一刻还有没落账的标脏，就让这笔写入失败。
fn probe_receipts(w: &World) {
    w.exec(
        "CREATE TRIGGER probe_receipt_after_flush AFTER INSERT ON idempotency_receipts
         WHEN EXISTS (SELECT 1 FROM sync_dirty)
         BEGIN SELECT RAISE(ABORT, 'SYNC_DIRTY_AT_RECEIPT'); END;",
    );
}

fn outbox_ops(w: &World) -> Vec<(String, Value)> {
    let rows: Vec<String> = w
        .svc
        .store()
        .read(|tx| {
            tx.prepare("SELECT tx_json FROM sync_outbox ORDER BY seq")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    rows.iter()
        .flat_map(|j| outbox::wire(j).unwrap().0.ops)
        .map(|o| (o.t, o.id))
        .collect()
}

fn outbox_events(w: &World) -> Vec<String> {
    let rows: Vec<String> = w
        .svc
        .store()
        .read(|tx| {
            tx.prepare("SELECT tx_json FROM sync_outbox ORDER BY seq")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    rows.iter()
        .flat_map(|j| outbox::wire(j).unwrap().0.ev)
        .map(|e| e["type"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_synced_write_is_flushed_before_its_receipt_and_replays_without_new_records() {
    let w = world("sync-capture-receipt");
    sync_pa(&w);
    probe_receipts(&w);
    let target = Target::new("PA", Some("S1"), "op-create");
    let first = w
        .svc
        .create_work_items(&agent(), &target, vec![item("同步的任务")])
        .unwrap();
    let id = first.result["items"][0]["id"].as_str().unwrap().to_owned();
    let key = first.result["items"][0]["key"].as_str().unwrap().to_owned();
    let ops = outbox_ops(&w);
    for t in ["wic", "wis", "wia"] {
        assert!(
            ops.iter().any(|(u, i)| u == t && i == &json!(id)),
            "{t} of the new task in {ops:?}"
        );
    }
    assert!(
        outbox_events(&w).iter().any(|t| t == "work.created"),
        "the event rides along"
    );
    let records = w.count("SELECT count(*) FROM sync_outbox");
    // 同 op_id 重放：原回执，不再产生事务记录。
    let again = w
        .svc
        .create_work_items(&agent(), &target, vec![item("同步的任务")])
        .unwrap();
    assert!(again.replayed);
    assert_eq!(again.result, first.result);
    assert_eq!(w.count("SELECT count(*) FROM sync_outbox"), records);
    // 领取与开始：心跳续租写在 action 之后，④ 的 flush 在回执之前把它落账（探针不报错）。
    w.s1(p(&key, Operation::Claim)).unwrap();
    w.s1(p(&key, Operation::Start)).unwrap();
    assert_eq!(status(&w, &key), "IN_PROGRESS");
    assert_eq!(w.count("SELECT count(*) FROM sync_dirty"), 0);
    assert!(w.count("SELECT count(*) FROM sync_outbox") > records);
    // 随后读取与回执一致（WI-03 没有投影：本机行就是原始值）。
    let read = w.col(&key, "status");
    assert_eq!(read, json!("IN_PROGRESS"));
}

#[test]
fn an_unsynced_project_writes_no_sync_state() {
    let w = world("sync-capture-off");
    probe_receipts(&w);
    let key = w.task("不同步");
    w.s1(p(&key, Operation::Claim)).unwrap();
    w.s1(p(&key, Operation::Start)).unwrap();
    for t in [
        "sync_dirty",
        "sync_outbox",
        "sync_heads",
        "sync_known",
        "sync_streams",
        "sync_space",
    ] {
        assert_eq!(w.count(&format!("SELECT count(*) FROM {t}")), 0, "{t}");
    }
}

/// 评审 R2-P1-01（服务层）：外部工具改了任务标题，Agent 随后只改描述。写入照常成功，但出站整体暂停：发件表不
/// 增加（`work.updated` 的载荷带着当前标题，发出去就泄露了外部修改），暂扣列表里有这个任务与事件。
#[test]
fn an_agent_edit_of_an_externally_changed_task_succeeds_but_is_withheld() {
    let w = world("sync-capture-withheld");
    sync_pa(&w);
    let key = w.task("同步的任务");
    let records = w.count("SELECT count(*) FROM sync_outbox");
    let raw = rusqlite::Connection::open(w.dir.join("atm.sqlite")).unwrap();
    assert!(sync_hooks::of(&raw).is_none());
    raw.execute(
        "UPDATE work_items SET title = '外部标题' WHERE project_id = 'PA' AND title = '同步的任务'",
        [],
    )
    .unwrap();
    drop(raw);
    let v = w.version(&key);
    w.s1(PatchItem {
        edit: EditFields {
            description: Some("本机描述".into()),
            ..EditFields::default()
        },
        ..p(&key, Operation::Edit).version(v)
    })
    .unwrap();
    assert_eq!(w.col(&key, "description"), json!("本机描述"));
    assert_eq!(w.count("SELECT count(*) FROM sync_outbox"), records);
    let held = w
        .svc
        .store()
        .read(|tx| atm_store::sync::withheld(tx))
        .unwrap();
    assert!(held.iter().any(|(_, t, _)| t == "wic"), "{held:?}");
    assert!(held.iter().any(|(_, t, _)| t == "$ev"), "{held:?}");
}

/// 评审 R3-P1-01：外部改了标题之后，Agent 只领取（只改 `wis`，`wic` 不再标脏）、再改负责人。`work.claimed` 等事件
/// 的载荷带着当前标题；出站整体暂停，发件表的 op 和事件里都没有外部标题，被扣的单元与事件都能查到。
#[test]
fn an_agent_status_change_after_an_external_title_change_publishes_neither_op_nor_event() {
    let w = world("sync-capture-withheld-status");
    sync_pa(&w);
    let key = w.task("同步的任务");
    let records = w.count("SELECT count(*) FROM sync_outbox");
    let raw = rusqlite::Connection::open(w.dir.join("atm.sqlite")).unwrap();
    raw.execute(
        "UPDATE work_items SET title = '外部标题' WHERE project_id = 'PA' AND title = '同步的任务'",
        [],
    )
    .unwrap();
    drop(raw);
    w.s1(p(&key, Operation::Claim)).unwrap();
    let v = w.version(&key);
    w.s1(PatchItem {
        edit: EditFields {
            assignee_agent_id: Some(Some("claude".into())),
            ..EditFields::default()
        },
        ..p(&key, Operation::Edit).version(v)
    })
    .unwrap();
    assert_eq!(w.col(&key, "status"), json!("CLAIMED"));
    assert_eq!(w.count("SELECT count(*) FROM sync_outbox"), records);
    let all: Vec<String> = w
        .svc
        .store()
        .read(|tx| {
            tx.prepare("SELECT tx_json FROM sync_outbox")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    assert!(all.iter().all(|j| !j.contains("外部标题")));
    let held = w
        .svc
        .store()
        .read(|tx| atm_store::sync::withheld(tx))
        .unwrap();
    assert!(held.iter().any(|(_, t, _)| t == "wis"), "{held:?}");
    assert!(held.iter().any(|(_, t, _)| t == "$ev"), "{held:?}");
}

/// 评审 R4-P1-01（服务层）：Agent 保存知识时，作者（`publishedBy`）取自它所在项目 PA 的会话。PA 干净时知识照常
/// 发布；PA 有外部修改后，这次知识写入一并暂扣（作者的 `agentId` 来自可能被改过的会话行），暂扣列表里能查到。
#[test]
fn a_knowledge_save_authored_from_a_withheld_project_is_withheld() {
    let w = world("sync-capture-kb");
    sync_pa(&w);
    w.exec("INSERT INTO sync_scope VALUES ('', 'kb')");
    let save = |slug: &str, op: &str| {
        w.svc
            .knowledge_save_agent(
                &agent(),
                "PA",
                "S1",
                AgentSave {
                    content: Content {
                        slug: slug.into(),
                        title: format!("{slug} 的标题"),
                        summary: "摘要".into(),
                        body_markdown: "正文".into(),
                        ..Content::default()
                    },
                    ..AgentSave::default()
                },
                op,
            )
            .unwrap();
    };
    save("clean", "k1");
    assert!(
        outbox_ops(&w)
            .iter()
            .any(|(t, id)| t == "kb" && id == &json!("clean"))
    );
    let records = w.count("SELECT count(*) FROM sync_outbox");
    let raw = rusqlite::Connection::open(w.dir.join("atm.sqlite")).unwrap();
    raw.execute(
        "UPDATE agent_sessions SET agent_id = 'codex' WHERE project_id = 'PA' AND id = 'S1'",
        [],
    )
    .unwrap();
    drop(raw);
    save("tainted", "k2");
    assert_eq!(w.count("SELECT count(*) FROM sync_outbox"), records);
    // 本机照常保存，作者是外部改过的会话值。
    assert!(
        w.scalar("SELECT snapshot FROM knowledge_revisions ORDER BY rowid DESC LIMIT 1")
            .as_str()
            .unwrap()
            .contains("codex")
    );
    let held = w
        .svc
        .store()
        .read(|tx| atm_store::sync::withheld(tx))
        .unwrap();
    assert!(
        held.contains(&(String::new(), "kb".into(), "\"tainted\"".into())),
        "{held:?}"
    );
}

/// 评审 R5-P1-01（服务层），评审给的生产路径：PA 的一条记录被外部改了正文；用户把它预览成知识草稿、按原样保存
/// （用户保存没有 `publishedBy`，只有来源引用）。库里有外部标脏，出站整体暂停（ATM-D-794）：本机照常保存，
/// 发件表不增加，外部正文没有出去，暂停列表里有这条知识。
#[test]
fn a_record_distilled_into_knowledge_while_its_project_is_withheld_is_withheld() {
    let w = world("sync-capture-distill");
    sync_pa(&w);
    w.exec("INSERT INTO sync_scope VALUES ('PA', 'records'); INSERT INTO sync_scope VALUES ('', 'kb');");
    let r = w
        .svc
        .create_record(
            &agent(),
            &w.target(Some("S1")),
            RecordRequest {
                detail: "正文".into(),
                ..RecordRequest::new("DECISION", "用单库", "摘要")
            },
        )
        .unwrap();
    let key = r.result["record"]["key"].as_str().unwrap().to_owned();
    let raw = rusqlite::Connection::open(w.dir.join("atm.sqlite")).unwrap();
    raw.execute(
        "UPDATE records SET detail = '外部正文' WHERE project_id = 'PA' AND title = '用单库'",
        [],
    )
    .unwrap();
    drop(raw);
    let draft = w.svc.preview_record(&user(), "ATM", &key).unwrap();
    assert_eq!(draft["bodyMarkdown"], "外部正文");
    let records = w.count("SELECT count(*) FROM sync_outbox");
    w.svc
        .knowledge_save(
            &user(),
            UserSave {
                content: Content {
                    slug: "distilled".into(),
                    title: draft["title"].as_str().unwrap().into(),
                    summary: draft["summary"].as_str().unwrap().into(),
                    body_markdown: draft["bodyMarkdown"].as_str().unwrap().into(),
                    source_refs: vec![SourceRef {
                        kind: "project_record".into(),
                        reference: key.clone(),
                        source_version: draft["sourceRef"]["sourceVersion"].as_i64(),
                        project_id: draft["sourceRef"]["projectId"].as_str().map(str::to_owned),
                        record_id: draft["sourceRef"]["recordId"].as_str().map(str::to_owned),
                    }],
                    ..Content::default()
                },
                ..UserSave::default()
            },
            "u-distill",
        )
        .unwrap();
    assert_eq!(w.count("SELECT count(*) FROM sync_outbox"), records);
    let all: Vec<String> = w
        .svc
        .store()
        .read(|tx| {
            tx.prepare("SELECT tx_json FROM sync_outbox")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    assert!(all.iter().all(|j| !j.contains("外部正文")));
    let held = w
        .svc
        .store()
        .read(|tx| atm_store::sync::withheld(tx))
        .unwrap();
    assert!(
        held.contains(&(String::new(), "kb".into(), "\"distilled\"".into())),
        "{held:?}"
    );
}

/// 评审 R6-P1-01，用户决定 ATM-D-794（整体暂停）：外部改了 PA 的会话 S1 的作者；Agent 带着 S1 把一条 Quick
/// 晋升到另一个项目 EMP（也在同步）。S1 的作者会被写进 EMP 的任务（`created_by_agent_id`）和事件。按整体暂停，
/// 库里有外部标脏，什么都不发：本机照常晋升，发件表不增加，外部作者没有出去，EMP 写过的任务留标脏；
/// `sync_paused` 为真。
#[test]
fn a_quick_promoted_into_another_project_while_paused_publishes_nothing() {
    let w = world("sync-capture-quick");
    sync_pa(&w);
    w.exec("INSERT INTO sync_scope VALUES ('PE', 'base')");
    let quick = w
        .svc
        .quick_create(
            &user(),
            atm_service::quick::QuickCreateRequest {
                title: "晋升".into(),
                ..Default::default()
            },
            "q1",
        )
        .unwrap()
        .result["quick"]
        .clone();
    assert!(!w.svc.sync_paused(&user()).unwrap());
    let records = w.count("SELECT count(*) FROM sync_outbox");
    let raw = rusqlite::Connection::open(w.dir.join("atm.sqlite")).unwrap();
    raw.execute(
        "UPDATE agent_sessions SET agent_id = 'codex' WHERE project_id = 'PA' AND id = 'S1'",
        [],
    )
    .unwrap();
    drop(raw);
    assert!(w.svc.sync_paused(&user()).unwrap());
    w.svc
        .quick_promote(
            &agent(),
            quick["key"].as_str().unwrap(),
            atm_service::quick::QuickPromoteRequest {
                expected_version: quick["version"].as_i64().unwrap(),
                target_project: Some("EMP".into()),
                session: Some("S1".into()),
                ..Default::default()
            },
            "p1",
        )
        .unwrap();
    let author: String = w
        .svc
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT created_by_agent_id FROM work_items WHERE project_id = 'PE' AND source_quick_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(author, "codex", "the external author reached EMP locally");
    assert_eq!(w.count("SELECT count(*) FROM sync_outbox"), records);
    let held = w
        .svc
        .store()
        .read(|tx| atm_store::sync::withheld(tx))
        .unwrap();
    assert!(
        held.iter().any(|(p, t, _)| p == "PE" && t == "wic"),
        "{held:?}"
    );
}

/// 一次直接走 `Service::write` 的写入：action 改一个复制列，`settle_in_action` 决定它自己落不落账。
fn raw_write(
    w: &World,
    op: &str,
    title: &str,
    settle_in_action: bool,
) -> Result<(), atm_domain::error::DomainError> {
    let title = title.to_owned();
    let fp: FpInput = Box::new(|_, _, _| Some(JsValue::object([("t", JsValue::str("x"))])));
    let req = WriteRequest {
        capability: Capability::RecordCreate,
        operation: Capability::RecordCreate.as_str(),
        op_id: op.to_owned(),
        scope: ReceiptScope::project("PA"),
        session: Some(SessionRef {
            project_id: "PA".into(),
            session_id: "S1".into(),
        }),
        actor: None,
        expected_generation: None,
        fingerprint: fp,
        compat_v1: None,
        replay_guard: None,
        prepare: None,
        rebind: Rebind::Create,
    };
    w.svc
        .write(&agent(), req, move |tx, _| {
            tx.execute(
                "UPDATE objectives SET title = ?1 WHERE project_id = 'PA' AND id = 'O1'",
                [&title],
            )
            .map_err(|e| {
                atm_domain::error::DomainError::new(ErrorCode::INTERNAL_ERROR, e.to_string())
            })?;
            if settle_in_action {
                atm_store::sync::settle(tx).map_err(|e| {
                    atm_domain::error::DomainError::new(ErrorCode::INTERNAL_ERROR, e.to_string())
                })?;
            }
            Ok(json!({ "ok": true }))
        })
        .map(|_| ())
}

#[test]
fn a_projection_change_after_the_view_rolls_the_write_back() {
    fn always(
        _: &rusqlite::Connection,
        touched: &[atm_store::sync::Touched],
    ) -> rusqlite::Result<bool> {
        Ok(!touched.is_empty())
    }
    let w = world("sync-capture-order");
    sync_pa(&w);
    // 写连接上装一个「捕获到任何东西都算投影变了」的投影函数（WI-05 之前没有投影，这里替它）。
    w.svc
        .store()
        .write(|tx| {
            sync_hooks::of(tx).unwrap().set_projector(Some(always));
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
    // action 在读视图（settle）之后没有再写：④ 的 flush 什么都没捕获，照常提交。
    raw_write(&w, "op-ok", "落账了", true).unwrap();
    assert_eq!(
        w.scalar("SELECT title FROM objectives WHERE project_id = 'PA' AND id = 'O1'"),
        json!("落账了")
    );
    let records = w.count("SELECT count(*) FROM sync_outbox");
    // action 写了复制列却没在返回前落账：④ 的 flush 捕获到它、投影报告变化 → INTERNAL_ERROR，整笔回滚。
    let e = raw_write(&w, "op-late", "晚了", false).unwrap_err();
    assert_eq!(e.code, ErrorCode::INTERNAL_ERROR);
    // 诊断原因在只给界面与诊断的子码里；Agent 能看到的消息与 details 不带细节。
    assert_eq!(e.reason, Some("SYNC_FLUSH_ORDER"));
    assert_eq!(e.message, "服务内部错误");
    assert!(e.details.is_empty(), "{:?}", e.details);
    assert_eq!(e.committed, Some(atm_domain::error::Committed::No));
    assert_eq!(
        w.scalar("SELECT title FROM objectives WHERE project_id = 'PA' AND id = 'O1'"),
        json!("落账了")
    );
    assert_eq!(w.count("SELECT count(*) FROM sync_outbox"), records);
    assert_eq!(
        w.count("SELECT count(*) FROM idempotency_receipts WHERE op_id = 'op-late'"),
        0,
        "no receipt for a rolled-back write"
    );
    w.svc
        .store()
        .write(|tx| {
            sync_hooks::of(tx).unwrap().set_projector(None);
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
}

/// 生产代码只留代码：注释、字符串换成空格（WI-01 守卫的词法切分），注释里的同名文字不算（评审 R1-P2-01）。
fn source(rel: &str) -> String {
    let text = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel))
        .unwrap();
    let b: Vec<char> = rust_lex::production_text(&text).chars().collect();
    let kinds = rust_lex::classify(&b);
    rust_lex::skeleton(&b, &kinds).into_iter().collect()
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}

/// 函数 `name` 的正文（从签名到第一个与签名同缩进的 `}`）。
fn body<'a>(text: &'a str, signature: &str) -> &'a str {
    let start = text
        .find(signature)
        .unwrap_or_else(|| panic!("{signature}"));
    let indent = text[..start].rsplit('\n').next().unwrap().len();
    let close = format!("\n{}}}", " ".repeat(indent));
    let end = text[start..].find(&close).map_or(text.len(), |e| start + e);
    &text[start..end]
}

/// 文本里每一次 `hydrated(` 调用（不含 `fn hydrated(` 定义）：返回调用次数，和所在函数里调用之前没有
/// `sync::settle(` 的那些（行号从 1 起）。
fn unsettled_reads(code: &str) -> (usize, Vec<usize>) {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let (mut calls, mut problems) = (0, Vec::new());
    let mut at = 0;
    while let Some(found) = code[at..].find("hydrated") {
        let pos = at + found;
        at = pos + "hydrated".len();
        let before = code[..pos].chars().next_back();
        let after = code[at..].trim_start();
        if before.is_some_and(ident) || !after.starts_with('(') {
            continue;
        }
        let head = code[..pos].trim_end();
        if head.ends_with("fn") {
            continue;
        }
        calls += 1;
        let start = fn_start(&code[..pos]);
        if !code[start..pos].contains("sync::settle(") {
            problems.push(code[..pos].matches('\n').count() + 1);
        }
    }
    (calls, problems)
}

/// `text` 末尾所在函数的开始位置（最后一个 `fn 名字` 的位置）。
fn fn_start(text: &str) -> usize {
    let mut at = text.len();
    while let Some(found) = text[..at].rfind("fn ") {
        let ok = found == 0
            || !text[..found]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if ok
            && text[found + 3..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
        {
            return found;
        }
        at = found;
    }
    0
}

/// 阳性对照：逐个调用检查认得出「后面又加了一条没 settle 的读取」与 settle 在读取之后。
#[test]
fn the_hydrated_guard_checks_every_call_in_its_own_function() {
    let ok = "fn a(w: &W) {\n    atm_store::sync::settle(w.tx)?;\n    crate::ui::hydrated(w.tx, 1);\n    hydrated (w.tx, 2);\n}\n";
    assert_eq!(unsettled_reads(ok), (2, vec![]));
    let later = format!("{ok}fn b(w: &W) {{\n    crate::ui::hydrated(w.tx, 3);\n}}\n");
    assert_eq!(unsettled_reads(&later), (3, vec![7]));
    let after = "fn c(w: &W) {\n    hydrated(w.tx, 1);\n    atm_store::sync::settle(w.tx)?;\n}\npub(crate) fn hydrated(x: u8) {}\n";
    assert_eq!(unsettled_reads(after), (1, vec![2]));
}

/// R6-P2-01 的顺序（规格 §6.1.1）：`Work::view` 一开头就 settle；写入流水线里 ④ 的 flush 在心跳之后、
/// 回执之前。顺序被改动（或删掉）时变红；运行时的探针见上面的用例。
#[test]
fn the_view_settles_first_and_the_pipeline_flushes_between_heartbeat_and_receipt() {
    let core = source("src/work/core.rs");
    let view = body(&core, "pub fn view(&self, id: &str)");
    let first_statement = view
        .lines()
        .find(|l| l.trim_start().starts_with(|c: char| c.is_alphabetic()) && !l.contains("pub fn"))
        .unwrap();
    assert!(
        first_statement.contains("sync::settle(self.tx)"),
        "Work::view starts with settle: {first_statement}"
    );
    // 不经过 Work::view、直接读 hydrated 视图的回执（建任务、patch）：读之前同样先 settle。
    // 生产代码里每一次 `hydrated(` 调用（不论写成 `crate::ui::hydrated(` 还是 `use` 之后的 `hydrated(`），
    // 所在函数里调用之前都要有 settle（评审 R2-P2-02：逐个调用检查，不是每个文件比一次位置）。
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut hydrating = Vec::new();
    for entry in walk(&root.join("src")) {
        let rel = entry
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let code = source(&rel);
        let (calls, problems) = unsettled_reads(&code);
        assert!(problems.is_empty(), "{rel}: {problems:?}");
        if calls > 0 {
            hydrating.push(rel);
        }
    }
    hydrating.sort();
    assert_eq!(
        hydrating,
        [
            "src/work/assign.rs",
            "src/work/create.rs",
            "src/work/patch.rs",
            "src/work/reply.rs",
            "src/work/shelf.rs"
        ]
    );
    let write = source("src/write.rs");
    let run = body(&write, "fn run<A>(");
    let at = |needle: &str| {
        run.find(needle)
            .unwrap_or_else(|| panic!("{needle} in run"))
    };
    let action = at("let result = action(tx, &ctx)?;");
    let heartbeat = at("rebind::heartbeat(");
    let flush = at("atm_store::sync::flush(tx)");
    let receipt = at("receipts::insert(");
    assert!(action < heartbeat && heartbeat < flush && flush < receipt);
}
