//! 应用器收到的知识（WI-04 第 1 轮评审 R1-1、R1-2）：经同步落进来的知识，之后走服务入口照常编辑、分页读取。
//! 两个世界各自是一台机器（加入同一个空间、不同 site、知识库在捕获），一台发件表里的记录原样交给另一台的应用器。

mod support;

use atm_domain::error::{DomainError, ErrorCode};
use atm_service::knowledge::{Content, UserSave};
use atm_service::read::{KnowledgeGetRequest, KnowledgeSearchRequest};
use atm_store::sync::apply::{self, Ctx, Incoming, Report};
use atm_store::sync::outbox;
use serde_json::Value;
use support::*;

/// 加入空间（site 各不相同），知识库开捕获。
fn join(w: &World, site: u16) {
    w.exec(&format!(
        "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, 'SP', 'pc-00000000000{site}', {site}, '{:016x}', 1, '0000000000000000', 'ACTIVE', '{T0}');
         INSERT INTO sync_scope VALUES ('', 'kb');",
        0x5a5a_0000_0000_0000u64 + u64::from(site)
    ));
}

/// 发件表里的全部记录 `(项目, stream, 记录)`，按 seq。
fn sent(w: &World) -> Vec<(String, String, Incoming)> {
    let rows: Vec<(String, String, String)> = w
        .svc
        .store()
        .read(|tx| {
            tx.prepare("SELECT project_id, stream, tx_json FROM sync_outbox ORDER BY seq")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    rows.into_iter()
        .map(|(p, s, j)| {
            let (rec, blocks) = outbox::wire(&j).unwrap();
            let blocks = blocks.into_iter().map(Some).collect();
            (p, s, Incoming { rec, blocks })
        })
        .collect()
}

/// 交给 `to` 的应用器（另开一条注册了钩子的连接）。
fn deliver(to: &World, records: &[(String, String, Incoming)]) -> Report {
    let mut c = atm_store::open(&to.dir.join("atm.sqlite")).unwrap();
    let ctx = Ctx::now();
    let tx = c.transaction().unwrap();
    for (p, s, inc) in records {
        apply::receive(&tx, p, s, inc, &ctx).unwrap();
    }
    tx.commit().unwrap();
    apply::apply_ready(&mut c, &ctx).unwrap()
}

fn content(slug: &str, title: &str, body: &str) -> Content {
    Content {
        slug: slug.into(),
        title: title.into(),
        summary: format!("{title} 的摘要"),
        body_markdown: body.into(),
        ..Content::default()
    }
}

fn save(w: &World, c: Content, head: Option<&Value>) -> Result<Value, DomainError> {
    let op = w.next_op();
    w.svc
        .knowledge_save(
            &user(),
            UserSave {
                content: c,
                id: head.and_then(|h| h["id"].as_str().map(str::to_owned)),
                expected_version: head.map_or(0, |h| h["version"].as_i64().unwrap()),
                expected_revision_id: head
                    .and_then(|h| h["revisionId"].as_str().map(str::to_owned)),
            },
            &op,
        )
        .map(|w| w.result)
}

fn get(w: &World, id: &str) -> Value {
    w.svc
        .knowledge_get(&user(), &KnowledgeGetRequest::new(id))
        .unwrap()
}

/// R1-1：两台离线改同一条知识，较旧的远端版本后到，追加成非头修订（ADR-019 D6）；之后本机照常编辑，修订号接在
/// 实际最大的修订号后面，不与刚追加的那条相撞。
#[test]
fn an_entry_with_an_older_remote_revision_appended_can_still_be_edited() {
    let a = world("sync-kb-edit-a");
    let b = world("sync-kb-edit-b");
    join(&a, 1);
    join(&b, 2);
    save(&b, content("errors", "B 的版本", "b"), None).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let first = save(&a, content("errors", "A 的版本", "a1"), None).unwrap();
    let id = first["id"].as_str().unwrap().to_owned();
    save(&a, content("errors", "A 的版本", "a2"), Some(&get(&a, &id))).unwrap();
    let r = deliver(&a, &sent(&b));
    assert_eq!((r.applied, r.staged), (1, 0));
    let count = |sql: &str| a.count(&sql.replace("?", &id));
    assert_eq!(
        count("SELECT count(*) FROM knowledge_revisions WHERE entry_id = '?'"),
        3
    );
    assert_eq!(
        count("SELECT head_revision FROM knowledge_entries WHERE id = '?'"),
        2
    );
    // 乐观锁仍按头版本核对：拿头版本编辑成功，新修订号是 4。
    let head = get(&a, &id);
    assert_eq!(head["bodyMarkdown"], "a2");
    save(&a, content("errors", "A 的版本", "a3"), Some(&head)).unwrap();
    let now = get(&a, &id);
    assert_eq!(
        (now["revision"].as_i64(), now["bodyMarkdown"].as_str()),
        (Some(4), Some("a3"))
    );
    assert_eq!(now["isHead"], true);
    // 较旧的那条照样留在历史里，原样可读。
    let history = a.svc.knowledge_history(&user(), &id, None, None).unwrap();
    let titles: Vec<&str> = history["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["A 的版本", "B 的版本", "A 的版本", "A 的版本"]);
}

/// R1-2：空库第一次经同步拿到知识，同一事务里建好知识库身份与世代，读侧照常发续页游标；之后目录可见内容变了
/// 才推进目录序号（旧的搜索游标失效），重复交付不推进。
#[test]
fn the_first_knowledge_received_creates_the_catalog_identity_and_moves_its_sequence() {
    let a = world("sync-kb-first-a");
    let b = world("sync-kb-first-b");
    join(&a, 1);
    join(&b, 2);
    assert_eq!(b.count("SELECT count(*) FROM knowledge_meta"), 0);
    let body: String = (0..800).map(|i| format!("第{i}行 正文\n")).collect();
    let long = save(&a, content("long", "alpha 长文", &body), None).unwrap();
    let id = long["id"].as_str().unwrap().to_owned();
    let other = save(&a, content("short", "alpha 短文", "x"), None).unwrap();
    let r = deliver(&b, &sent(&a));
    assert_eq!((r.applied, r.staged), (2, 0));
    assert_eq!(b.count("SELECT count(*) FROM knowledge_meta"), 1);
    assert_eq!(
        b.count(
            "SELECT count(*) FROM scope_generations g JOIN knowledge_meta m
               ON g.scope_kind = 'KNOWLEDGE' AND g.scope_id = m.database_id AND g.gen = m.scope_gen AND g.reason = 'CREATED'"
        ),
        1
    );
    // 长正文：首页带游标，续页读完拼回原文。
    let mut page = get(&b, &id);
    let mut text = page["bodyMarkdown"].as_str().unwrap().to_owned();
    assert_eq!(page["truncated"], true);
    while let Some(c) = page["nextCursor"].as_str().map(str::to_owned) {
        page = b
            .svc
            .knowledge_get(
                &user(),
                &KnowledgeGetRequest {
                    cursor: Some(c),
                    ..KnowledgeGetRequest::new(id.as_str())
                },
            )
            .unwrap();
        text.push_str(page["bodyMarkdown"].as_str().unwrap());
    }
    assert_eq!(text, body);
    // 多页搜索：第一页带游标。
    let req = KnowledgeSearchRequest {
        query: "alpha".into(),
        limit: 1,
        ..KnowledgeSearchRequest::default()
    };
    let p1 = b.svc.knowledge_search(&user(), &req).unwrap();
    assert_eq!(p1["hasMore"], true);
    let cursor = p1["nextCursor"].as_str().unwrap().to_owned();
    let next = KnowledgeSearchRequest {
        cursor: Some(cursor),
        ..req.clone()
    };
    // 重复交付：什么都没变，序号不动，游标照常可用。
    let sequence = b.count("SELECT sequence FROM knowledge_meta");
    deliver(&b, &sent(&a));
    assert_eq!(b.count("SELECT sequence FROM knowledge_meta"), sequence);
    assert!(b.svc.knowledge_search(&user(), &next).is_ok());
    // 远端换了一条的头版本：序号推进，旧游标失效。
    save(
        &a,
        content("short", "alpha 短文", "y"),
        Some(&get(&a, other["id"].as_str().unwrap())),
    )
    .unwrap();
    let r = deliver(&b, &sent(&a));
    assert_eq!(r.applied, 1);
    assert_eq!(b.count("SELECT sequence FROM knowledge_meta"), sequence + 1);
    let e = b.svc.knowledge_search(&user(), &next).unwrap_err();
    assert_eq!(e.code, ErrorCode::INVALID_CURSOR);
    assert_eq!(e.details["reason"], "CATALOG_CHANGED");
}
