//! 知识的可发现性（ATM-T-1218）：严格搜索落空时放宽（1219）、目录形态（1220）。

mod support;

use atm_domain::error::ErrorCode;
use atm_domain::principal::Principal;
use atm_service::knowledge::{Content, UserSave};
use atm_service::read::KnowledgeSearchRequest;
use serde_json::{Value, json};
use support::*;

fn put(w: &World, c: Content) -> Value {
    let op = w.next_op();
    w.svc
        .knowledge_save(
            &user(),
            UserSave {
                content: c,
                ..UserSave::default()
            },
            &op,
        )
        .unwrap()
        .result
}

fn entry(slug: &str, title: &str, summary: &str, body: &str) -> Content {
    Content {
        slug: slug.into(),
        title: title.into(),
        summary: summary.into(),
        body_markdown: body.into(),
        ..Content::default()
    }
}

fn search(w: &World, p: &Principal, r: KnowledgeSearchRequest) -> Value {
    w.svc.knowledge_search(p, &r).unwrap()
}

fn query(q: &str) -> KnowledgeSearchRequest {
    KnowledgeSearchRequest {
        query: q.into(),
        limit: 50,
        max_chars: 50_000,
        ..KnowledgeSearchRequest::default()
    }
}

fn slugs(v: &Value) -> Vec<String> {
    v["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["slug"].as_str().unwrap().to_owned())
        .collect()
}

/// 一个小库：两条和问题相关，一条只在正文里散着常见两字词（噪声），一条归档。
fn library(name: &str) -> World {
    let w = world(name);
    put(
        &w,
        entry(
            "txgz",
            "TXGZ：腾讯云轻量 Windows Server 登录与访问",
            "腾讯云轻量应用服务器，SSH 走专用密钥",
            "远程桌面与 SSH 的连法。",
        ),
    );
    put(
        &w,
        entry(
            "assets",
            "服务器资产与 SSH 连接表",
            "九台服务器的地址与用户",
            "表格。",
        ),
    );
    put(
        &w,
        Content {
            aliases: vec!["CI 失败了却是绿的".into()],
            tags: vec!["ci".into(), "pwsh".into()],
            ..entry(
                "pwsh",
                "GitHub Actions：pwsh 多行 run 只看最后一条命令的退出码",
                "前面的 fmt 失败也不会让 step 失败",
                "每条命令单独一个 step。",
            )
        },
    );
    put(
        &w,
        entry(
            "noise",
            "无关条目",
            "无关",
            "怎么说呢，还是为什么都行，失败了就再来，连上了没有。",
        ),
    );
    let old = put(
        &w,
        entry("old", "腾讯云服务器旧笔记", "已归档", "旧的连法。"),
    );
    w.svc
        .knowledge_archive(
            &user(),
            atm_service::knowledge::ArchiveRequest {
                id: old["id"].as_str().unwrap().into(),
                expected_version: 1,
                expected_revision_id: old["revisionId"].as_str().unwrap().into(),
                archived: true,
            },
            "arc-old",
        )
        .unwrap();
    w
}

/// 严格命中时行为不变：没有 relaxed 字段，排名照旧。
#[test]
fn strict_hits_are_unchanged() {
    let w = library("kd-strict");
    let r = search(&w, &user(), query("腾讯云"));
    assert_eq!(slugs(&r), ["txgz"]);
    assert_eq!(r.get("relaxed"), None);
    let r = search(&w, &user(), query("SSH 服务器"));
    assert_eq!(r.get("relaxed"), None);
    assert_eq!(slugs(&r), ["assets", "txgz"]);
}

/// 中文整句：整句在原文里没有，按两字片段打分，最相关的排第一；只在正文里散着常见两字词的条目不出现。
#[test]
fn a_chinese_question_finds_the_entry_it_is_about() {
    let w = library("kd-question");
    let r = search(&w, &user(), query("怎么连腾讯云服务器"));
    assert_eq!(r["relaxed"], json!(true));
    let found = slugs(&r);
    assert_eq!(found[0], "txgz", "{r}");
    assert!(found.contains(&"assets".to_owned()), "{r}");
    assert!(
        !found.contains(&"noise".to_owned()),
        "噪声条目不该出现：{r}"
    );
    assert!(!found.contains(&"old".to_owned()), "归档条目不该出现：{r}");
}

/// 中英混排的自然语言提问：命中别名、标签的条目排第一。噪声条目的正文里原样有「为什么」这个词，
/// 原词在正文命中算数，所以它会出现，但只能排在后面。
#[test]
fn a_mixed_question_ranks_by_how_much_it_matches() {
    let w = library("kd-mixed");
    let r = search(&w, &user(), query("CI 为什么 fmt 失败了却还是绿的"));
    assert_eq!(r["relaxed"], json!(true));
    assert_eq!(slugs(&r), ["pwsh", "noise"], "{r}");
}

/// 放宽也没有命中：空页仍标 relaxed；tag 与归档过滤在放宽时同样生效。
#[test]
fn relaxed_search_keeps_the_filters() {
    let w = library("kd-filters");
    let none = search(&w, &user(), query("完全不相干 zzzzqq"));
    assert_eq!(
        none,
        json!({ "hits": [], "hasMore": false, "nextCursor": null, "relaxed": true })
    );
    let tagged = search(
        &w,
        &user(),
        KnowledgeSearchRequest {
            tag: Some("ci".into()),
            ..query("怎么连腾讯云服务器 退出码")
        },
    );
    assert_eq!(slugs(&tagged), ["pwsh"]);
    let archived = search(
        &w,
        &user(),
        KnowledgeSearchRequest {
            include_archived: true,
            ..query("怎么连腾讯云服务器")
        },
    );
    assert!(slugs(&archived).contains(&"old".to_owned()), "{archived}");
}

/// 放宽结果分页：续页仍是放宽模式、不重复、标 relaxed。
#[test]
fn relaxed_pages_continue_in_relaxed_mode() {
    let w = library("kd-pages");
    let first = search(
        &w,
        &user(),
        KnowledgeSearchRequest {
            limit: 1,
            ..query("怎么连腾讯云服务器")
        },
    );
    assert_eq!(
        (slugs(&first), first["relaxed"].clone()),
        (vec!["txgz".to_owned()], json!(true))
    );
    let second = search(
        &w,
        &user(),
        KnowledgeSearchRequest {
            limit: 1,
            cursor: first["nextCursor"].as_str().map(str::to_owned),
            ..query("怎么连腾讯云服务器")
        },
    );
    assert_eq!(
        (slugs(&second), second["relaxed"].clone()),
        (vec!["assets".to_owned()], json!(true))
    );
}

/// 目录形态：每条只有 id、title、截短的 useWhen、前 6 个 tags；limit 可到 200；游标不与普通搜索互通。
#[test]
fn the_catalog_lists_every_entry_in_one_line_each() {
    let w = library("kd-catalog");
    put(
        &w,
        Content {
            use_when: Some("长".repeat(100)),
            tags: (1..=8).map(|i| format!("t{i}")).collect(),
            ..entry("long", "很长的条目", "摘要", "正文")
        },
    );
    let catalog = KnowledgeSearchRequest {
        catalog: true,
        limit: 200,
        max_chars: 16_000,
        ..KnowledgeSearchRequest::default()
    };
    let r = search(&w, &agent(), catalog.clone());
    let hits = r["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 5, "四条未归档加一条新的：{r}");
    for h in hits {
        let mut keys: Vec<&str> = h.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["id", "tags", "title", "useWhen"], "{h}");
    }
    let long = hits.iter().find(|h| h["title"] == "很长的条目").unwrap();
    assert_eq!(long["useWhen"], json!(format!("{}…", "长".repeat(80))));
    assert_eq!(long["tags"], json!(["t1", "t2", "t3", "t4", "t5", "t6"]));
    // 归档条目只在 include_archived 时出现，并标 archived。
    let all = search(
        &w,
        &user(),
        KnowledgeSearchRequest {
            include_archived: true,
            ..catalog.clone()
        },
    );
    let old = all["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["title"] == "腾讯云服务器旧笔记")
        .unwrap();
    assert_eq!(old["archived"], json!(true));
    // 带 query 的目录：同一套匹配（含放宽），只是形状是目录行。
    let q = search(
        &w,
        &user(),
        KnowledgeSearchRequest {
            query: "怎么连腾讯云服务器".into(),
            ..catalog.clone()
        },
    );
    assert_eq!(q["relaxed"], json!(true));
    assert_eq!(
        q["hits"][0]["title"],
        "TXGZ：腾讯云轻量 Windows Server 登录与访问"
    );
    // limit：目录最多 200，普通搜索最多 50，报错指向目录形态。
    let e = w
        .svc
        .knowledge_search(
            &user(),
            &KnowledgeSearchRequest {
                limit: 51,
                ..KnowledgeSearchRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::VALIDATION_ERROR);
    assert!(e.message.contains("catalog"), "{}", e.message);
    assert_eq!(
        w.svc
            .knowledge_search(
                &user(),
                &KnowledgeSearchRequest {
                    limit: 201,
                    ..catalog.clone()
                }
            )
            .unwrap_err()
            .code,
        ErrorCode::VALIDATION_ERROR
    );
    // 目录游标拿去续普通搜索：被拒。
    let paged = search(
        &w,
        &user(),
        KnowledgeSearchRequest {
            limit: 1,
            ..catalog.clone()
        },
    );
    let token = paged["nextCursor"].as_str().unwrap().to_owned();
    let e = w
        .svc
        .knowledge_search(
            &user(),
            &KnowledgeSearchRequest {
                cursor: Some(token),
                limit: 1,
                ..KnowledgeSearchRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::INVALID_CURSOR);
}

// ---------- brief 推送相关知识（ATM-T-1221） ----------

fn tagged(slug: &str, title: &str, tags: &[&str], applies_to: &[&str]) -> Content {
    Content {
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        applies_to: applies_to.iter().map(|t| (*t).to_owned()).collect(),
        ..entry(slug, title, "摘要", "正文")
    }
}

/// 一个库：一条 pwsh 的（少见词 pwsh、ci），三条只带常见词 windows、排障，一条适用于某个仓库路径。
fn brief_library(name: &str) -> (World, Value, Value) {
    let w = world(name);
    let pwsh = put(
        &w,
        tagged(
            "pwsh",
            "pwsh 多行 run 吞退出码",
            &["ci", "pwsh", "windows", "排障"],
            &[],
        ),
    );
    for i in 0..3 {
        put(
            &w,
            tagged(
                &format!("generic-{i}"),
                &format!("Windows 排障杂记 {i}"),
                &["windows", "排障"],
                &[],
            ),
        );
    }
    let repo = put(
        &w,
        tagged(
            "repo",
            "本仓库的发布流程",
            &["发布"],
            &[r"R:/Repo/Foo（2026-12 状态）"],
        ),
    );
    (w, pwsh, repo)
}

fn brief_of(w: &World, include: &[&str]) -> Value {
    w.svc
        .brief(
            &agent(),
            "ATM",
            &atm_service::read::BriefRequest {
                session: Some("S1".into()),
                max_chars: 5000,
                include: include.iter().map(|s| (*s).to_owned()).collect(),
                ..atm_service::read::BriefRequest::default()
            },
        )
        .unwrap()
}

/// 任务标题提到两个关键词、其中有少见词：推出来，why 说明命中了什么；只提到常见词的不推。
#[test]
fn the_brief_lists_knowledge_the_work_mentions() {
    let (w, pwsh, _) = brief_library("kd-brief-words");
    w.task("修 CI 里 pwsh 多行 run 的退出码");
    let b = brief_of(&w, &[]);
    let k = b["knowledge"].as_array().expect("应有 knowledge");
    assert_eq!(k.len(), 1, "{b}");
    assert_eq!(k[0]["id"], pwsh["id"], "{b}");
    assert_eq!(k[0]["title"], "pwsh 多行 run 吞退出码");
    let why = k[0]["why"].as_str().unwrap();
    assert!(why.contains("ci") && why.contains("pwsh"), "{why}");
    // include 掩码：只要 counts 时没有 knowledge，点名 knowledge 时有。
    assert!(brief_of(&w, &["counts"]).get("knowledge").is_none());
    assert_eq!(brief_of(&w, &["knowledge"])["knowledge"], b["knowledge"]);
}

#[test]
fn common_words_alone_do_not_push_knowledge() {
    let (w, _, _) = brief_library("kd-brief-common");
    // windows、排障 各有四条知识带着，凑两个也不算；「decision」里有 ci 但不在词边界上。
    w.task("Windows 上的 decision 排障");
    let b = brief_of(&w, &[]);
    assert!(b.get("knowledge").is_none(), "{b}");
}

/// appliesTo 含本项目绑定的路径（大小写、分隔符不同也算）：推出来，排在关键词命中之前。
#[test]
fn knowledge_for_this_repository_comes_first() {
    let (w, pwsh, repo) = brief_library("kd-brief-repo");
    w.exec(
        r"INSERT INTO project_paths (id, project_id, path_key, canonical_path, is_primary, last_seen_at)
          VALUES ('PP1', 'PA', 'r:\repo\foo', 'R:\Repo\Foo', 1, '2026-10-05T00:00:00.000Z')",
    );
    w.task("修 CI 里 pwsh 多行 run 的退出码");
    let b = brief_of(&w, &[]);
    let ids: Vec<&Value> = b["knowledge"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| &k["id"])
        .collect();
    assert_eq!(ids, [&repo["id"], &pwsh["id"]], "{b}");
    assert_eq!(b["knowledge"][0]["why"], "适用范围含本仓库");
}

/// 没有任何任务文字、也没有路径命中时不出现；界面的 brief 不带它。
#[test]
fn no_related_knowledge_means_no_field() {
    let (w, _, _) = brief_library("kd-brief-none");
    let b = brief_of(&w, &[]);
    assert!(b.get("knowledge").is_none(), "{b}");
    w.task("修 CI 里 pwsh 多行 run 的退出码");
    let ui = w.svc.ui_brief(&user(), "ATM", Some("S1")).unwrap();
    assert!(ui.get("knowledge").is_none(), "{ui}");
}

/// atm_begin 附带的 brief 同样带上。
#[test]
fn the_begin_brief_carries_it_too() {
    let (w, pwsh, _) = brief_library("kd-brief-begin");
    w.task("修 CI 里 pwsh 多行 run 的退出码");
    let begun = w
        .svc
        .begin(
            &agent(),
            atm_service::session::BeginRequest {
                selector: atm_service::session::ProjectSelector {
                    code: Some("ATM".into()),
                    ..atm_service::session::ProjectSelector::default()
                },
                op_id: Some("b1".into()),
                ..atm_service::session::BeginRequest::new("codex")
            },
        )
        .unwrap();
    let b = w
        .svc
        .begin_brief(&agent(), &begun, atm_service::read::BeginBrief::Full, 5000)
        .unwrap();
    assert_eq!(b["knowledge"][0]["id"], pwsh["id"], "{b}");
}

// ---------- peer ATM-T-1218 r1 ----------

/// F4：没有任何任务文字时，仓库路径命中照样推出来（冷启动的项目最需要它）。
#[test]
fn repository_knowledge_shows_up_before_any_task_exists() {
    let (w, _, repo) = brief_library("kd-brief-cold");
    w.exec("DELETE FROM objectives; DELETE FROM milestones;");
    w.exec(
        r"INSERT INTO project_paths (id, project_id, path_key, canonical_path, is_primary, last_seen_at)
          VALUES ('PP1', 'PA', 'r:\repo\foo', 'R:\Repo\Foo', 1, '2026-10-05T00:00:00.000Z')",
    );
    let b = brief_of(&w, &["knowledge"]);
    assert_eq!(b["knowledge"][0]["id"], repo["id"], "{b}");
}

/// F5：界面搜索（relax:false）保持每个词都命中，不放宽、不带 relaxed。
#[test]
fn the_ui_search_stays_strict() {
    let w = library("kd-ui-strict");
    let r = search(
        &w,
        &user(),
        KnowledgeSearchRequest {
            relax: false,
            ..query("怎么连腾讯云服务器")
        },
    );
    assert_eq!(
        r,
        json!({ "hits": [], "hasMore": false, "nextCursor": null })
    );
}

/// F1：3.1 签发的默认 brief 游标（12 个分节全选的 mask）升级后还能续读；点名别的分节时仍然拒绝。
/// 显式点名那 12 个旧分节得到的 mask 正好等于 3.1 的默认 mask，用它来造一个“旧游标”。
#[test]
fn a_default_brief_cursor_from_3_1_still_continues() {
    let w = world("kd-brief-legacy");
    for i in 0..8 {
        w.svc
            .create_record(
                &agent(),
                &w.target(Some("S1")),
                atm_service::memory::RecordRequest {
                    importance: Some("HIGH".into()),
                    ..atm_service::memory::RecordRequest::new(
                        "DECISION",
                        &format!("决定{i}"),
                        &format!("{i}{}", "很长的摘要".repeat(40)),
                    )
                },
            )
            .unwrap();
    }
    let old_sections = [
        "objective",
        "counts",
        "own",
        "next",
        "records",
        "current",
        "handoff",
        "progress",
        "artifacts",
        "task",
        "delta",
        "stale",
    ];
    let request = |include: &[&str], cursor: Option<String>| atm_service::read::BriefRequest {
        session: Some("S1".into()),
        max_chars: 1200,
        include: include.iter().map(|s| (*s).to_owned()).collect(),
        cursor,
        ..atm_service::read::BriefRequest::default()
    };
    let first = w
        .svc
        .brief(&agent(), "ATM", &request(&old_sections, None))
        .unwrap();
    let token = first["continuation"]["cursor"]
        .as_str()
        .unwrap_or_else(|| panic!("应有续读游标：{first}"))
        .to_owned();
    let page = w
        .svc
        .brief(&agent(), "ATM", &request(&[], Some(token.clone())))
        .unwrap();
    assert!(
        page["records"].as_array().is_some_and(|r| !r.is_empty()),
        "{page}"
    );
    let e = w
        .svc
        .brief(&agent(), "ATM", &request(&["counts"], Some(token)))
        .unwrap_err();
    assert_eq!(
        (e.code, e.details["reason"].clone()),
        (ErrorCode::CONTINUATION_CONFLICT, json!("TARGET_MISMATCH"))
    );
}
