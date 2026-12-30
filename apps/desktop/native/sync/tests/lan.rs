//! 局域网直连（ADR-021 §1、§2）：主机起中继、另一台按地址和码连过来，两个隔离的服务在同一个进程里走真的 HTTP。
//! 配对、双向接力、重启、断线、地址变了、退出再来；每种连不上各有自己的码，而且什么都没留下。

mod support;

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use atm_domain::error::ErrorCode;
use atm_domain::work::Operation;
use atm_lan_relay::{Relay, Server, bind};
use atm_service::work::{PatchItem, Target};
use atm_sync::desk_admin::DeskAdmin;
use atm_sync::errors::Failure;
use atm_sync::relay::{RelayClient, RelayClientOptions, RelayErrorCode};
use atm_sync_protocol::desk::lan::LanCode;
use serde_json::{Value, json};
use support::lan::{
    MANUAL, QUICK, Wire, code_of, desk, desk_with, ip_of, open, pair, scalar, tasks, titles,
    wait_joined,
};
use support::world::{RELAY_URL, World, agent, user, wait_for, world};
use support::{MemoryRelay, TOKEN};

const LOOPBACK: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

fn schema() -> i64 {
    atm_store::MIGRATIONS.last().unwrap().version
}

fn retitle(w: &World, code: &str, key: &str, title: &str) {
    let version = w.task(code, key)["version"].as_i64().unwrap();
    let mut item = PatchItem::new(key, Operation::Edit).version(version);
    item.edit.title = Some(title.into());
    let id = w.service.ui_project(&user(), code).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    w.service
        .patch_work_items(
            &user(),
            &Target::new(id, None, format!("op-{key}-{title}")),
            vec![item],
        )
        .unwrap();
}

/// 本机看到的别的电脑：`(机器号, 名字, 有没有最近时间)`。
fn peers(status: &Value) -> Vec<(u64, String, bool)> {
    status["peers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["site"].as_u64().unwrap(),
                p["name"].as_str().unwrap().to_owned(),
                p["lastSeen"].is_string(),
            )
        })
        .collect()
}

/// 主路径：Mac 托管（空的），PC 带着项目连过来；Mac 自动加入、拿到项目；之后两边接力。两边都知道对方叫什么、最近
/// 什么时候在；没有变化的一轮就是一个请求。
#[test]
fn a_pc_connects_to_the_mac_and_they_take_turns() {
    let (mac, pc) = (
        world("lan-mac", &[]),
        world("lan-pc", &[("PA", "PA", true)]),
    );
    let wire = Wire::new();
    let (m, p) = (desk(&mac, "Mac", &Wire::new()), desk(&pc, "台式机", &wire));
    pc.seed_task("PA", "原来就有的");

    let hosted = m.host(&user(), None).unwrap();
    let code = hosted["code"].as_str().unwrap().to_owned();
    assert_eq!(code.len(), 23, "{hosted}");
    assert_eq!(
        m.host(&user(), None).unwrap(),
        hosted,
        "asking again shows the same"
    );
    let waiting = m.status(&user()).unwrap();
    assert_eq!(
        (&waiting["hosting"], &waiting["enabled"], &waiting["link"]),
        (&json!(true), &json!(false), &json!("lan"))
    );
    assert_eq!(waiting["port"], hosted["port"]);
    assert_eq!(waiting["addresses"], hosted["addresses"]);

    let address = ip_of(&mac).to_string();
    let joined = p
        .connect(
            &user(),
            &address,
            &code.to_lowercase().replace('-', " "),
            None,
        )
        .unwrap();
    assert_eq!(
        (&joined["site"], &joined["projects"]),
        (&json!(0), &json!(["PA"]))
    );
    assert_eq!(joined["round"]["ok"], true, "{joined}");
    assert_eq!(
        p.status(&user()).unwrap()["pendingUpload"],
        0,
        "all of it is on the Mac"
    );
    wait_joined(&m);
    assert_eq!(titles(&mac, "PA"), ["原来就有的"]);

    let key = tasks(&mac, "PA")[0].0.clone();
    retitle(&mac, "PA", &key, "Mac 改过的");
    mac.seed_task("PA", "Mac 加的");
    m.sync_now(&user()).unwrap();
    p.sync_now(&user()).unwrap();
    assert_eq!(titles(&pc, "PA"), ["Mac 加的", "Mac 改过的"]);
    pc.seed_task("PA", "PC 又加的");
    let before = wire.count();
    p.sync_now(&user()).unwrap();
    assert_eq!(
        wire.count() - before,
        2,
        "the changes since and one batch; what was just written is not read back"
    );
    m.sync_now(&user()).unwrap();
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));
    p.sync_now(&user()).unwrap();

    let before = wire.count();
    p.sync_now(&user()).unwrap();
    let idle = wire.since(before);
    assert_eq!(idle.len(), 1, "{idle:?}");
    assert!(
        idle[0].0 == "GET" && idle[0].1.contains("since="),
        "{idle:?}"
    );

    assert!(
        !wire
            .since(0)
            .iter()
            .any(|(_, url)| url.ends_with("/apps/atm")),
        "the storage used is only asked of a relay with limits"
    );

    let (sm, sp) = (m.status(&user()).unwrap(), p.status(&user()).unwrap());
    assert_eq!(peers(&sm), [(0, "台式机".into(), true)], "{sm}");
    assert_eq!(peers(&sp), [(1, "Mac".into(), true)], "{sp}");
    assert_eq!(
        (&sm["hosting"], &sp["hosting"]),
        (&json!(true), &json!(false))
    );
    assert_eq!((&sm["link"], &sp["link"]), (&json!("lan"), &json!("lan")));
    assert_eq!(
        (&sm["name"], &sp["name"]),
        (&json!("Mac"), &json!("台式机"))
    );
    assert_eq!(sp["address"], address);
    for w in [&mac, &pc] {
        let names = w
            .service
            .store()
            .read(|tx| atm_service::sites::names(tx))
            .unwrap();
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            [(0, "台式机".into()), (1, "Mac".into())]
        );
    }
    // 状态里没有码，也没有由它派生的令牌与密钥。
    let space = LanCode::parse(&code).unwrap().derive();
    for s in [sm.to_string(), sp.to_string(), joined.to_string()] {
        for secret in [&code, &space.token, &space.secret] {
            assert!(!s.contains(secret.as_str()), "{s}");
        }
    }
    // 配对码是中继那种连法的；这里在主机上看码。
    assert_eq!(code_of(p.pairing_code(&user(), None)), "DESK_LAN_LINK");
}

/// 每一种连不上都有自己的码，而且什么都没留下：改对了接着连就成。
#[test]
fn each_way_of_failing_says_what_is_wrong_and_leaves_nothing_behind() {
    let (mac, pc) = (
        world("lan-wrong-mac", &[]),
        world("lan-wrong-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    let (code, address) = open(&mac, &m);
    let untouched = |what: &str| {
        assert_eq!(scalar(&pc, "SELECT count(*) FROM sync_space"), 0, "{what}");
        assert_eq!(scalar(&pc, "SELECT count(*) FROM sync_outbox"), 0, "{what}");
        let s = p.status(&user()).unwrap();
        assert_eq!(
            (&s["enabled"], &s["link"]),
            (&json!(false), &Value::Null),
            "{what}"
        );
    };
    let fails = |address: &str, code: &str, want: &str| {
        let e = p.connect(&user(), address, code, None).unwrap_err();
        let (_, got, message) = atm_sync::desk_admin::public_error(&e);
        assert_eq!(got, want, "{message}");
        assert!(!message.contains("中继"), "{message}");
        untouched(want);
    };
    fails(&address, "01234-56789", "DESK_CODE_INVALID");
    fails("8.8.8.8", &code, "DESK_ADDRESS_INVALID");
    fails("", &code, "DESK_ADDRESS_INVALID");
    fails(
        "no-such-computer.invalid.local",
        &code,
        "DESK_ADDRESS_NOT_FOUND",
    );
    let other = LanCode::generate().unwrap().display();
    fails(&address, &other, "DESK_CODE_REJECTED");
    // 没有人在听的端口。
    let free = bind(Some(LOOPBACK), 0)
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    fails(&format!("127.0.0.1:{free}"), &code, "DESK_HOST_OFFLINE");
    // 不是 ATM 的服务（路由器的管理页）。
    for reply in [
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n<html",
    ] {
        let page = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = page.local_addr().unwrap().port();
        let serving = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = page.accept().unwrap();
            let _ = s.read(&mut [0; 4096]);
            s.write_all(reply.as_bytes()).unwrap();
        });
        fails(
            &format!("127.0.0.1:{port}"),
            &code,
            "DESK_ADDRESS_NOT_FOUND",
        );
        serving.join().unwrap();
    }
    // 主机的 ATM 比本机新一版。
    let newer = LanCode::generate().unwrap();
    let space = newer.derive();
    let file = pc.dir.join("newer.sqlite");
    let relay = Relay::open(&file, &space.space_id, &space.token, schema() + 1).unwrap();
    let listener = bind(Some(LOOPBACK), 0).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut server = Server::start(Arc::new(relay), listener).unwrap();
    fails(
        &format!("127.0.0.1:{port}"),
        &newer.display(),
        "DESK_VERSION_MISMATCH",
    );
    server.stop();

    let joined = p.connect(&user(), &address, &code, None).unwrap();
    assert_eq!(joined["site"], 0, "{joined}");
    // 已经连上了：不能再托管、再连、再开启；主机也不能改去连别人。
    assert_eq!(code_of(p.host(&user(), None)), "DESK_ALREADY_JOINED");
    assert_eq!(
        code_of(p.connect(&user(), &address, &code, None)),
        "DESK_ALREADY_JOINED"
    );
    assert_eq!(
        code_of(p.enable(&user(), RELAY_URL, TOKEN, None)),
        "DESK_ALREADY_JOINED"
    );
}

/// 入口都只给用户用，Agent 调不到，而且在任何副作用之前就拒绝。
#[test]
fn only_the_user_can_host_connect_or_change_the_address() {
    let w = world("lan-principal", &[]);
    let d = desk(&w, "Mac", &Wire::new());
    let refused = |r: Result<Value, Failure>| {
        assert!(
            matches!(r, Err(Failure::Domain(e)) if e.code == ErrorCode::USER_AUTHORIZATION_REQUIRED)
        );
    };
    refused(d.host(&agent(), None));
    refused(d.connect(&agent(), "192.168.1.2", "x", None));
    refused(d.set_address(&agent(), "192.168.1.2"));
    assert!(!w.dir.join("sync").join("lan-relay.sqlite").exists());
}

/// 主机等人期间重启：码与端口不变，另一台照样连得上；连上之后两边各重启一次，接着同步。
#[test]
fn either_computer_can_restart_at_any_point() {
    let (mac, pc) = (
        world("lan-restart-mac", &[]),
        world("lan-restart-pc", &[("PA", "PA", true)]),
    );
    let m = desk(&mac, "Mac", &Wire::new());
    let (code, address) = open(&mac, &m);
    drop(m);
    let m = desk(&mac, "Mac", &Wire::new());
    assert!(!m.start().unwrap(), "nothing to poll yet");
    assert_eq!(open(&mac, &m), (code.clone(), address.clone()));

    let p = desk(&pc, "台式机", &Wire::new());
    p.connect(&user(), &address, &code, None).unwrap();
    // 名册刚建好、主机还没来得及加入就退出：下次启动接着加入。
    drop(m);
    let m = desk(&mac, "Mac", &Wire::new());
    m.start().unwrap();
    wait_joined(&m);

    drop(p);
    let p = desk(&pc, "台式机", &Wire::new());
    assert!(p.start().unwrap());
    drop(m);
    let m = desk(&mac, "Mac", &Wire::new());
    assert!(m.start().unwrap());
    assert_eq!(m.status(&user()).unwrap()["problem"], Value::Null);
    pc.seed_task("PA", "重启之后建的");
    p.sync_now(&user()).unwrap();
    m.sync_now(&user()).unwrap();
    assert_eq!(titles(&mac, "PA"), ["重启之后建的"]);
}

/// 主机关了：这边的一轮说主机不在，修改留在本机排队；主机回来（端口不变）自己就接上。
#[test]
fn the_host_goes_away_and_comes_back() {
    let (mac, pc) = (
        world("lan-offline-mac", &[]),
        world("lan-offline-pc", &[("PA", "PA", true)]),
    );
    let m = desk(&mac, "Mac", &Wire::new());
    let p = desk_with(&pc, "台式机", Arc::new(Wire::new()), QUICK, None);
    pair(&mac, &m, &p);
    wait_for(
        || p.status(&user()).unwrap()["peers"][0]["lastSeen"].is_string(),
        "看到主机",
    );

    drop(m);
    pc.seed_task("PA", "主机不在时建的");
    wait_for(
        || p.status(&user()).unwrap()["last"]["code"] == "DESK_HOST_OFFLINE",
        "说主机不在",
    );
    let s = p.status(&user()).unwrap();
    assert!(s["pendingUpload"].as_i64().unwrap() > 0, "{s}");
    let m = desk(&mac, "Mac", &Wire::new());
    m.start().unwrap();
    wait_for(
        || {
            let s = p.status(&user()).unwrap();
            s["pendingUpload"] == 0 && s["last"]["ok"] == true
        },
        "主机回来后自动传上去",
    );
    m.sync_now(&user()).unwrap();
    assert_eq!(titles(&mac, "PA"), ["主机不在时建的"]);
}

/// 主机关着时新建的项目：还没有一轮给它记账，待传数里也要有它——界面照这个数说「可以关掉这台电脑」。
#[test]
fn a_project_created_while_the_host_is_away_counts_as_waiting() {
    let (mac, pc) = (
        world("lan-new-project-mac", &[]),
        world("lan-new-project-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    let waiting = || p.status(&user()).unwrap()["pendingUpload"].clone();
    let create = |code: &str| {
        let mut r = atm_service::project::CreateProjectRequest::new(code);
        r.code = Some(code.into());
        pc.service.create_project(&user(), r).unwrap();
    };
    assert_eq!(waiting(), 0, "not connected: nothing waits for anyone");
    pair(&mac, &m, &p);
    assert_eq!(waiting(), 0);

    drop(m);
    create("NEWOFF");
    assert_eq!(code_of(p.sync_now(&user())), "DESK_HOST_OFFLINE");
    assert_eq!(waiting(), 1);

    let m = desk(&mac, "Mac", &Wire::new());
    m.start().unwrap();
    p.sync_now(&user()).unwrap();
    assert_eq!(waiting(), 0);
    m.sync_now(&user()).unwrap();
    assert!(mac.service.ui_project(&user(), "NEWOFF").is_ok());

    // 只留在本机的项目不等着传。
    p.leave(&user()).unwrap();
    create("ALONE");
    assert_eq!(waiting(), 0);
}

/// 先在 Mac 上试用过同一个仓库：两台各有一个同代码的项目，接力到不了那里，也没有哪里会报错。主机在后台自动加入，只有状态说得
/// 出来；把 Mac 上的永久删除以后，下一轮自己接上，不用两边退出重连。
#[test]
fn a_project_with_the_same_code_on_both_is_reported_and_joins_once_the_local_one_is_gone() {
    let mac = world("lan-same-code-mac", &[("MX", "PA", true)]);
    let pc = world("lan-same-code-pc", &[("PA", "PA", true)]);
    mac.seed_task("PA", "Mac 上试一下");
    pc.seed_task("PA", "写接口");
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    pair(&mac, &m, &p);
    let skipped = |d: &DeskAdmin| d.status(&user()).unwrap()["skipped"].clone();
    for _ in 0..2 {
        assert_eq!(
            skipped(&m),
            json!([{ "code": "PA", "reason": "SAME_CODE_OTHER_ID" }])
        );
        assert_eq!(skipped(&p), json!([]));
        assert_eq!(titles(&mac, "PA"), ["Mac 上试一下"]);
        p.sync_now(&user()).unwrap();
        m.sync_now(&user()).unwrap();
    }

    // 移入垃圾箱（测试世界没有备份目录，走不了生命周期入口，直接改库），再永久删除。
    rusqlite::Connection::open(mac.dir.join("atm.sqlite"))
        .unwrap()
        .execute_batch("UPDATE projects SET lifecycle = 'TRASHED'; DELETE FROM sync_dirty; DELETE FROM sync_touch;")
        .unwrap();
    m.sync_now(&user()).unwrap();
    assert_eq!(skipped(&m)[0]["code"], "PA", "the code is still taken");
    let version = scalar(&mac, "SELECT version FROM projects WHERE id = 'MX'");
    mac.service
        .purge_project(&user(), "PA", "PA", version)
        .unwrap();
    m.sync_now(&user()).unwrap();
    assert_eq!(skipped(&m), json!([]));
    assert_eq!(titles(&mac, "PA"), ["写接口"]);
}

/// 主机没有应答（睡着了、断电了）：退出 ATM 不用等请求超时，状态页也不卡住。
#[test]
fn quitting_does_not_wait_for_a_host_that_never_answers() {
    let (mac, pc) = (
        world("lan-silent-mac", &[]),
        world("lan-silent-pc", &[("PA", "PA", true)]),
    );
    let wire = Wire::new();
    let m = desk(&mac, "Mac", &Wire::new());
    let p = desk_with(&pc, "台式机", Arc::new(wire.clone()), QUICK, None);
    pair(&mac, &m, &p);
    drop(m);
    // 连得上、一个字都不回。
    let silent = std::net::TcpListener::bind((ip_of(&mac), 8790)).unwrap();
    let (asked, waiting) = std::sync::mpsc::channel();
    let (done, until) = std::sync::mpsc::channel::<()>();
    let holding = std::thread::spawn(move || {
        let _held: Vec<_> = silent.incoming().take(1).collect();
        let _ = asked.send(());
        let _ = until.recv();
    });
    waiting
        .recv_timeout(Duration::from_secs(15))
        .expect("a round is waiting for the reply");
    let started = std::time::Instant::now();
    p.status(&user()).unwrap();
    p.stop();
    let took = started.elapsed();
    drop(done);
    holding.join().unwrap();
    assert!(took < Duration::from_secs(2), "{took:?}");
}

/// 重启时端口被别的程序占着：主机自己照常用，状态里说清楚；端口一空出来就接着开，不用重启。
#[test]
fn a_taken_port_is_reported_and_retried() {
    let (mac, pc) = (
        world("lan-port-mac", &[]),
        world("lan-port-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    pair(&mac, &m, &p);
    drop(m);
    let taken = std::net::TcpListener::bind((ip_of(&mac), 8790)).unwrap();
    let m = desk(&mac, "Mac", &Wire::new());
    assert!(m.start().unwrap());
    let s = m.status(&user()).unwrap();
    assert_eq!(s["problem"]["code"], "DESK_PORT_BUSY", "{s}");
    m.sync_now(&user()).unwrap();
    drop(taken);
    wait_for(
        || m.status(&user()).unwrap()["problem"] == Value::Null,
        "端口空出来后接着开",
    );
    p.sync_now(&user()).unwrap();
}

/// 主机换了地址：旧地址连不上，改成新的就接上；改成不对的地址不生效。（macOS 的回环口只有一个地址，换不了。）
#[test]
#[cfg(windows)]
fn a_changed_address_is_checked_before_it_is_saved() {
    let (mac, pc) = (
        world("lan-address-mac", &[]),
        world("lan-address-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    assert_eq!(
        code_of(p.set_address(&user(), "127.0.0.1")),
        "DESK_NOT_CONNECTED"
    );
    let (_, address, _) = pair(&mac, &m, &p);
    assert_eq!(
        code_of(m.set_address(&user(), &address)),
        "DESK_NOT_CONNECTED"
    );
    let free = bind(Some(LOOPBACK), 0)
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    for (wrong, want) in [
        (format!("127.0.0.1:{free}"), "DESK_HOST_OFFLINE"),
        ("example.com".to_owned(), "DESK_ADDRESS_INVALID"),
    ] {
        assert_eq!(code_of(p.set_address(&user(), &wrong)), want);
        assert_eq!(p.status(&user()).unwrap()["address"], address, "unchanged");
        p.sync_now(&user()).unwrap();
    }
    // 主机换了地址重启。
    drop(m);
    let moved: IpAddr = "127.250.1.9".parse().unwrap();
    let m = desk_with(&mac, "Mac", Arc::new(Wire::new()), MANUAL, Some(moved));
    m.start().unwrap();
    assert_eq!(code_of(p.sync_now(&user())), "DESK_HOST_OFFLINE");
    let moved = moved.to_string();
    let out = p.set_address(&user(), &moved).unwrap();
    assert_eq!(
        (&out["address"], &out["round"]["ok"]),
        (&json!(moved), &json!(true))
    );
    assert_eq!(p.status(&user()).unwrap()["address"], moved);
}

/// 名册写成了、应答却丢了：再连一次认得出是同一台，仍是 0 号，而且项目照样由它发布。
#[test]
fn a_lost_reply_while_connecting_can_be_retried() {
    let (mac, pc) = (
        world("lan-lost-mac", &[]),
        world("lan-lost-pc", &[("PA", "PA", true)]),
    );
    let wire = Wire::new();
    let (m, p) = (desk(&mac, "Mac", &Wire::new()), desk(&pc, "台式机", &wire));
    pc.seed_task("PA", "任务");
    let (code, address) = open(&mac, &m);
    wire.lose_roster_reply.store(true, Ordering::SeqCst);
    assert_eq!(
        code_of(p.connect(&user(), &address, &code, None)),
        "DESK_HOST_OFFLINE"
    );
    wait_joined(&m);
    let joined = p.connect(&user(), &address, &code, None).unwrap();
    assert_eq!(
        (&joined["site"], &joined["projects"]),
        (&json!(0), &json!(["PA"]))
    );
    m.sync_now(&user()).unwrap();
    assert_eq!(titles(&mac, "PA"), ["任务"]);
}

/// 两台电脑同名：没有自己起名的一台自动加编号，不用用户处理。
#[test]
fn computers_with_the_same_name_are_told_apart() {
    let (mac, pc) = (world("lan-same-mac", &[]), world("lan-same-pc", &[]));
    let (m, p) = (
        desk(&mac, "电脑", &Wire::new()),
        desk(&pc, "电脑", &Wire::new()),
    );
    pair(&mac, &m, &p);
    p.sync_now(&user()).unwrap();
    assert_eq!(
        peers(&p.status(&user()).unwrap()),
        [(1, "电脑 2".into(), true)]
    );
    assert_eq!(m.status(&user()).unwrap()["name"], "电脑 2");
}

/// 写入方提交之后叫一声：轮询马上来一轮，不等间隔；一口气叫很多次只多跑一两轮，轮与轮不重叠。
#[test]
fn a_write_that_should_travel_now_wakes_the_poller() {
    let (mac, pc) = (
        world("lan-wake-mac", &[]),
        world("lan-wake-pc", &[("PA", "PA", true)]),
    );
    let wire = Wire::new();
    let (m, p) = (desk(&mac, "Mac", &Wire::new()), desk(&pc, "台式机", &wire));
    pair(&mac, &m, &p);
    p.sync_now(&user()).unwrap();
    pc.seed_task("PA", "马上要给另一台的");
    assert!(
        p.status(&user()).unwrap()["pendingUpload"]
            .as_i64()
            .unwrap()
            > 0
    );
    pc.service.sync_soon();
    wait_for(
        || p.status(&user()).unwrap()["pendingUpload"] == 0,
        "十分钟的间隔没到就传上去了",
    );
    p.sync_now(&user()).unwrap();
    let before = wire.count();
    for _ in 0..200 {
        pc.service.sync_soon();
    }
    std::thread::sleep(Duration::from_millis(500));
    let rounds = wire.count() - before;
    assert!((1..=20).contains(&rounds), "{rounds} rounds for 200 wakes");
    // 停下之后再叫：什么都不发生。
    p.stop();
    let before = wire.count();
    pc.service.sync_soon();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(wire.count(), before);
}

/// 退出再配对，三种走法：同样的分工、主机换过来、换一台全新的电脑。退出期间两边各改各的：重新连上之后取较新的，谁的
/// 都不丢；编号不相撞，而且本机的编号段不变。
#[test]
fn leaving_and_pairing_again_merges_both_sides_without_number_collisions() {
    let (mac, pc) = (
        world("lan-again-mac", &[]),
        world("lan-again-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    let shared = pc.seed_task("PA", "共同的");
    let (code, _, _) = pair(&mac, &m, &p);
    let second = mac.seed_task("PA", "Mac 第一轮");
    m.sync_now(&user()).unwrap();
    p.sync_now(&user()).unwrap();

    let both = |a: &atm_sync::desk_admin::DeskAdmin, b: &atm_sync::desk_admin::DeskAdmin| {
        for d in [a, b, a, b] {
            let r = d.sync_now(&user()).unwrap();
            assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
        }
    };
    let leave = |d: &atm_sync::desk_admin::DeskAdmin, w: &World| {
        d.leave(&user()).unwrap();
        let s = d.status(&user()).unwrap();
        assert_eq!(
            (&s["enabled"], &s["hosting"], &s["link"]),
            (&json!(false), &json!(false), &Value::Null)
        );
        assert_eq!(s["peers"], json!([]));
        assert!(!w.dir.join("sync").join("lan-relay.sqlite").exists());
        let secrets = std::fs::read_to_string(w.dir.join("sync").join("secrets.dpapi.json"))
            .unwrap_or_default();
        assert!(!secrets.contains("desk-"), "{secrets}");
    };
    leave(&p, &pc);
    leave(&m, &mac);
    // 退出期间：两边都新建；同一个任务两边都改过，一个是 Mac 后改，一个是 PC 后改（主机总是后加入，不能总是它赢）。
    pc.seed_task("PA", "PC 断开时");
    mac.seed_task("PA", "Mac 断开时");
    retitle(&pc, "PA", &shared, "PC 先改");
    retitle(&mac, "PA", &shared, "Mac 后改");
    retitle(&mac, "PA", &second, "Mac 先改");
    retitle(&pc, "PA", &second, "PC 后改");

    // 一、同样的分工。旧码作废。
    let (again, address) = open(&mac, &m);
    assert_ne!(again, code);
    assert_eq!(
        code_of(p.connect(&user(), &address, &code, None)),
        "DESK_CODE_REJECTED"
    );
    let joined = p.connect(&user(), &address, &again, None).unwrap();
    assert_eq!(joined["site"], 0, "{joined}");
    wait_joined(&m);
    both(&p, &m);
    let four = ["Mac 后改", "Mac 断开时", "PC 后改", "PC 断开时"];
    assert_eq!(titles(&pc, "PA"), four);
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));
    assert_eq!(
        m.status(&user()).unwrap()["site"],
        1,
        "each keeps its number"
    );

    // 二、换过来：PC 托管，Mac 连过去。机器号仍然不变。
    leave(&p, &pc);
    leave(&m, &mac);
    mac.seed_task("PA", "Mac 第三轮");
    pc.seed_task("PA", "PC 第三轮");
    let (_, _, joined) = pair(&pc, &p, &m);
    assert_eq!(
        (&joined["site"], &joined["projects"]),
        (&json!(1), &json!(["PA"]))
    );
    both(&m, &p);
    assert_eq!(p.status(&user()).unwrap()["site"], 0);
    assert_eq!(titles(&mac, "PA").len(), 6);
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));

    // 三、Mac 换成一台全新的，由它连过来：它不会拿到 PC 或旧 Mac 用过的号。
    leave(&m, &mac);
    leave(&p, &pc);
    let new = world("lan-again-new", &[]);
    let n = desk(&new, "新电脑", &Wire::new());
    let (_, _, joined) = pair(&pc, &p, &n);
    assert_eq!(joined["site"], 2, "{joined}");
    both(&p, &n);
    assert_eq!(p.status(&user()).unwrap()["site"], 0);
    assert_eq!(tasks(&new, "PA"), tasks(&pc, "PA"));
    new.seed_task("PA", "新电脑建的");
    pc.seed_task("PA", "PC 最后");
    both(&n, &p);
    let all = tasks(&pc, "PA");
    assert_eq!((all.len(), &tasks(&new, "PA")), (8, &all));
    let keys: std::collections::BTreeSet<&String> = all.iter().map(|t| &t.0).collect();
    assert_eq!(keys.len(), 8, "{all:?}");
}

/// 原来走自建中继的两台退出后改用局域网；再退出、回到中继（同一台先开、另一台重新加入）。
#[test]
fn switching_between_the_relay_and_the_lan_keeps_everything() {
    let relay = MemoryRelay::new(false);
    let (mac, pc) = (
        world("lan-switch-mac", &[]),
        world("lan-switch-pc", &[("PA", "PA", true)]),
    );
    pc.seed_task("PA", "任务 1");
    let over_relay =
        |w: &World, name: &str| desk_with(w, name, Arc::new(relay.clone()), MANUAL, None);
    let (m, p) = (over_relay(&mac, "Mac"), over_relay(&pc, "台式机"));
    let on = p.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    m.join(&user(), on["pairingCode"].as_str().unwrap(), None)
        .unwrap();
    let s = m.status(&user()).unwrap();
    assert_eq!(
        (&s["link"], &s["hosting"]),
        (&json!("relay"), &json!(false))
    );
    assert_eq!(
        peers(&s),
        [(0, "台式机".into(), false)],
        "a relay cannot tell when"
    );
    // 同一个空间里退出再加入：拿回原来的号。
    m.leave(&user()).unwrap();
    pc.seed_task("PA", "任务 2");
    p.sync_now(&user()).unwrap();
    let code = p.pairing_code(&user(), None).unwrap();
    let back = m
        .join(&user(), code["pairingCode"].as_str().unwrap(), None)
        .unwrap();
    assert_eq!(back["site"], 1, "{back}");
    assert_eq!(titles(&mac, "PA").len(), 2);
    m.leave(&user()).unwrap();
    p.leave(&user()).unwrap();
    drop((m, p));

    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    mac.seed_task("PA", "任务 3");
    pair(&mac, &m, &p);
    p.sync_now(&user()).unwrap();
    assert_eq!(titles(&pc, "PA"), ["任务 1", "任务 2", "任务 3"]);
    m.leave(&user()).unwrap();
    p.leave(&user()).unwrap();
    drop((m, p));

    let (m, p) = (over_relay(&mac, "Mac"), over_relay(&pc, "台式机"));
    pc.seed_task("PA", "任务 4");
    let on = p.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    m.join(&user(), on["pairingCode"].as_str().unwrap(), None)
        .unwrap();
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));
    assert_eq!(titles(&mac, "PA").len(), 4);
}

/// 只有连过去的那台退出：主机照旧开着，用同一个码能再连回来，退出期间两边的修改都在。
#[test]
fn the_connecting_computer_can_leave_and_come_back_with_the_same_code() {
    let (mac, pc) = (
        world("lan-back-mac", &[]),
        world("lan-back-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    let key = pc.seed_task("PA", "一");
    let (code, address, _) = pair(&mac, &m, &p);
    p.leave(&user()).unwrap();
    retitle(&pc, "PA", &key, "PC 退出时改的");
    mac.seed_task("PA", "Mac 这时加的");
    m.sync_now(&user()).unwrap();
    let back = p.connect(&user(), &address, &code, None).unwrap();
    assert_eq!(back["site"], 0, "{back}");
    for d in [&m, &p] {
        let r = d.sync_now(&user()).unwrap();
        assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    }
    assert_eq!(titles(&pc, "PA"), ["Mac 这时加的", "PC 退出时改的"]);
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));
}

/// PC 的库比主机上它自己的记录旧。`rejoin`：退出、用原码连回来；不然什么都不做，只等下一轮。
fn an_older_database_catches_up(name: &str, rejoin: bool) {
    let (mac, pc) = (
        world(&format!("{name}-mac"), &[]),
        world(&format!("{name}-pc"), &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    let (code, address, _) = pair(&mac, &m, &p);
    pc.seed_task("PA", "1");
    let backup = pc.backup();
    pc.seed_task("PA", "2");
    // 备份之前的那次写入还没传：两次写入进了同一批，丢的是这一批的后半段。
    p.sync_now(&user()).unwrap();
    m.sync_now(&user()).unwrap();
    assert_eq!(titles(&mac, "PA"), ["1", "2"]);
    drop(p);
    let pc = pc.restore(&backup);
    assert_eq!(titles(&pc, "PA"), ["1"]);

    let wire = Wire::new();
    let p = desk(&pc, "台式机", &wire);
    if rejoin {
        p.leave(&user()).unwrap();
        p.connect(&user(), &address, &code, None).unwrap();
    } else {
        p.sync_now(&user()).unwrap();
    }
    assert_eq!(titles(&pc, "PA"), ["1", "2"]);
    pc.seed_task("PA", "3");
    for d in [&p, &m, &p] {
        let r = d.sync_now(&user()).unwrap();
        assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    }
    assert_eq!(titles(&mac, "PA"), ["1", "2", "3"]);
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));
    let before = wire.count();
    p.sync_now(&user()).unwrap();
    assert_eq!(wire.count() - before, 1, "nothing is read over and over");
}

/// 恢复了较早的整库备份，或断电丢了最后几次写入：主机上还留着的那几条下一轮自己补回来，之后取的编号不撞。
#[test]
fn a_database_older_than_the_host_catches_up_by_itself() {
    an_older_database_catches_up("lan-older", false);
}

/// 同上，但先退出、再用原码连回来：以前那条流上的记录照样补回来。
#[test]
fn an_older_database_catches_up_after_leaving_and_connecting_again() {
    an_older_database_catches_up("lan-older-again", true);
}

/// 补回来的记录收下了、还没应用时（这里是出站暂停）本机又写了东西：两边的都在，补回来的不会被当成早就有了。
#[test]
fn what_is_still_to_be_applied_survives_new_writes() {
    let (mac, pc) = (
        world("lan-older-busy-mac", &[]),
        world("lan-older-busy-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    let first = pc.seed_task("PA", "1");
    pair(&mac, &m, &p);
    let backup = pc.backup();
    pc.seed_task("PA", "2");
    p.sync_now(&user()).unwrap();
    drop(p);
    let pc = pc.restore(&backup);
    rusqlite::Connection::open(pc.dir.join("atm.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO sync_dirty (project_id, unit_type, unit_id)
             SELECT 'PA', 'wic', json_quote(id) FROM work_items",
            [],
        )
        .unwrap();
    let p = desk(&pc, "台式机", &Wire::new());
    let r = p.sync_now(&user()).unwrap();
    assert!(r.paused && r.received > 0 && r.applied == 0, "{r:?}");
    retitle(&pc, "PA", &first, "1 改过");
    p.resume(&user()).unwrap();
    for d in [&m, &p] {
        let r = d.sync_now(&user()).unwrap();
        assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    }
    assert_eq!(titles(&pc, "PA"), ["1 改过", "2"]);
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));
}

/// 库退回去之后、下一轮之前又写了东西：同一个位置两份内容，停下来说清楚怎么办，照着做就接着同步。
#[test]
fn writing_on_top_of_an_older_database_is_reported_with_the_way_out() {
    let (mac, pc) = (
        world("lan-taken-mac", &[]),
        world("lan-taken-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    let key = pc.seed_task("PA", "1");
    let (code, address, _) = pair(&mac, &m, &p);
    let backup = pc.backup();
    retitle(&pc, "PA", &key, "后来的标题");
    p.sync_now(&user()).unwrap();
    m.sync_now(&user()).unwrap();
    drop(p);
    let pc = pc.restore(&backup);
    let p = desk(&pc, "台式机", &Wire::new());
    retitle(&pc, "PA", &key, "恢复之后改的");
    let e = p.sync_now(&user()).unwrap_err();
    let (_, code_, message) = atm_sync::desk_admin::public_error(&e);
    assert_eq!(code_, "DESK_STREAM_TAKEN");
    assert!(message.contains("先退出同步，再重新连接"), "{message}");
    p.leave(&user()).unwrap();
    p.connect(&user(), &address, &code, None).unwrap();
    for d in [&m, &p] {
        let r = d.sync_now(&user()).unwrap();
        assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    }
    assert_eq!(titles(&pc, "PA"), ["恢复之后改的"]);
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));
}

/// 主机退出、重新开启过，码换了：连着的一台说清楚要先退出再用新码连，照着做就通（不是「再输一遍码」）。
#[test]
fn a_host_that_was_opened_again_tells_the_other_computer_how_to_reconnect() {
    let (mac, pc) = (
        world("lan-reopened-mac", &[]),
        world("lan-reopened-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    let (_, address, _) = pair(&mac, &m, &p);
    m.leave(&user()).unwrap();
    let (code, _) = open(&mac, &m);
    pc.seed_task("PA", "断开时建的");
    for e in [
        p.sync_now(&user()).map(|_| ()),
        p.set_address(&user(), &address).map(|_| ()),
    ] {
        let (_, got, message) = atm_sync::desk_admin::public_error(&e.unwrap_err());
        assert_eq!(got, "DESK_CODE_CHANGED", "{message}");
        assert!(message.contains("先在这台退出同步"), "{message}");
    }
    p.leave(&user()).unwrap();
    p.connect(&user(), &address, &code, None).unwrap();
    wait_joined(&m);
    m.sync_now(&user()).unwrap();
    assert_eq!(titles(&mac, "PA"), ["断开时建的"]);
}

/// 主机的中继数据打不开（这里换成一个目录）：状态说清楚，不当作没开。
#[test]
fn a_relay_that_cannot_be_opened_shows_in_the_status() {
    let w = world("lan-broken", &[]);
    let d = desk(&w, "Mac", &Wire::new());
    open(&w, &d);
    drop(d);
    let file = w.dir.join("sync").join("lan-relay.sqlite");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir.join("sync").join(format!("lan-relay.sqlite{suffix}")));
    }
    std::fs::create_dir(&file).unwrap();
    let d = desk(&w, "Mac", &Wire::new());
    assert_eq!(code_of(d.start()), "DESK_RELAY_UNAVAILABLE");
    let s = d.status(&user()).unwrap();
    assert_eq!(s["problem"]["code"], "DESK_RELAY_UNAVAILABLE", "{s}");
    std::fs::remove_dir(&file).unwrap();
    d.host(&user(), None).unwrap();
    assert_eq!(d.status(&user()).unwrap()["problem"], Value::Null);
}

/// 两台以前各自是别的空间里的 0 号：主机拿回 0 号，连过来的那台另取一个；两边的编号不相撞。
#[test]
fn two_computers_that_both_were_number_zero_do_not_share_it() {
    let (mac, pc) = (
        world("lan-zero-mac", &[]),
        world("lan-zero-pc", &[("PA", "PA", true)]),
    );
    for (w, name) in [(&mac, "Mac"), (&pc, "台式机")] {
        let relay = MemoryRelay::new(false);
        let d = desk_with(w, name, Arc::new(relay), MANUAL, None);
        d.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
        d.leave(&user()).unwrap();
    }
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    pc.seed_task("PA", "PC 的");
    let (_, _, joined) = pair(&mac, &m, &p);
    assert_eq!(joined["site"], 1, "{joined}");
    assert_eq!(m.status(&user()).unwrap()["site"], 0);
    mac.seed_task("PA", "Mac 的");
    pc.seed_task("PA", "PC 又一个");
    for d in [&m, &p, &m] {
        let r = d.sync_now(&user()).unwrap();
        assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    }
    assert_eq!(titles(&mac, "PA").len(), 3);
    assert_eq!(tasks(&mac, "PA"), tasks(&pc, "PA"));
}

/// 停止托管（还没有人连过来）：码与中继数据都没了，端口还回去；之后可以改去连别人。
#[test]
fn hosting_can_be_stopped_before_anyone_connects() {
    let w = world("lan-stop", &[("PA", "PA", true)]);
    let d = desk(&w, "Mac", &Wire::new());
    open(&w, &d);
    assert_eq!(
        code_of(d.connect(
            &user(),
            "192.168.1.2",
            &LanCode::generate().unwrap().display(),
            None
        )),
        "DESK_HOSTING"
    );
    d.leave(&user()).unwrap();
    assert_eq!(d.status(&user()).unwrap()["hosting"], false);
    assert!(!w.dir.join("sync").join("lan-relay.sqlite").exists());
    drop(bind(Some(ip_of(&w)), 8790).expect("the port is free again"));
    assert_eq!(code_of(d.leave(&user())), "DESK_NOT_ENABLED");
}

/// 主机的中继数据不见了（手工删了文件）：两边都停下来说清楚，不会当成一个空的空间接着发。
#[test]
fn losing_the_relay_file_is_reported_on_both_sides() {
    let (mac, pc) = (
        world("lan-gone-mac", &[]),
        world("lan-gone-pc", &[("PA", "PA", true)]),
    );
    let (m, p) = (
        desk(&mac, "Mac", &Wire::new()),
        desk(&pc, "台式机", &Wire::new()),
    );
    pair(&mac, &m, &p);
    drop((m, p));
    for f in [
        "lan-relay.sqlite",
        "lan-relay.sqlite-wal",
        "lan-relay.sqlite-shm",
    ] {
        let _ = std::fs::remove_file(mac.dir.join("sync").join(f));
    }
    let m = desk(&mac, "Mac", &Wire::new());
    m.start().unwrap();
    assert_eq!(code_of(m.sync_now(&user())), "DESK_RELAY_LOST");
    let p = desk(&pc, "台式机", &Wire::new());
    assert_eq!(code_of(p.sync_now(&user())), "DESK_RELAY_LOST");
    // 照提示做：两边退出、重新连。
    p.leave(&user()).unwrap();
    m.leave(&user()).unwrap();
    pair(&mac, &m, &p);
}

/// 客户端与中继的线格式对得上：同一个 [`RelayClient`]，建、读、改、删、列，以及每一种错误码。
#[test]
fn the_relay_speaks_what_the_client_expects() {
    let w = world("lan-contract", &[]);
    let code = LanCode::generate().unwrap().derive();
    let relay = Relay::open(
        &w.dir.join("r.sqlite"),
        &code.space_id,
        &code.token,
        schema(),
    )
    .unwrap();
    relay.introduce(Some(1), 2);
    let listener = bind(Some(LOOPBACK), 0).unwrap();
    let port = listener.local_addr().unwrap().port();
    let _server = Server::start(Arc::new(relay), listener).unwrap();
    let client = |token: &str, schema: i64| {
        RelayClient::lan(
            RelayClientOptions {
                base_url: format!("127.0.0.1:{port}"),
                app_id: "atm".into(),
                token: token.into(),
                transport: Arc::new(Wire::new()),
                timeout: None,
                lifetime: None,
            },
            schema,
            Some(0),
        )
        .unwrap()
    };
    let c = client(&code.token, schema());
    let space = format!("atm2/{}/", code.space_id);
    let (roster, batch) = (format!("{space}roster"), format!("{space}p/x/b/s/1"));
    let old = format!("{space}v/x/1");
    let data = json!({"文": "本", "n": [1, 2.5, null]});

    assert_eq!(c.get_document(&roster, None).unwrap().map(|d| d.data), None);
    let made = c.put_document(&roster, 0.0, &data).unwrap();
    assert_eq!(
        (made.meta.key.as_str(), made.data.as_ref()),
        (roster.as_str(), Some(&data))
    );
    let read = c.get_document(&roster, None).unwrap().unwrap();
    assert_eq!(
        (read.meta.revision, read.data.as_ref()),
        (made.meta.revision, Some(&data))
    );
    let changed = c
        .put_document(&roster, made.meta.revision, &json!(2))
        .unwrap();
    assert!(changed.meta.revision > made.meta.revision);
    let e = c
        .put_document(&roster, made.meta.revision, &json!(3))
        .unwrap_err();
    assert_eq!((e.status, e.code), (409, RelayErrorCode::RevisionConflict));
    assert_eq!(e.current.unwrap().revision, changed.meta.revision);
    c.put_document(&batch, 0.0, &data).unwrap();
    let kept = c.put_document(&old, 0.0, &data).unwrap();
    let e = c.delete_document(&batch, 2.0).unwrap_err();
    assert_eq!((e.status, e.code), (403, RelayErrorCode::Forbidden));
    let e = c
        .put_document(
            &format!("{space}p/big"),
            0.0,
            &json!("x".repeat(257 * 1024)),
        )
        .unwrap_err();
    assert_eq!((e.status, e.code), (413, RelayErrorCode::PayloadTooLarge));

    c.refresh(&space).unwrap();
    let keys = |c: &RelayClient, prefix: &str| -> Vec<String> {
        c.list_documents(prefix)
            .unwrap()
            .into_iter()
            .map(|d| d.key)
            .collect()
    };
    assert_eq!(
        keys(&c, &space),
        [batch.clone(), roster.clone(), old.clone()]
    );
    assert_eq!(
        keys(&c, &format!("{space}p/")),
        std::slice::from_ref(&batch)
    );
    assert_eq!(c.revision_here(&roster), Some(changed.meta.revision));
    assert_eq!(c.host(), (Some(1), 2));
    assert!(c.delete_document(&old, kept.meta.revision).unwrap());
    assert!(
        !c.delete_document(&old, kept.meta.revision).unwrap(),
        "already gone"
    );
    c.refresh(&space).unwrap();
    assert_eq!(keys(&c, &space), [batch.clone(), roster]);
    assert_eq!(c.usage().unwrap().unwrap().documents, 2);
    // 不用键表时的分页列表同样能用（`atm-relay` 的形状）。
    let probe = c.probe().unwrap();
    assert_eq!(probe.server, "atm-lan");

    let e = client("wrong", schema()).refresh(&space).unwrap_err();
    assert_eq!((e.status, e.code), (401, RelayErrorCode::Unauthorized));
    let e = client(&code.token, schema() - 1)
        .refresh(&space)
        .unwrap_err();
    assert_eq!((e.status, e.code), (412, RelayErrorCode::SchemaMismatch));
}

/// 五万以上的键照样列得全：第一次几页，之后每轮一个请求（合成数据，直接写进中继的库）。
#[test]
fn more_than_fifty_thousand_documents_do_not_stop_the_client() {
    let w = world("lan-many", &[]);
    let code = LanCode::generate().unwrap().derive();
    let file = w.dir.join("r.sqlite");
    let relay = || Relay::open(&file, &code.space_id, &code.token, schema()).unwrap();
    drop(relay());
    const N: usize = 60_001;
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute(
            &format!(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {N})
                 INSERT INTO docs (key, revision, data, size, at)
                 SELECT 'atm2/{}/p/x/b/s/' || i, i, '1', 1, '' FROM n",
                code.space_id
            ),
            [],
        )
        .unwrap();
    let listener = bind(Some(LOOPBACK), 0).unwrap();
    let port = listener.local_addr().unwrap().port();
    let _server = Server::start(Arc::new(relay()), listener).unwrap();
    let wire = Wire::new();
    let c = RelayClient::lan(
        RelayClientOptions {
            base_url: format!("127.0.0.1:{port}"),
            app_id: "atm".into(),
            token: code.token.clone(),
            transport: Arc::new(wire.clone()),
            timeout: None,
            lifetime: None,
        },
        schema(),
        None,
    )
    .unwrap();
    let space = format!("atm2/{}/", code.space_id);
    c.refresh(&space).unwrap();
    assert_eq!(
        (c.list_documents(&space).unwrap().len(), wire.count()),
        (N, 4)
    );
    c.refresh(&space).unwrap();
    assert_eq!(
        (c.list_documents(&space).unwrap().len(), wire.count()),
        (N, 5)
    );
}
