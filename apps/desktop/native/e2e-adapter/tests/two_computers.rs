//! 两台电脑接力的整条路，照用户的做法走一遍：Mac 显示码、PC 输入、Agent 交出任务、PC 关机、Mac 上的另一个 Agent
//! 接着做完、PC 开机后看到结果。两边都是真实的进程、真实的 atm-mcp 桥和真实的局域网中继（只听回环地址）。

#[path = "../../http/tests/support/bridge_process.rs"]
mod bridge_process;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use bridge_process::{Bridge, shim};
use serde_json::{Value, json};

const TOKEN: &str = "two-computers-user";

/// 一台电脑：它的数据根、它的服务进程、它的界面端口。
struct Computer {
    name: &'static str,
    root: PathBuf,
    port: u16,
    process: Option<Child>,
}

impl Drop for Computer {
    fn drop(&mut self) {
        self.power_off();
    }
}

impl Computer {
    fn new(dir: &Path, name: &'static str) -> Computer {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .unwrap()
            .port();
        let mut c = Computer {
            name,
            root: dir.join(name).join("v3"),
            port,
            process: None,
        };
        std::fs::create_dir_all(c.root.parent().unwrap()).unwrap();
        c.power_on();
        c
    }

    fn power_on(&mut self) {
        let log = std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.root.with_extension("log"))
            .unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_atm-core-e2e"))
            .arg("--n")
            .arg(&self.root)
            .arg("--legacy")
            .arg(self.root.with_extension("none"))
            .args(["--port", &self.port.to_string()])
            .args(["--origin", "http://127.0.0.1:1"])
            .args(["--user-token", TOKEN])
            .args(["--name", self.name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.process = Some(child);
        wait(&format!("{} is up", self.name), || {
            request(self.port, "GET", "/api/v1/desk/status", None).is_some_and(|r| r.0 == 200)
        });
    }

    /// 直接断电：不收尾，不交接。
    fn power_off(&mut self) {
        if let Some(mut child) = self.process.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn user(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, body) = request(self.port, method, path, body).expect("an answer");
        assert_eq!(status, 200, "{} {method} {path}: {body}", self.name);
        body
    }

    fn desk(&self) -> Value {
        self.user("GET", "/api/v1/desk/status", None)
    }

    /// 做一份整库备份，返回它的 id。
    fn backup(&self) -> String {
        let (status, body) =
            request(self.port, "POST", "/api/v1/backups", Some(json!({}))).unwrap();
        assert_eq!(status, 201, "{body}");
        body["id"].as_str().unwrap().to_owned()
    }

    /// 「待上传」为 0：写下的都已经在另一台的磁盘上了，可以关机。
    fn wait_uploaded(&self) {
        wait(&format!("{} has uploaded", self.name), || {
            let s = self.desk();
            s["enabled"] == json!(true) && s["pendingUpload"] == json!(0)
        });
    }

    fn agent(&self, client: &str) -> Bridge {
        let mut command = Command::new(&shim().0);
        command
            .args(["--profile", "core"])
            .env("ATM3_DATA_DIR", &self.root)
            .env("ATM_DATA_DIR", self.root.with_extension("none"));
        let mut b = Bridge::spawn(command);
        b.initialize(client);
        b
    }

    fn task(&self, key: &str) -> Option<Value> {
        let (project, _) = key.split_once("-T-")?;
        // 第二台建的任务，键里带着机器号：`FRESH-S1-T-0001`。
        let project = project.split_once("-S").map_or(project, |(p, _)| p);
        let path = format!("/api/v1/projects/{project}/ui/work-items/{key}");
        request(self.port, "GET", &path, None)
            .filter(|(status, _)| *status == 200)
            .map(|(_, body)| body)
    }
}

/// 一次 HTTP/1.1 往返；连不上是 `None`。
fn request(port: u16, method: &str, path: &str, body: Option<Value>) -> Option<(u16, Value)> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(60))).ok()?;
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .ok()?;
    let mut reply = Vec::new();
    s.read_to_end(&mut reply).ok()?;
    let reply = String::from_utf8(reply).ok()?;
    let (head, body) = reply.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, serde_json::from_str(body).unwrap_or(Value::Null)))
}

fn wait(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !check() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn ok(b: &mut Bridge, tool: &str, args: Value) -> Value {
    let r = b.call(tool, args);
    assert_ne!(r["isError"], json!(true), "{tool}: {r}");
    r["structuredContent"].clone()
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Agent 在自己的终端里原样执行一条命令：Windows 上是系统自带的 PowerShell，Mac 上是 zsh。
fn terminal(cwd: &Path, command: &str) {
    let shell: (PathBuf, &[&str]) = match std::env::var_os("SystemRoot") {
        Some(root) => (
            Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
            &["-NoProfile", "-NonInteractive", "-Command"],
        ),
        None if Path::new("/bin/zsh").exists() => ("/bin/zsh".into(), &["-c"]),
        None => ("/bin/sh".into(), &["-c"]),
    };
    let out = Command::new(shell.0)
        .args(shell.1)
        .arg(command)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{command}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_task_started_on_the_pc_is_finished_on_the_mac_while_the_pc_is_off() {
    let d = dir("two-computers");
    let mut pc = Computer::new(&d, "PC");
    let mac = Computer::new(&d, "Mac mini");

    // PC 上做到一半。
    let on_pc = d.join("pc-src").join("relay");
    std::fs::create_dir_all(&on_pc).unwrap();
    git(&on_pc, &["init", "-q", "-b", "main"]);
    std::fs::write(on_pc.join("main.txt"), "one\n").unwrap();
    git(&on_pc, &["add", "-A"]);
    git(&on_pc, &["commit", "-q", "-m", "one"]);
    // 没有远端，改动也没提交。
    std::fs::write(on_pc.join("main.txt"), "one\ntwo\n").unwrap();
    std::fs::write(on_pc.join("timeout.txt"), "half\n").unwrap();
    let mut claude = pc.agent("claude-code");
    ok(
        &mut claude,
        "atm_begin",
        json!({ "cwd": on_pc, "allow_project_create": true }),
    );
    let created = ok(
        &mut claude,
        "atm_task_create",
        json!({ "items": [{ "title": "写接口", "status": "IN_PROGRESS" }] }),
    );
    let task = created["refs"]["1"].as_str().unwrap().to_owned();

    // 配对：Mac 显示地址和码，PC 输入，Mac 自己加入。
    let hosted = mac.user("POST", "/api/v1/desk/host", Some(json!({})));
    let lan = hosted["port"].as_u64().unwrap() as u16;
    pc.user(
        "POST",
        "/api/v1/desk/connect",
        Some(json!({ "address": format!("127.0.0.1:{lan}"), "code": hosted["code"] })),
    );
    wait("the Mac has joined and has the task", || {
        mac.desk()["enabled"] == json!(true) && mac.task(&task).is_some()
    });
    wait("the PC knows the Mac by name", || {
        pc.desk()["peers"][0]["name"] == json!("Mac mini")
    });
    // 局域网端口上只有中继：界面与 Agent 的接口都不在这里。
    for path in ["/api/v1/desk/status", "/api/v1/projects", "/mcp"] {
        let (status, _) = request(lan, "GET", path, None).unwrap();
        assert!(matches!(status, 401 | 404), "{path}: {status}");
    }

    // 交给 Mac，传完就关机。
    let handed = ok(
        &mut claude,
        "atm_task_patch",
        json!({ "task_key": task, "operation": "assign", "assign_to": "mac mini", "note": "还差超时处理" }),
    );
    assert_eq!(handed["assigned"]["to"], json!("Mac mini"), "{handed}");
    assert!(handed["assigned"]["code"].is_string(), "{handed}");
    pc.wait_uploaded();
    drop(claude);
    pc.power_off();
    wait("the Mac has taken the task over", || {
        mac.task(&task)
            .is_some_and(|t| t["assignedTo"]["here"] == json!(true))
    });

    // Mac 上换了一个 Agent，只说一句「接着做」：第一次在这个仓库里开工，照报错里的参数再来一次。
    let on_mac = d.join("mac-src").join("relay");
    std::fs::create_dir_all(&on_mac).unwrap();
    git(&on_mac, &["init", "-q", "-b", "main"]);
    let mut codex = mac.agent("codex-mcp-client");
    let refused = codex.call(
        "atm_begin",
        json!({ "cwd": on_mac, "allow_project_create": true }),
    );
    assert_eq!(refused["isError"], json!(true), "{refused}");
    let fix = &refused["structuredContent"]["fix"]["call"];
    assert_eq!(fix["name"], json!("atm_begin"), "{refused}");
    let begun = ok(&mut codex, "atm_begin", fix["arguments"].clone());
    assert_eq!(begun["next"][0], json!(task), "{begun}");
    let assigned = &begun["assigned"][0];
    assert_eq!(
        (&assigned["key"], &assigned["from"]),
        (&json!(task), &json!("PC")),
        "{begun}"
    );
    assert!(
        assigned["note"].to_string().contains("还差超时处理"),
        "{begun}"
    );
    // 没提交的代码也过来了，照给的命令取：仍然是没提交的样子。
    terminal(&on_mac, assigned["code"].as_str().unwrap());
    for (file, text) in [("main.txt", "one\ntwo\n"), ("timeout.txt", "half\n")] {
        let got = std::fs::read_to_string(on_mac.join(file)).unwrap();
        assert_eq!(got.replace("\r\n", "\n"), text, "{file}");
    }
    assert_eq!(
        git(&on_mac, &["status", "--porcelain"]),
        "M  main.txt\nA  timeout.txt\n"
    );
    assert_eq!(git(&on_mac, &["log", "--format=%s"]), "one\n");
    // Codex 一个进程承载多个对话，写入要带 session。
    let session = &begun["session"];
    for patch in [
        json!({ "session": session, "task_key": task, "operation": "start" }),
        json!({ "session": session, "task_key": task, "operation": "complete", "evidence": ["超时处理写完，测试全绿"] }),
    ] {
        ok(&mut codex, "atm_task_patch", patch);
    }
    ok(
        &mut codex,
        "atm_end",
        json!({ "session": session, "summary": "做完了" }),
    );

    // PC 开机：不用做什么，任务已经是完成的，证据也在。
    pc.power_on();
    wait("the PC sees the finished task", || {
        pc.task(&task)
            .is_some_and(|t| t.to_string().contains("\"DONE\""))
    });
    let mut claude = pc.agent("claude-code");
    let begun = ok(&mut claude, "atm_begin", json!({ "cwd": on_pc }));
    assert!(!begun["next"].to_string().contains(&task), "{begun}");

    // 反过来，从一个空目录开始：Mac 上建项目，之后才 `git init`，提交过一次，又写了一半交给 PC。
    let fresh = d.join("mac-src").join("fresh");
    std::fs::create_dir_all(&fresh).unwrap();
    let mut codex = mac.agent("codex-mcp-client");
    let begun = ok(
        &mut codex,
        "atm_begin",
        json!({ "cwd": fresh, "allow_project_create": true }),
    );
    let (project, session) = (&begun["project"], &begun["session"]);
    let created = ok(
        &mut codex,
        "atm_task_create",
        json!({ "session": session, "items": [{ "title": "从零开始", "status": "IN_PROGRESS" }] }),
    );
    let task = created["refs"]["1"].as_str().unwrap().to_owned();
    git(&fresh, &["init", "-q", "-b", "main"]);
    std::fs::write(fresh.join("new.txt"), "one\n").unwrap();
    git(&fresh, &["add", "-A"]);
    git(&fresh, &["commit", "-q", "-m", "one"]);
    std::fs::write(fresh.join("new.txt"), "half\n").unwrap();
    ok(
        &mut codex,
        "atm_progress_add",
        json!({ "session": session, "task_key": task, "summary": "写了一半" }),
    );
    let handed = ok(
        &mut codex,
        "atm_task_patch",
        json!({ "session": session, "task_key": task, "operation": "assign", "assign_to": "PC" }),
    );
    assert!(handed["assigned"]["code"].is_string(), "{handed}");
    wait("the PC has been given the new task", || {
        pc.task(&task)
            .is_some_and(|t| t["assignedTo"]["here"] == json!(true))
    });
    let above = d.join("pc-src");
    let args = json!({ "cwd": above, "project": project });
    let begun = ok(&mut claude, "atm_begin", args);
    // 任务先到，代码随后。
    let of = json!({ "project": project, "session": begun["session"] });
    wait("the code has arrived too", || {
        let brief = ok(&mut claude, "atm_brief", of.clone());
        let hint = brief["assigned"][0]["code"].as_str().unwrap_or_default();
        hint.contains("allow_project_create:true")
    });
    let here = above.join("fresh");
    std::fs::create_dir_all(&here).unwrap();
    git(&here, &["init", "-q", "-b", "main"]);
    let args = json!({
        "cwd": here, "project": project, "session": begun["session"], "allow_project_create": true
    });
    let begun = ok(&mut claude, "atm_begin", args);
    let command = begun["assigned"][0]["code"].as_str().unwrap();
    terminal(&here, command);
    let got = std::fs::read_to_string(here.join("new.txt")).unwrap();
    assert_eq!(got.replace("\r\n", "\n"), "half\n");
    // 仍然没提交；两台各有自己的项目标记，都不在代码里。
    for place in [&fresh, &here] {
        let status = git(place, &["status", "--porcelain", "--branch"]);
        assert_eq!(status.lines().count(), 2, "{status}");
        assert!(status.ends_with(" new.txt\n"), "{status}");
        assert_eq!(git(place, &["ls-files"]), "new.txt\n");
        assert!(place.join(".ayanami-task/project.json").exists());
    }
}

/// 当主机的那台库坏了，从备份恢复：不用重新配对。备份之后的任务从另一台补回来，两边之后写的照样互通，编号不重。
#[test]
fn a_host_recovered_from_a_backup_goes_on_with_the_other_computer() {
    let d = dir("recovered-host");
    let pc = Computer::new(&d, "PC");
    let mut mac = Computer::new(&d, "Mac mini");
    let create = |on: &Computer, title: &str| {
        let src = d.join(format!("{} src", on.name)).join("shop");
        std::fs::create_dir_all(&src).unwrap();
        let mut agent = on.agent("claude-code");
        let mut args = json!({ "cwd": src, "allow_project_create": true });
        if on.name == "Mac mini" {
            args["project"] = json!("SHOP");
        }
        let begun = ok(&mut agent, "atm_begin", args);
        let items = json!([{ "title": title }]);
        let args = json!({ "session": begun["session"], "items": items });
        let made = ok(&mut agent, "atm_task_create", args);
        made["refs"]["1"].as_str().unwrap().to_owned()
    };
    let first = create(&pc, "一");
    let hosted = mac.user("POST", "/api/v1/desk/host", Some(json!({})));
    pc.user(
        "POST",
        "/api/v1/desk/connect",
        Some(json!({ "address": format!("127.0.0.1:{}", hosted["port"]), "code": hosted["code"] })),
    );
    wait("the Mac has the task", || mac.task(&first).is_some());
    let backup = mac.backup();
    let lost = create(&mac, "备份之后");
    wait("the PC has the later task", || pc.task(&lost).is_some());

    mac.power_off();
    let layout = atm_store::publication::Layout::new(&mac.root);
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(layout.data().join(format!("atm.sqlite{suffix}")));
    }
    std::fs::write(layout.database(), b"not a database").unwrap();
    let at = "2026-12-31T00:00:00.000Z";
    let options = atm_store::recover::RecoverOptions { at, pin_until: at };
    atm_store::recover::recover(&layout, &backup, options).unwrap();
    mac.power_on();

    let fresh = create(&mac, "恢复之后");
    assert!(![&first, &lost].contains(&&fresh), "{fresh}");
    wait("the lost task is back on the Mac", || {
        mac.task(&lost).is_some()
    });
    wait("the PC has the new task", || pc.task(&fresh).is_some());
}
