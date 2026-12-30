//! 局域网中继的规矩（ADR-021 §1、§2）：只收局域网来源、不收浏览器、令牌与版本都要对、只许追加、只认一个空间；
//! 列表的 `since`；真的监听起来时同样如此。线格式与 `atm_sync` 客户端对得上在 `sync/tests/lan.rs`。

use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use atm_lan_relay::{CHANGES_PAGE, Head, MAX_BODY, MAX_DATA, Relay, Response, Server, bind};
use atm_sync_protocol::desk::lan::LAN_PORT;
use serde_json::{Value, json};

const SPACE: &str = "0123456789abcdef01234567";
const TOKEN: &str = "a-token-only-the-two-computers-know";
const SCHEMA: i64 = 11;
const LAN: &str = "192.168.1.7";

fn file(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"),
        PathBuf::from,
    );
    let dir = target.join("lan-relay-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("lan-relay.sqlite")
}

fn relay(name: &str) -> Relay {
    Relay::open(&file(name), SPACE, TOKEN, SCHEMA).unwrap()
}

fn key(rest: &str) -> String {
    format!("atm2/{SPACE}/{rest}")
}

/// 从局域网里的另一台来的、令牌与版本都对的请求。
fn send(relay: &Relay, method: &str, path: &str, query: &str, body: &str) -> (u16, Value) {
    let bearer = format!("Bearer {TOKEN}");
    let headers = [
        ("Authorization", bearer.as_str()),
        ("X-ATM-Schema", "11"),
        ("X-ATM-Site", "0"),
    ];
    read(relay.handle(
        &Head {
            method,
            path,
            query,
            headers: &headers,
            from: Some(LAN.parse().unwrap()),
        },
        body.as_bytes(),
    ))
}

fn read(r: Response) -> (u16, Value) {
    (
        r.status,
        serde_json::from_slice(&r.body).unwrap_or(Value::Null),
    )
}

fn doc(key: &str) -> String {
    format!("/v1/apps/atm/documents/{}", key.replace('/', "%2F"))
}

fn put(relay: &Relay, key: &str, expected: i64, data: Value) -> (u16, Value) {
    let body = json!({ "expected_revision": expected, "data": data });
    send(relay, "PUT", &doc(key), "", &body.to_string())
}

fn changes(relay: &Relay, since: i64) -> Value {
    let (status, v) = send(
        relay,
        "GET",
        "/v1/apps/atm/documents",
        &format!("prefix=atm2%2F{SPACE}%2F&since={since}"),
        "",
    );
    assert_eq!(status, 200, "{v}");
    v
}

fn code(v: &(u16, Value)) -> (u16, &str) {
    (v.0, v.1["error"]["code"].as_str().unwrap_or_default())
}

/// 谁能进来：四道检查，各自的码；哪一道没过都碰不到数据。
#[test]
fn only_the_other_computer_on_the_same_network_gets_in() {
    let r = relay("admit");
    assert_eq!(put(&r, &key("roster"), 0, json!({"a": 1})).0, 201);
    let ask = |from: &str, headers: &[(&str, &str)]| {
        let from: IpAddr = from.parse().unwrap();
        let reply = read(r.handle(
            &Head {
                method: "GET",
                path: &doc(&key("roster")),
                query: "",
                headers,
                from: Some(from),
            },
            b"",
        ));
        let (status, c) = code(&reply);
        (status, c.to_owned())
    };
    let bearer = format!("Bearer {TOKEN}");
    let good = [("authorization", bearer.as_str()), ("x-atm-schema", "11")];
    let ok = (200, String::new());
    for from in [
        LAN,
        "10.0.0.2",
        "100.100.1.1",
        "fd00::2",
        "fe80::1",
        "127.0.0.1",
        "::ffff:192.168.1.7",
    ] {
        assert_eq!(ask(from, &good), ok, "{from}");
    }
    for from in ["8.8.8.8", "100.128.0.1", "2001:db8::5", "::ffff:1.2.3.4"] {
        assert_eq!(ask(from, &good), (403, "FORBIDDEN".into()), "{from}");
    }
    for (name, value) in [("Origin", "http://192.168.1.7"), ("Sec-Fetch-Site", "none")] {
        let headers = [good[0], good[1], (name, value)];
        assert_eq!(ask(LAN, &headers), (403, "FORBIDDEN".into()), "{name}");
    }
    let wrong = format!("Bearer {}x", &TOKEN[1..]);
    for token in [
        "",
        "Bearer ",
        TOKEN,
        wrong.as_str(),
        &format!("Bearer {TOKEN}x"),
    ] {
        let headers = [("Authorization", token), good[1]];
        assert_eq!(ask(LAN, &headers), (401, "UNAUTHORIZED".into()));
    }
    for schema in ["10", "12", ""] {
        let headers = [good[0], ("X-ATM-Schema", schema)];
        assert_eq!(ask(LAN, &headers), (412, "SCHEMA_MISMATCH".into()));
    }
    assert_eq!(ask(LAN, &good[..1]), (412, "SCHEMA_MISMATCH".into()));
}

/// 只许追加：覆盖只许名册，删除只许密钥库的旧版本与随任务带过去的代码。拿到令牌的人也改不掉、删不掉写过的批。
#[test]
fn written_documents_can_only_be_added_to() {
    let r = relay("append-only");
    let batch = key("p/00112233445566778899/b/0001.9f3c2a7b10e4d5c6/1");
    let vault = key("v/00112233445566778899/0000000000000001-0001");
    let code_part = key("h/1-0/00112233445566778899/019b6f0a1c2d-0123456789ab/0");
    for k in [&batch, &vault, &code_part, &key("roster")] {
        assert_eq!(put(&r, k, 0, json!({"k": k})).0, 201, "{k}");
    }
    let revision = |k: &str| {
        send(&r, "GET", &doc(k), "", "").1["revision"]
            .as_i64()
            .unwrap()
    };
    // 覆盖：修订号对也不行；名册可以，修订号不对时是冲突，带着现在的版本。
    for k in [&batch, &vault, &code_part] {
        let refused = put(&r, k, revision(k), json!({"forged": true}));
        assert_eq!(code(&refused), (403, "FORBIDDEN"), "{k}");
    }
    let old = revision(&key("roster"));
    let updated = put(&r, &key("roster"), old, json!({"n": 2}));
    assert_eq!((updated.0, &updated.1["data"]["n"]), (200, &json!(2)));
    let stale = put(&r, &key("roster"), old, json!({"n": 3}));
    assert_eq!(code(&stale), (409, "REVISION_CONFLICT"));
    assert_eq!(stale.1["current"]["revision"], updated.1["revision"]);
    assert_eq!(stale.1["current"]["data"]["n"], 2);
    let again = put(&r, &batch, 0, json!({"forged": true}));
    assert_eq!(code(&again), (409, "REVISION_CONFLICT"));
    // 删除。
    let delete = |k: &str, rev: i64| {
        send(
            &r,
            "DELETE",
            &doc(k),
            &format!("expected_revision={rev}"),
            "",
        )
    };
    for k in [&batch, &key("roster")] {
        assert_eq!(code(&delete(k, revision(k))), (403, "FORBIDDEN"), "{k}");
    }
    for k in [&vault, &code_part] {
        let rev = revision(k);
        assert_eq!(code(&delete(k, rev + 1)), (409, "REVISION_CONFLICT"));
        assert_eq!(delete(k, rev), (204, Value::Null));
        assert_eq!(code(&delete(k, rev)), (404, "NOT_FOUND"));
        assert_eq!(code(&send(&r, "GET", &doc(k), "", "")), (404, "NOT_FOUND"));
    }
    assert_eq!(send(&r, "GET", &doc(&batch), "", "").1["data"]["k"], batch);
}

/// 别的空间、别的路由、不合法的键与请求体。Agent 的接口在这里不存在。
#[test]
fn nothing_but_this_space_is_served() {
    let r = relay("routes");
    let other = "atm2/ffffffffffffffffffffffff/roster";
    assert_eq!(code(&put(&r, other, 0, json!({}))), (403, "FORBIDDEN"));
    assert_eq!(code(&put(&r, "atm/x", 0, json!({}))), (403, "FORBIDDEN"));
    let list = |q: &str| send(&r, "GET", "/v1/apps/atm/documents", q, "");
    assert_eq!(code(&list("")), (403, "FORBIDDEN"));
    assert_eq!(code(&list("prefix=atm2%2F")), (403, "FORBIDDEN"));
    assert_eq!(code(&list("prefix=atm2%2F&since=0")), (403, "FORBIDDEN"));
    for bad in ["..", "%2E%2E", "%zz", "%FF", &doc(&key("p//x"))[23..]] {
        let reply = send(&r, "GET", &format!("/v1/apps/atm/documents/{bad}"), "", "");
        assert_eq!(code(&reply), (400, "INVALID_ARGUMENT"), "{bad}");
    }
    for path in [
        "/",
        "/health",
        "/mcp",
        "/api/v1/projects",
        "/v1/apps/other/documents",
        "/v1/apps/atm/documents/",
        "/v1/apps/atmx",
    ] {
        let reply = send(&r, "GET", path, "", "");
        assert!(matches!(reply.0, 400 | 404), "{path}: {reply:?}");
    }
    assert_eq!(send(&r, "POST", "/v1/apps/atm/documents", "", "{}").0, 405);
    assert_eq!(send(&r, "PATCH", &doc(&key("roster")), "", "{}").0, 405);
    let body = |b: &str| send(&r, "PUT", &doc(&key("roster")), "", b);
    assert_eq!(code(&body("not json")), (400, "BAD_REQUEST"));
    for b in [
        "{}",
        r#"{"expected_revision":0}"#,
        r#"{"expected_revision":-1,"data":{}}"#,
    ] {
        assert_eq!(code(&body(b)), (400, "INVALID_ARGUMENT"), "{b}");
    }
    let big = |n: usize| json!({"expected_revision": 0, "data": "x".repeat(n)}).to_string();
    assert_eq!(code(&body(&big(MAX_DATA))), (413, "PAYLOAD_TOO_LARGE"));
    assert_eq!(code(&body(&big(MAX_BODY))), (413, "PAYLOAD_TOO_LARGE"));
    assert_eq!(body(&big(MAX_DATA - 2)).0, 201);
}

/// `since`：只给之后变过的；删掉的单独列出；一个键改过几次只出现最后一次；没有变化时是空的。
#[test]
fn since_lists_exactly_what_changed() {
    let r = relay("since");
    assert_eq!(
        changes(&r, 0),
        json!({"changed": [], "deleted": [], "latest": 0, "more": false, "host": null, "used": 0})
    );
    r.introduce(Some(1), 3);
    let vault = key("v/00112233445566778899/0000000000000001-0001");
    put(&r, &key("roster"), 0, json!(1));
    put(&r, &vault, 0, json!(1));
    put(&r, &key("roster"), 1, json!(2));
    let first = changes(&r, 0);
    assert_eq!(first["changed"], json!([[vault, 2], [key("roster"), 3]]));
    assert_eq!((&first["host"], &first["used"]), (&json!(1), &json!(3)));
    assert_eq!(first["latest"], 3);
    assert_eq!(changes(&r, 3)["changed"], json!([]));
    assert_eq!(
        changes(&r, 3)["latest"],
        3,
        "asking again starts from the same place"
    );
    send(&r, "DELETE", &doc(&vault), "expected_revision=2", "");
    let gone = changes(&r, 3);
    assert_eq!(
        (&gone["deleted"], &gone["latest"]),
        (&json!([vault]), &json!(4))
    );
    // 删掉再写：号比删除时的大，不会被当成没变。
    assert_eq!(put(&r, &vault, 0, json!(9)).1["revision"], 5);
    assert_eq!(changes(&r, 4)["changed"], json!([[vault, 5]]));
}

/// 重开：数据、端口、修订号都在；换了一个空间（上一次托管留下的文件）就先清空。
#[test]
fn it_survives_a_restart_and_a_new_code_starts_empty() {
    let path = file("reopen");
    let open = |space: &str| Relay::open(&path, space, TOKEN, SCHEMA).unwrap();
    let r = open(SPACE);
    assert_eq!((r.port(), r.has_roster()), (None, false));
    put(&r, &key("roster"), 0, json!(1));
    r.set_port(8795).unwrap();
    drop(r);
    let r = open(SPACE);
    assert_eq!((r.port(), r.has_roster()), (Some(8795), true));
    assert_eq!(put(&r, &key("p/x"), 0, json!(1)).1["revision"], 2);
    drop(r);
    let r = open("ffffffffffffffffffffffff");
    assert_eq!((r.port(), r.has_roster()), (None, false));
}

/// 主机知道另一台上次什么时候来过：令牌不对的、自己在进程内的都不算。
#[test]
fn it_remembers_when_the_other_computer_was_last_here() {
    let r = relay("seen");
    let bearer = format!("Bearer {TOKEN}");
    let mut head = Head {
        method: "GET",
        path: "/v1/apps/atm",
        query: "",
        headers: &[("X-ATM-Schema", "11"), ("X-ATM-Site", "2")],
        from: Some(LAN.parse().unwrap()),
    };
    assert_eq!(r.handle(&head, b"").status, 401);
    let headers = [
        ("Authorization", bearer.as_str()),
        ("X-ATM-Schema", "11"),
        ("X-ATM-Site", "2"),
    ];
    head.headers = &headers;
    head.from = None;
    assert_eq!(r.handle(&head, b"").status, 200);
    assert_eq!(r.last_seen(2), None);
    head.from = Some(LAN.parse().unwrap());
    assert_eq!(r.handle(&head, b"").status, 200);
    assert!(r.last_seen(2).is_some());
}

/// 列一页最多两万个键，翻得完；一次写几万个文档也不慢（合成数据，直接写库）。
#[test]
fn more_than_fifty_thousand_keys_are_listed_in_a_few_pages() {
    let path = file("many");
    drop(Relay::open(&path, SPACE, TOKEN, SCHEMA).unwrap());
    const N: i64 = 60_001;
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            &format!(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {N})
                 INSERT INTO docs (key, revision, data, size, at)
                 SELECT 'atm2/{SPACE}/p/x/b/s/' || i, i, '1', 1, '' FROM n"
            ),
            [],
        )
        .unwrap();
    let r = Relay::open(&path, SPACE, TOKEN, SCHEMA).unwrap();
    let (mut since, mut pages, mut seen) = (0, 0, 0);
    loop {
        let page = changes(&r, since);
        pages += 1;
        seen += page["changed"].as_array().unwrap().len();
        since = page["latest"].as_i64().unwrap();
        if page["more"] == false {
            break;
        }
    }
    assert_eq!((seen as i64, pages), (N, N as usize / CHANGES_PAGE + 1));
}

/// 一次原始的 HTTP 请求：`(状态, 正文)`。
fn http(port: u16, request: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_default();
    let body = out.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    (status, body.to_owned())
}

/// 真的监听：同样的规矩；令牌不对时不等请求体；停下之后端口还回去，能马上再开。
#[test]
fn the_listener_follows_the_same_rules_and_gives_the_port_back() {
    let r = Arc::new(relay("server"));
    // 只听回环：开发机上每编出一个新的测试程序去听全部网卡，Windows 防火墙都会弹一次窗。
    let here = Some(IpAddr::from([127, 0, 0, 1]));
    let listener = bind(here, 0).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut server = Server::start(r.clone(), listener).unwrap();
    let auth = format!("Authorization: Bearer {TOKEN}\r\nX-ATM-Schema: 11\r\nX-ATM-Site: 4\r\n");
    let head = |path: &str, extra: &str| {
        format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{extra}\r\n")
    };
    let (status, body) = http(port, &head("/v1/apps/atm", &auth));
    let detail: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((status, &detail["id"]), (200, &json!("atm")));
    assert!(r.last_seen(4).is_some());
    assert_eq!(http(port, &head("/v1/apps/atm", "")).0, 401);
    let page = format!("{auth}Origin: http://evil.example\r\n");
    assert_eq!(http(port, &head("/v1/apps/atm", &page)).0, 403);
    for path in [
        "/",
        "/health",
        "/mcp",
        "/api/v1/projects",
        "/api/v1/system/status",
    ] {
        assert_eq!(http(port, &head(path, &auth)).0, 404, "{path}");
    }
    // 声称有很大的请求体、一个字节都不发：令牌不对就立刻回，不会等它。
    let slow = "PUT /v1/apps/atm/documents/x HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 9999999\r\n\r\n";
    assert_eq!(http(port, slow).0, 401);
    let body = "x".repeat(MAX_BODY + 10);
    let big = format!(
        "PUT {} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{auth}Content-Length: {}\r\n\r\n{body}",
        doc(&key("roster")),
        body.len()
    );
    assert_eq!(http(port, &big).0, 413);

    assert!(bind(here, port).is_err(), "the port is taken while it runs");
    server.stop();
    drop(bind(here, port).expect("free again right away"));
    assert!(
        (LAN_PORT..LAN_PORT + 20).contains(
            &atm_lan_relay::bind_free(here)
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        )
    );
}
