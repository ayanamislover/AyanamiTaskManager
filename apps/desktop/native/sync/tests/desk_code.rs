//! 半成品代码随任务过去（ADR-021 第 4 节）：真的 git 仓库、两个隔离的服务、经局域网主机。
//!
//! 交出去的一方仓库里除了几个对象和一个 ref 什么都不变；收到的一方照 brief 里那条命令原样执行，得到同样的工作树与同样
//! 没提交的改动，命令在这台系统自己的 shell 里跑（Windows 上 PowerShell 5.1 与 bash 各跑一遍，macOS 上是 zsh）。
//! 目录名都带空格与中文。

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use atm_domain::error::ErrorCode;
use atm_domain::gate::ChecklistStatus;
use atm_domain::principal::{JobId, Principal};
use atm_domain::time::Timestamp;
use atm_domain::work::Operation;
use atm_service::read::BriefRequest;
use atm_service::session::{BeginRequest, EndRequest, Outcome, ProjectSelector};
use atm_service::work::{AssignRequest, PatchItem, Target};
use atm_sync::desk_admin::DeskAdmin;
use serde_json::{Value, json};
use support::lan::{MANUAL, Wire, desk, desk_with, pair, scalar, titles};
use support::world::{World, agent, user, world};
use support::{MemoryRelay, TOKEN};

const MAC: &str = "Mac";
const PC: &str = "台式机";

/// 「网上」的仓库都在这个目录里：`https://example.invalid/<名字>`。
fn hosted() -> PathBuf {
    support::world::test_root().join("code-hosted")
}

/// 用例自己的 git：不受本机全局设置影响。
fn plain(cmd: &mut Command) -> &mut Command {
    static CONFIG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        std::fs::create_dir_all(hosted()).unwrap();
        let config = support::world::test_root().join("code-gitconfig");
        let far = hosted().display().to_string().replace('\\', "/");
        let text = format!(
            "[user]\nname = t\nemail = t@example.invalid\n[core]\nautocrlf = false\n[init]\ndefaultBranch = main\n\
             [url \"{far}/\"]\ninsteadOf = https://example.invalid/\n"
        );
        std::fs::write(&config, text).unwrap();
        config
    });
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", config)
        .env("GIT_TERMINAL_PROMPT", "0")
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = plain(Command::new("git").args(args).current_dir(dir))
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", said(&out));
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

/// 这台系统上用户会用的 shell，各是 `(名字, 命令行前缀)`。
fn shells() -> Vec<(&'static str, Vec<PathBuf>)> {
    #[cfg(windows)]
    {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let powershell = system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let args = ["-NoProfile", "-NonInteractive", "-Command"].map(PathBuf::from);
        let mut out = vec![("powershell", [vec![powershell], args.to_vec()].concat())];
        // Git for Windows 自带的 bash：`<根>/mingw64/libexec/git-core` 往上三层。
        let core = PathBuf::from(git(Path::new("."), &["--exec-path"]));
        let bash = core.ancestors().nth(3).unwrap().join("bin/bash.exe");
        if bash.exists() {
            out.push(("bash", vec![bash, "-c".into()]));
        }
        out
    }
    #[cfg(not(windows))]
    {
        let zsh = PathBuf::from("/bin/zsh");
        let shell = if zsh.exists() { zsh } else { "/bin/sh".into() };
        vec![("zsh", vec![shell, "-c".into()])]
    }
}

fn run(shell: &[PathBuf], dir: &Path, command: &str) -> String {
    let out = plain(Command::new(&shell[0]).args(&shell[1..]).arg(command))
        .current_dir(dir)
        .output()
        .unwrap();
    let ok = if out.status.success() { "成" } else { "败" };
    format!("{}[{ok}]", said(&out))
}

/// 不可压缩的内容，每次一样。
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed;
    let mut out = Vec::with_capacity(n + 8);
    while out.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend(x.to_le_bytes());
    }
    out.truncate(n);
    out
}

fn repo(w: &World) -> PathBuf {
    let dir = w.dir.join("我的 项目");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["config", "core.autocrlf", "false"]);
    std::fs::write(dir.join("a.txt"), "一\n").unwrap();
    std::fs::write(dir.join("b.txt"), "一\n").unwrap();
    std::fs::write(dir.join("gone.txt"), "一\n").unwrap();
    std::fs::write(dir.join(".gitignore"), "build/\n").unwrap();
    commit(&dir, "first");
    bind(w, &dir);
    dir
}

/// 有一个提交、没推送过的仓库，不登记给项目。
fn repo_only(w: &World) -> PathBuf {
    let dir = w.dir.join("老项目");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "一\n").unwrap();
    commit(&dir, "first");
    dir
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

/// 工作树里的文件，不含 `.git` 与被忽略的。
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let list = git(
        dir,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    );
    list.split('\0')
        .filter(|p| !p.is_empty() && !p.ends_with('/'))
        .filter_map(|p| Some((p.to_owned(), std::fs::read(dir.join(p)).ok()?)))
        .collect()
}

/// 用户看得见、摸得着的一切：HEAD、索引的每个字节、状态、分支、reflog、stash。
fn state(dir: &Path) -> (Vec<u8>, Vec<String>) {
    let index = std::fs::read(dir.join(".git/index")).unwrap();
    let asked = [
        &["symbolic-ref", "HEAD"][..],
        &["rev-parse", "HEAD"],
        &["branch", "-a", "-v"],
        &["reflog"],
        &["stash", "list"],
        &["--no-optional-locks", "status", "--porcelain=v2"],
    ];
    (index, asked.map(|a| git(dir, a)).to_vec())
}

/// 与 Agent 接口做的一样：带着开工时在哪个仓库。
fn begin(w: &World, cwd: &Path) -> String {
    let common = cwd.join(".git");
    begin_in_repo(w, cwd, common.is_dir().then_some(&*common))
}

fn begin_in_repo(w: &World, cwd: &Path, common: Option<&Path>) -> String {
    begin_as(w, cwd, common, None)
}

fn begin_as(w: &World, cwd: &Path, common: Option<&Path>, session: Option<&str>) -> String {
    let git = common.map(|common| atm_service::session::GitContext {
        available: true,
        common_dir: Some(common.display().to_string()),
        ..Default::default()
    });
    let r = w
        .service
        .begin(
            &agent(),
            BeginRequest {
                selector: ProjectSelector {
                    code: Some("PA".into()),
                    ..ProjectSelector::default()
                },
                cwd: Some(cwd.display().to_string()),
                git,
                session: session.map(Into::into),
                ..BeginRequest::new("claude")
            },
        )
        .unwrap();
    r.result["session"]["id"].as_str().unwrap().to_owned()
}

fn target(session: &str) -> Target {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    Target::new("PA", Some(session), format!("code-{n}"))
}

fn patch(w: &World, session: &str, key: &str, op: Operation) {
    w.service
        .patch_work_items(&agent(), &target(session), vec![PatchItem::new(key, op)])
        .unwrap();
}

/// 与 Agent 接口做的一样：先收拾代码，再交。返回回执里的 `assigned`。
fn hand(w: &World, session: &str, key: &str, to: &str) -> Value {
    let t = target(session);
    let git = w.service.pack_code(&agent(), &t, key, to).unwrap();
    let req = AssignRequest {
        task_key: key.into(),
        to: to.into(),
        note: Some("剩联调".into()),
        git,
    };
    w.service
        .assign_work_item(&agent(), &t, req)
        .unwrap()
        .result["assigned"]
        .clone()
}

fn brief(w: &World, session: &str) -> Value {
    let r = BriefRequest {
        session: Some(session.into()),
        max_chars: 5000,
        ..BriefRequest::default()
    };
    w.service.brief(&agent(), "PA", &r).unwrap()
}

/// 那台开工时看到的取法。
fn code(w: &World, session: &str) -> String {
    let b = brief(w, session);
    b["assigned"][0]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("{b}"))
        .to_owned()
}

fn pending(d: &DeskAdmin) -> i64 {
    let s = d.status(&user()).unwrap();
    s["pendingUpload"].as_i64().unwrap()
}

fn last_note(w: &World) -> String {
    w.service
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT summary FROM progress_updates ORDER BY created_at DESC, id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
        })
        .unwrap()
}

/// 中继上与代码有关的文档数。
fn mail(mac: &World) -> i64 {
    rusqlite::Connection::open(mac.dir.join("sync/lan-relay.sqlite"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM docs WHERE key LIKE 'atm2/%/h/%' AND data IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

/// 命令里写路径的样子。
fn slashed(dir: &Path) -> String {
    format!("\"{}\"", dir.display().to_string().replace('\\', "/"))
}

/// 取代码的命令开头：总写明在哪个仓库。
fn fetch(repo: &Path) -> String {
    format!("git -C {} fetch ", slashed(repo))
}

/// 收到的、待送的文件名。
fn kept(w: &World, sub: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(w.dir.join("sync/handoff").join(sub))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != "index")
        .collect();
    out.sort();
    out
}

fn tidy(w: &World, days: i64) {
    let at = atm_sync::time::now_ms() + days * 24 * 3600 * 1000;
    let me = Principal::system_job(JobId::Maintenance);
    w.service
        .tidy_code(&me, Timestamp::from_millis(at))
        .unwrap();
}

/// 这台上登记过项目的仓库。
fn bind(w: &World, repo: &Path) {
    let path = repo.display().to_string();
    let common = repo.join(".git").display().to_string();
    w.service
        .store()
        .write(move |tx| {
            tx.execute("DELETE FROM project_paths WHERE project_id = 'PA'", [])?;
            tx.execute(
                "INSERT INTO project_paths (id, project_id, path_key, canonical_path, git_common_dir, is_primary, last_seen_at)
                 VALUES ('PP', 'PA', ?1, ?1, ?2, 1, '2026-10-01T00:00:00.000Z')",
                [&path, &common],
            )
        })
        .unwrap();
}

struct Two {
    mac: World,
    pc: World,
    m: DeskAdmin,
    p: DeskAdmin,
    wire: Wire,
    key: String,
}

/// 测试目录在开发仓库里面：放一个指向不存在的地方的 `.git`，往上找仓库就停在这里，git 说「不在仓库里」。
fn fence(w: &World) {
    std::fs::write(w.dir.join(".git"), "gitdir: nowhere\n").unwrap();
}

/// 连好的两台；项目 `PA` 在 PC 上建，里面一个任务。
fn two(name: &str) -> Two {
    let mac = world(&format!("代码 {name} mac"), &[]);
    let pc = world(&format!("代码 {name} pc"), &[("PA", "PA", true)]);
    fence(&mac);
    fence(&pc);
    let key = pc.seed_task("PA", "写到一半");
    let wire = Wire::new();
    let (m, p) = (desk(&mac, MAC, &Wire::new()), desk(&pc, PC, &wire));
    pair(&mac, &m, &p);
    // 名册里多了 Mac：知道它叫什么才交得过去。
    p.sync_now(&user()).unwrap();
    // 交完不自己叫醒轮询：用例一步步来。
    mac.service.on_sync_soon(None);
    pc.service.on_sync_soon(None);
    Two {
        mac,
        pc,
        m,
        p,
        wire,
        key,
    }
}

impl Two {
    fn sync(&self) {
        self.p.sync_now(&user()).unwrap();
        self.m.sync_now(&user()).unwrap();
        self.p.sync_now(&user()).unwrap();
    }
}

/// 主路径，没有远端的仓库，来回一趟：暂存的、没暂存的、删掉的、新的二进制文件都原样到，仍然没提交；密钥与过大的新文件
/// 留下并点名；交出去的一方什么都没变。Mac 接着做完一半，同样的办法交回来。
#[test]
fn uncommitted_work_arrives_exactly_and_comes_back_the_same_way() {
    let t = two("来回");
    let dir = repo(&t.pc);
    // 仓库的钩子一个都不许跑。
    for hook in ["post-index-change", "reference-transaction", "pre-commit"] {
        let file = dir.join(".git/hooks").join(hook);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            "#!/bin/sh\necho ran >> \"$(git rev-parse --git-dir)/ran\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    std::fs::write(dir.join("a.txt"), "二\n").unwrap();
    git(&dir, &["add", "a.txt"]);
    std::fs::write(dir.join("a.txt"), "二\n三，没暂存\n").unwrap();
    let at = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    let same_moment = |text: &str| {
        std::fs::write(dir.join("b.txt"), text).unwrap();
        let file = std::fs::File::options().write(true).open(dir.join("b.txt"));
        file.unwrap().set_modified(at).unwrap();
    };
    same_moment("二\n");
    git(&dir, &["add", "b.txt"]);
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    std::fs::create_dir_all(dir.join("子 目录")).unwrap();
    std::fs::write(dir.join("子 目录/图 标.bin"), noise(70_000, 7)).unwrap();
    std::fs::create_dir_all(dir.join("build")).unwrap();
    std::fs::write(dir.join("build/out.o"), "忽略的").unwrap();
    // 不该带的：没跟踪的密钥、用户自己暂存了的密钥、过大的新文件、嵌套的仓库。
    std::fs::write(dir.join(".env"), "TOKEN=plain-secret-mark").unwrap();
    std::fs::write(dir.join("server.pem"), "plain-secret-mark").unwrap();
    git(&dir, &["add", "server.pem"]);
    // 暂存之后又改，时间与大小都一样（同一秒里改的就是这样）：git 看它比索引新才去比内容。
    same_moment("三\n");
    std::fs::write(dir.join("big.bin"), noise(11 * 1024 * 1024, 3)).unwrap();
    std::fs::create_dir_all(dir.join("vendor")).unwrap();
    git(&dir.join("vendor"), &["init", "-q"]);
    std::fs::write(dir.join("子 目录/.DS_Store"), "Finder").unwrap();
    let _ = std::fs::remove_file(dir.join(".git/ran"));

    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    let before = state(&dir);
    let r = hand(&t.pc, &s, &t.key, MAC);
    assert_eq!(state(&dir), before);
    assert!(!dir.join(".git/ran").exists(), "a hook ran");
    let carried = r["code"].as_str().unwrap();
    assert!(
        carried.contains("别关机") && carried.contains(&*dir.display().to_string()),
        "{r}"
    );
    let warning = r["warning"].as_str().unwrap();
    for name in [
        ".env（像密钥）",
        "server.pem（像密钥）",
        "big.bin（11 MB）",
        "vendor/",
    ] {
        assert!(warning.contains(name), "{warning}");
    }
    let note = last_note(&t.pc);
    assert!(
        note.starts_with("剩联调\n代码：分支 main @ ") && note.contains("；随任务带过去了（快照 "),
        "{note}"
    );
    assert!(note.contains("；没带：") && note.contains(".env"), "{note}");

    // 还没送到：待上传里看得见。
    let unsent = "SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'";
    assert_eq!(pending(&t.p), scalar(&t.pc, unsent) + 1);
    t.sync();
    assert_eq!(pending(&t.p), 0);
    assert_eq!(mail(&t.mac), 0, "taken from the relay");
    assert_eq!(kept(&t.mac, "in"), ["PA-T-0001.bundle", "PA-T-0001.json"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = t.mac.dir.join("sync/handoff/in/PA-T-0001.bundle");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    // Mac 上还没有仓库：先说怎么放好，在里面开工之后才给命令。
    let place = |name: &str| {
        let dir = t.mac.dir.join(format!("开 工 {name}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let shells = shells();
    let mut want = files(&dir);
    for left in [".env", "server.pem", "big.bin", "子 目录/.DS_Store"] {
        want.remove(left).unwrap();
    }
    assert!(!warning.contains(".DS_Store"), "{warning}");
    settle(&t.mac, &code(&t.mac, &begin(&t.mac, &workplace(&t.mac))));
    let (mut there, mut sm) = (PathBuf::new(), String::new());
    for (name, shell) in &shells {
        there = place(name);
        git(&there, &["init", "-q"]);
        bind(&t.mac, &there);
        sm = begin(&t.mac, &there);
        let command = code(&t.mac, &sm);
        assert!(command.starts_with(&fetch(&there)), "{command}");
        let b = brief(&t.mac, &sm);
        assert_eq!(b["currentTask"]["key"], json!(t.key), "{b}");
        assert!(b["currentTask"].get("code").is_none(), "said once: {b}");
        let out = run(shell, &there, &command);
        assert_eq!(files(&there), want, "{name}: {out}");
        assert!(!out.contains("fatal"), "{name}: {out}");
        // 没提交的仍然没提交，最上面是原来那个提交。
        assert_eq!(
            git(&there, &["log", "--format=%s"]),
            "first",
            "{name}: {out}"
        );
        assert_eq!(
            git(
                &there,
                &["-c", "core.quotepath=false", "status", "--porcelain"]
            ),
            "M  a.txt\nM  b.txt\nD  gone.txt\nA  \"子 目录/图 标.bin\"",
            "{name}"
        );
        // 又跑一遍什么都不变；在新分支上提交之后再跑，也不会把提交退掉。
        run(shell, &there, &command);
        assert_eq!(files(&there), want, "{name}");
        // 取过就不再提；分支删了、名字改了也一样。
        assert_eq!(take(&t.mac, &t.key, Some(&sm)), None);
        commit(&there, "Mac 上的提交");
        run(shell, &there, &command);
        assert_eq!(
            git(&there, &["log", "--format=%s"]),
            "Mac 上的提交\nfirst",
            "{name}"
        );
        git(&there, &["branch", "-m", "feat/mine"]);
        assert_eq!(take(&t.mac, &t.key, Some(&sm)), None);
    }
    patch(&t.mac, &sm, &t.key, Operation::Start);
    let b = brief(&t.mac, &sm);
    assert!(b["currentTask"].get("code").is_none(), "{b}");

    // 交回来：同一套。PC 的工作树里还是当初没提交的那些，先收起来：改动收走，当初没带走的密钥、大文件留在原地。
    std::fs::write(there.join("b.txt"), "Mac 改的，没提交\n").unwrap();
    let r = hand(&t.mac, &sm, &t.key, PC);
    assert!(r["code"].is_string() && r.get("warning").is_none(), "{r}");
    t.sync();
    assert_eq!(pending(&t.m), 0);
    let said = code(&t.pc, &s);
    let (stash, command) = put_away_first(&said);
    assert!(command.starts_with(&fetch(&dir)), "{command}");
    let (_, shell) = &shells[0];
    assert_eq!(state(&dir), before);
    let out = run(shell, &dir, stash);
    for left in [".env", "server.pem", "big.bin"] {
        assert!(dir.join(left).exists(), "{left}: {out}");
    }
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "一\n");
    // 收好以后只给取代码的命令。
    assert_eq!(code(&t.pc, &s), command);
    // 只切换过去、没跑完的：内容一样不少，只是多了快照那个提交。整条再跑一遍，才是没提交的样子。
    let (_, branch) = command
        .split_once(" switch --no-overwrite-ignore ")
        .unwrap();
    let branch = branch.split(';').next().unwrap();
    run(shell, &dir, command.split("; ").next().unwrap());
    git(&dir, &["switch", "-q", branch]);
    let carried = || {
        let mut all = files(&dir);
        for left in [".env", "server.pem", "big.bin"] {
            all.remove(left).unwrap();
        }
        all
    };
    assert_eq!(carried(), files(&there));
    let out = run(shell, &dir, command);
    assert_eq!(carried(), files(&there), "{out}");
    assert_eq!(
        git(&dir, &["status", "--porcelain"]),
        "M  b.txt\nA  server.pem\n?? .env\n?? big.bin\n?? vendor/"
    );
    assert_eq!(git(&dir, &["log", "--format=%s"]), "Mac 上的提交\nfirst");
}

/// 有远端：推送过的提交不重复送，命令先从远端取。干净的工作树、只有没推送的提交时，快照就是 HEAD。
#[test]
fn only_what_the_remote_lacks_is_sent() {
    let t = two("远端");
    let dir = repo(&t.pc);
    let url = "https://example.invalid/far.git";
    git(&dir, &["remote", "add", "origin", url]);
    let _ = std::fs::remove_dir_all(hosted().join("far.git"));
    git(&hosted(), &["init", "-q", "--bare", "far.git"]);
    std::fs::write(dir.join("asset.bin"), noise(2_000_000, 5)).unwrap();
    commit(&dir, "pushed");
    git(&dir, &["push", "-q", "origin", "main"]);
    git(&t.mac.dir, &["clone", "-q", url, "clone"]);
    let clone = t.mac.dir.join("clone");

    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    // 都推送了：什么都不送，也不说没带。
    let r = hand(&t.pc, &s, &t.key, MAC);
    let clean = dir.display().to_string();
    let none = format!("没有要带的：{clean} 里都已提交并推送");
    assert_eq!(
        r,
        json!({"to": MAC, "here": false, "count": 1, "code": none, "clean_dir": clean})
    );
    assert!(last_note(&t.pc).ends_with("，都已提交并推送"));
    assert_eq!(kept(&t.pc, "out"), [""; 0]);

    // 又推送了一次，Mac 的克隆还没跟上；接着有一个没推送的提交。
    std::fs::write(dir.join("b.txt"), "二\n").unwrap();
    commit(&dir, "pushed later");
    git(&dir, &["push", "-q", "origin", "main"]);
    std::fs::write(dir.join("b.txt"), "三\n").unwrap();
    commit(&dir, "not pushed");
    hand(&t.pc, &s, &t.key, MAC);
    let size = std::fs::read_dir(t.pc.dir.join("sync/handoff/out"))
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .max()
        .unwrap();
    assert!(size < 100_000, "{size}");
    t.sync();
    let sm = begin(&t.mac, &clone);
    // 这台还没登记过仓库：说从哪克隆，已经有克隆的就用它。
    let said = code(&t.mac, &sm);
    assert!(
        said.starts_with(NO_REPO)
            && said.contains("没有就 git clone \"https://example.invalid/far.git\"；"),
        "{said}"
    );
    // 登记过的：在那个仓库里取。那里还有没提交的改动时，先收起来；Finder 写的不算。
    bind(&t.mac, &clone);
    std::fs::write(clone.join(".DS_Store"), "Finder").unwrap();
    let mine = clone.join("mine.txt");
    std::fs::write(&mine, "这台自己的\n").unwrap();
    let said = code(&t.mac, &sm);
    let (stash, _) = put_away_first(&said);
    let want = format!(
        "git -C {} stash push -u -m \"atm PA-T-0001\"",
        slashed(&clone)
    );
    assert_eq!(stash, want);
    std::fs::remove_file(mine).unwrap();
    // 这台的仓库还没有远端（交过一次以后，那台才发布上去的）：命令自己加上。
    git(&clone, &["remote", "remove", "origin"]);
    let command = code(&t.mac, &sm);
    let git_c = format!("git -C {}", slashed(&clone));
    let want = format!("{git_c} remote add origin \"{url}\"; {git_c} fetch --all --no-auto-gc; ");
    assert!(command.starts_with(&want), "{command}");
    let (_, shell) = &shells()[0];
    let out = run(shell, &clone, &command);
    assert_eq!(
        git(&clone, &["log", "--format=%s"]),
        "not pushed\npushed later\npushed\nfirst",
        "{out}"
    );
    std::fs::remove_file(clone.join(".DS_Store")).unwrap();
    assert_eq!(files(&clone), files(&dir));
    assert_eq!(git(&clone, &["status", "--porcelain"]), "");
}

/// 太大：不送，交接照样成，说清为什么、怎么手工带；那句办法真的走得通。
#[test]
fn over_the_limit_it_says_how_to_do_it_by_hand() {
    let t = two("太大");
    let dir = repo(&t.pc);
    for n in 0..3 {
        std::fs::write(
            dir.join(format!("{n}.bin")),
            noise(9 * 1024 * 1024, 11 + 2 * n),
        )
        .unwrap();
    }
    commit(&dir, "large");
    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    let r = hand(&t.pc, &s, &t.key, MAC);
    let warning = r["warning"].as_str().unwrap();
    assert!(r.get("code").is_none(), "{r}");
    assert!(warning.contains("超过 24 MB"), "{warning}");
    assert!(last_note(&t.pc).contains("；没能带过去（超过 24 MB）"));
    assert_eq!(
        kept(&t.pc, "out").len(),
        1,
        "only the note to clean the ref"
    );
    // 原样又交了一次：旧的那条说明清掉时，手工要用的 ref 还在。
    let r = hand(&t.pc, &s, &t.key, MAC);
    assert_eq!(r["warning"], json!(warning));
    tidy(&t.pc, 0);
    assert_eq!(kept(&t.pc, "out").len(), 1);
    t.sync();
    assert_eq!(pending(&t.p), 0);
    let sm = begin(&t.mac, &t.mac.dir);
    assert!(brief(&t.mac, &sm)["assigned"][0].get("code").is_none());

    let (_, by_hand) = warning.split_once("在仓库里 ").unwrap();
    let (make, take) = by_hand.split_once("，到那台再 ").unwrap();
    let file =
        t.pc.dir
            .join("u 盘.bundle")
            .display()
            .to_string()
            .replace('\\', "/");
    let (_, shell) = &shells()[0];
    let make = make.replace("<U 盘上的文件>", &format!("\"{file}\""));
    let take = take.replace("<这个文件>", &format!("\"{file}\""));
    let there = t.mac.dir.join("手工");
    std::fs::create_dir_all(&there).unwrap();
    git(&there, &["init", "-q"]);
    let out = run(shell, &dir, &make) + &run(shell, &there, &take);
    let branch = take.rsplit_once("refs/heads/").unwrap().1;
    assert_eq!(
        git(&there, &["log", "--format=%s", branch]),
        "large\nfirst",
        "{out}"
    );
}

fn take(w: &World, key: &str, session: Option<&str>) -> Option<String> {
    w.service
        .code_to_take(&agent(), "PA", key, session)
        .unwrap()
}

/// 放各个项目的上一层目录，自己不是仓库。
fn workplace(w: &World) -> PathBuf {
    let dir = w.dir.join("开 工");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 这台还没有仓库时给的说明。
const NO_REPO: &str = "代码已经到这台了，可这台上找不到这个项目的仓库";

/// 照说明做：准备好仓库，用说明里的参数开工。会话还是原来那个。
fn settle(w: &World, said: &str) -> PathBuf {
    assert!(
        said.starts_with(NO_REPO) && said.contains("（那台上叫 \"我的 项目\"），在里面 git init"),
        "{said}"
    );
    let dir = workplace(w).join("我的 项目");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    let (_, session) = said.split_once("project:\"PA\", session:\"").unwrap();
    let (session, rest) = session.split_once('"').unwrap();
    assert!(rest.starts_with(", allow_project_create:true)"), "{said}");
    let path = dir.display().to_string();
    let common = dir.join(".git").display().to_string();
    let request = BeginRequest {
        selector: ProjectSelector {
            code: Some("PA".into()),
            path_key: Some(atm_store::paths::path_key(&path)),
            canonical_path: Some(path.clone()),
            git_common_dir: Some(common),
            ..ProjectSelector::default()
        },
        cwd: Some(path),
        session: Some(session.to_owned()),
        allow_project_create: true,
        ..BeginRequest::new("claude")
    };
    let r = w.service.begin(&agent(), request).unwrap();
    assert_eq!(r.result["session"]["id"], json!(session), "{:?}", r.result);
    dir
}

/// 当初交出去的改动还在：先收起来的那条命令，和收好以后取代码的命令。
fn put_away_first(said: &str) -> (&str, &str) {
    let (_, rest) = said.split_once("先收起来：").expect(said);
    let (stash, rest) = rest.split_once("。取完看一眼").unwrap();
    (stash, rest.split_once("。再取：").unwrap().1)
}

/// 两个任务一起交，带的是同一份代码：第一个开工时取过，第二个就不再给命令，不会把工作树从做好的切回当初的半成品。
/// 那边又改了再交，才是另一份。
#[test]
fn the_same_code_with_two_tasks_is_taken_once() {
    let t = two("两个任务");
    let dir = repo(&t.pc);
    let second = t.pc.seed_task("PA", "没开工的");
    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    std::fs::write(dir.join("a.txt"), "写了一半\n").unwrap();
    hand(&t.pc, &s, &t.key, MAC);
    hand(&t.pc, &s, &second, MAC);
    // 没再改代码，又交了一次：只算一份。
    hand(&t.pc, &s, &second, MAC);
    let unsent = "SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'";
    assert_eq!(pending(&t.p) - scalar(&t.pc, unsent), 2);
    t.sync();
    assert_eq!(pending(&t.p), 0);

    let place = workplace(&t.mac);
    let sm = begin(&t.mac, &place);
    let take = |key: &str| self::take(&t.mac, key, Some(&sm));
    // 其中一个又拿回 PC 做：是在那台开的工，Mac 还没取过。
    hand(&t.pc, &s, &t.key, "here");
    patch(&t.pc, &s, &t.key, Operation::Start);
    t.sync();
    let there = settle(&t.mac, &take(&second).unwrap());
    hand(&t.pc, &s, &t.key, MAC);
    t.sync();

    let (_, shell) = shells().pop().unwrap();
    let out = run(&shell, &place, &take(&t.key).unwrap());
    assert_eq!(files(&there), files(&dir), "{out}");
    patch(&t.mac, &sm, &t.key, Operation::Start);
    std::fs::write(there.join("a.txt"), "做完了\n").unwrap();
    commit(&there, "第一个做完了");
    patch(&t.mac, &sm, &t.key, Operation::Complete);
    let b = brief(&t.mac, &sm);
    assert_eq!(b["assigned"][0]["key"], json!(second), "{b}");
    assert!(b["assigned"][0].get("code").is_none(), "{b}");
    assert_eq!(take(&second), None);
    patch(&t.mac, &sm, &second, Operation::Start);
    let b = brief(&t.mac, &sm);
    assert_eq!(b["currentTask"]["key"], json!(second), "{b}");
    assert!(b["currentTask"].get("code").is_none(), "{b}");

    std::fs::write(dir.join("b.txt"), "PC 上又改了\n").unwrap();
    hand(&t.pc, &s, &second, MAC);
    t.sync();
    let command = take(&second).unwrap();
    assert!(command.contains(&format!("handoff/{second}-")), "{command}");
}

/// 交的是父任务：子任务开工的回执与 `currentTask` 里都有；取过以后，新的会话、满 14 天清掉代码包以后都不再提，会话开在哪都
/// 一样。从没取过、代码包又清掉了的，说清要重新交。
#[test]
fn a_subtask_takes_the_code_that_came_with_its_parent() {
    let t = two("父任务");
    let dir = repo(&t.pc);
    let child = |title: &str| t.pc.seed_under("PA", Some(&t.key), title);
    let (one, other) = (child("子一"), child("子二"));
    std::fs::write(dir.join("a.txt"), "写了一半\n").unwrap();
    let s = begin(&t.pc, &dir);
    let r = hand(&t.pc, &s, &t.key, MAC);
    assert_eq!(r["count"], 3, "{r}");
    t.sync();

    let place = workplace(&t.mac);
    let sm = begin(&t.mac, &place);
    let b = brief(&t.mac, &sm);
    assert_eq!(b["assigned"][0]["key"], json!(t.key), "{b}");
    let there = settle(&t.mac, &code(&t.mac, &sm));
    let command = code(&t.mac, &sm);
    assert_eq!(take(&t.mac, &one, Some(&sm)).as_deref(), Some(&*command));
    patch(&t.mac, &sm, &one, Operation::Start);
    let b = brief(&t.mac, &sm);
    assert_eq!(b["currentTask"]["key"], json!(one), "{b}");
    assert_eq!(b["currentTask"]["code"], json!(command), "{b}");
    let (_, shell) = shells().pop().unwrap();
    run(&shell, &place, &command);
    assert_eq!(files(&there), files(&dir));
    patch(&t.mac, &sm, &one, Operation::Complete);

    let sm = begin(&t.mac, &place);
    for days in [0, 15] {
        tidy(&t.mac, days);
        let b = brief(&t.mac, &sm);
        assert!(b.get("assigned").is_none(), "{days}: {b}");
        assert_eq!(take(&t.mac, &other, Some(&sm)), None, "{days}");
    }
    assert_eq!(kept(&t.mac, "in"), [""; 0]);

    let r = hand(&t.mac, &sm, &other, PC);
    assert!(r["code"].is_string() && r.get("warning").is_none(), "{r}");
    hand(&t.mac, &sm, &other, "here");
    t.sync();

    hand(&t.pc, &s, &t.key, MAC);
    t.sync();
    let empty = t.mac.dir.join("另一处");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    bind(&t.mac, &empty);
    let late = || take(&t.mac, &other, Some(&sm)).unwrap();
    assert!(late().starts_with("git -C "), "{}", late());
    // 只剩说明、代码包没了的，也不给一条取不到东西的命令。
    std::fs::remove_file(t.mac.dir.join("sync/handoff/in/PA-T-0001.bundle")).unwrap();
    assert!(late().contains("要那台重新交一次"), "{}", late());
    tidy(&t.mac, 15);
    assert_eq!(kept(&t.mac, "in"), [""; 0]);
    assert!(late().contains("要那台重新交一次"), "{}", late());
}

/// 父任务交过来时代码还在路上，两个子任务一起开了工、写了进度：代码到了以后照样给，直到真的取了，之后两个都不再提。
#[test]
fn starting_two_before_the_code_arrives_does_not_lose_it() {
    let t = two("还在路上");
    let dir = repo(&t.pc);
    let child = |title: &str| t.pc.seed_under("PA", Some(&t.key), title);
    let both = [child("子一"), child("子二")];
    std::fs::write(dir.join("a.txt"), "写了一半\n").unwrap();
    let s = begin(&t.pc, &dir);
    hand(&t.pc, &s, &t.key, MAC);
    // 代码包先留在 PC 上。
    let (out, aside) = (
        t.pc.dir.join("sync/handoff/out"),
        t.pc.dir.join("sync/handoff/aside"),
    );
    std::fs::rename(&out, &aside).unwrap();
    t.sync();
    let sm = begin(&t.mac, &workplace(&t.mac));
    let start = both.each_ref().map(|k| PatchItem::new(k, Operation::Start));
    let started = t
        .mac
        .service
        .patch_work_items(&agent(), &target(&sm), start.to_vec());
    started.unwrap();
    let shown = || brief(&t.mac, &sm)["currentTask"]["code"].clone();
    assert!(shown().as_str().unwrap().contains("还没到这台"));

    let _ = std::fs::remove_dir_all(&out);
    std::fs::rename(&aside, &out).unwrap();
    t.sync();
    let progress = atm_service::memory::ProgressRequest::task(&both[0], "先看了接口");
    t.mac
        .service
        .add_progress(&agent(), &target(&sm), progress)
        .unwrap();
    settle(&t.mac, shown().as_str().unwrap());
    let command = shown();
    let command = command.as_str().unwrap();
    let (_, shell) = &shells()[0];
    run(shell, &t.mac.dir, command);
    for k in &both {
        assert_eq!(take(&t.mac, k, Some(&sm)), None);
    }
    assert!(shown().is_null());
}

/// 那台没交、直接收了工，这台拿回来开了工，发现代码还在那台，回头让那台补交：代码到了，正在做的这个会话看得到怎么取。
/// 一起交来的另一个任务带着同一份：取过、接着做了，再开它时不会切回当初的半成品。
#[test]
fn code_that_follows_a_task_already_begun_here_is_offered() {
    let t = two("补交代码");
    let dir = repo(&t.pc);
    let second = t.pc.seed_task("PA", "另一个");
    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    patch(&t.pc, &s, &t.key, Operation::Release);
    t.sync();
    let sm = begin(&t.mac, &workplace(&t.mac));
    hand(&t.mac, &sm, &t.key, "here");
    patch(&t.mac, &sm, &t.key, Operation::Start);
    t.sync();
    std::fs::write(dir.join("a.txt"), "留在 PC 上的一半\n").unwrap();
    hand(&t.pc, &s, &t.key, MAC);
    hand(&t.pc, &s, &second, MAC);
    t.sync();
    let shown = || brief(&t.mac, &sm)["currentTask"]["code"].clone();
    let there = settle(&t.mac, shown().as_str().unwrap());
    let (_, shell) = &shells()[0];
    run(shell, &t.mac.dir, shown().as_str().unwrap());
    commit(&there, "接着做完了");
    let b = brief(&t.mac, &sm);
    assert!(b["currentTask"].get("code").is_none(), "{b}");
    assert_eq!(b["assigned"][0]["key"], json!(second), "{b}");
    assert!(b["assigned"][0].get("code").is_none(), "{b}");
}

/// 会话开在放各个项目的上一层目录里，那一层自己也是个仓库、里面还有同名的别的仓库：都不动。登记过之后几趟都认得是哪个：
/// 交回去、再交过来、直接收工，看的都是它；被拒时怎么收起来，说的也是它。
#[test]
fn from_the_folder_above_it_is_always_the_registered_repository() {
    let t = two("上一层");
    let dir = repo(&t.pc);
    let place = workplace(&t.mac);
    let theirs = place.join("我的 项目");
    std::fs::create_dir_all(&theirs).unwrap();
    std::fs::write(theirs.join("a.txt"), "别的项目\n").unwrap();
    for dir in [&theirs, &place] {
        git(dir, &["init", "-q"]);
    }
    commit(&theirs, "theirs");
    let before = state(&theirs);

    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    // 只新建了一个文件：直接切换不会撞上什么，旧的会悄悄留下。
    std::fs::write(dir.join("old.txt"), "新文件\n").unwrap();
    hand(&t.pc, &s, &t.key, MAC);
    t.sync();
    let sm = begin(&t.mac, &place);
    let said = code(&t.mac, &sm);
    assert!(said.starts_with(NO_REPO), "{said}");
    let ours = t.mac.dir.join("我们的");
    std::fs::create_dir_all(&ours).unwrap();
    git(&ours, &["init", "-q"]);
    bind(&t.mac, &ours);
    let command = code(&t.mac, &sm);
    let (_, shell) = &shells()[0];
    let out = run(shell, &place, &command);
    assert_eq!(files(&ours), files(&dir), "{out}");

    // 直接收工的话，看的是它，不是会话的目录、也不是同名的那个。
    patch(&t.mac, &sm, &t.key, Operation::Start);
    let seen = t.mac.service.code_facts(&agent(), "PA", &sm).unwrap();
    let seen = seen.unwrap();
    assert!(seen.branch.unwrap().starts_with("handoff/PA-T-0001-"));
    assert_eq!(seen.uncommitted, 1);

    // 交回去，PC 又改了，再交过来：两边都还留着当初那些没提交的改动。那台改了名的，这边不会留下旧的。
    std::fs::rename(ours.join("old.txt"), ours.join("new.txt")).unwrap();
    let r = hand(&t.mac, &sm, &t.key, PC);
    assert!(r["code"].is_string(), "{r}");
    t.sync();
    let retake = |w: &World, session: &str, from: &Path| {
        let said = code(w, session);
        let (stash, command) = put_away_first(&said);
        run(shell, from, stash) + &run(shell, from, command)
    };
    let out = retake(&t.pc, &s, &dir);
    assert_eq!(files(&dir), files(&ours), "{out}");
    assert!(!dir.join("old.txt").exists());
    std::fs::write(dir.join("b.txt"), "PC 又改\n").unwrap();
    hand(&t.pc, &s, &t.key, MAC);
    t.sync();
    let out = retake(&t.mac, &sm, &place);
    assert_eq!(files(&ours), files(&dir), "{out}");
    assert_eq!(state(&theirs), before, "{out}");
}

/// 一趟里做了什么。单数是 PC 做的，双数是 Mac 做的。
type Step = (&'static str, fn(&Path));

fn put(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

fn undo(dir: &Path) {
    git(dir, &["reset", "-q", "--hard"]);
}

fn push(dir: &Path) {
    git(dir, &["push", "-q", "origin", "HEAD:main"]);
}

/// 一个任务来回很多趟，收的一方每次都还留着自己上次交出去的改动。不管对方改了、改回去了、删了、改名了、提交了、推送了，
/// 还是什么都没做，取完两台都一样，而且不会叫它再取一遍。
fn there_and_back(name: &str, pushed: bool, steps: &[Step]) {
    let t = two(name);
    let dir = repo(&t.pc);
    let place = t.mac.dir.join("我们的");
    if pushed {
        let far = format!("{name}.git");
        let url = format!("https://example.invalid/{far}");
        let _ = std::fs::remove_dir_all(hosted().join(&far));
        git(&hosted(), &["init", "-q", "--bare", &far]);
        git(&dir, &["remote", "add", "origin", &url]);
        git(&dir, &["push", "-q", "origin", "main"]);
        git(&t.mac.dir, &["clone", "-q", &url, "我们的"]);
    } else {
        std::fs::create_dir_all(&place).unwrap();
        git(&place, &["init", "-q"]);
    }
    bind(&t.mac, &place);
    let (s, sm) = (begin(&t.pc, &dir), begin(&t.mac, &place));
    patch(&t.pc, &s, &t.key, Operation::Start);
    let all = shells();
    let (_, shell) = all.last().unwrap();
    let seen = |dir: &Path| (git(dir, &["rev-parse", "HEAD"]), files(dir));
    let pc = (&t.pc, &s, &dir, PC);
    let mac = (&t.mac, &sm, &place, MAC);
    for (i, (what, act)) in steps.iter().enumerate() {
        let what = format!("第 {} 趟，{what}", i + 1);
        let (from, to) = if i % 2 == 0 { (pc, mac) } else { (mac, pc) };
        act(from.2);
        // 有远端的那一趟，对方还没看就又交了一次：照样有回音。
        for _ in 0..1 + usize::from(pushed) {
            let r = hand(from.0, from.1, &t.key, to.3);
            let said = r["code"].as_str().unwrap_or_default();
            assert!(said.contains("随任务带过去"), "{what}: {r}");
        }
        t.sync();
        let said = code(to.0, to.1);
        let mut out = String::new();
        let take = match said.contains("先收起来：") {
            true => {
                let (stash, take) = put_away_first(&said);
                out += &run(shell, to.2, stash);
                take
            }
            false => &said,
        };
        assert!(take.starts_with("git "), "{what}: {said}");
        out += &run(shell, to.2, take);
        assert_eq!(seen(to.2), seen(from.2), "{what}: {said}\n{out}");
        let b = brief(to.0, to.1);
        assert!(b["assigned"][0].get("code").is_none(), "{what}: {b}");
        // 交出去的记录过了期：下次该不该收拾，不看它。
        tidy(from.0, 15);
    }
}

#[test]
fn whatever_the_other_one_did_both_end_up_the_same() {
    let steps: [Step; 10] = [
        ("提交一次", |d| {
            put(d, "a.txt", "提交了\n");
            commit(d, "PC 做完一段");
        }),
        ("改一处", |d| put(d, "a.txt", "Mac\n")),
        ("改成别的", |d| put(d, "a.txt", "PC\n")),
        ("又改回去", |d| put(d, "a.txt", "Mac\n")),
        ("新建一个文件", |d| put(d, "new.txt", "一\n")),
        ("把它删了，别的没动", |d| {
            git(d, &["rm", "-q", "-f", "new.txt"]);
        }),
        ("新建并且暂存，删一个", |d| {
            put(d, "staged.txt", "一\n");
            std::fs::remove_file(d.join("gone.txt")).unwrap();
            git(d, &["add", "-A"]);
        }),
        ("改名，删掉的拿回来", |d| {
            std::fs::rename(d.join("staged.txt"), d.join("renamed.txt")).unwrap();
            git(d, &["checkout", "-q", "HEAD", "gone.txt"]);
        }),
        ("撤掉全部改动", undo),
        ("什么都没做", |_| {}),
    ];
    there_and_back("来回多趟", false, &steps);
}

/// 有远端：都推送了、没有什么要带的时候也一样。
#[test]
fn whatever_the_other_one_pushed_both_end_up_the_same() {
    let steps: [Step; 4] = [
        ("新建一个文件", |d| put(d, "new.txt", "一\n")),
        ("把它删了，别的没动", |d| {
            git(d, &["rm", "-q", "-f", "new.txt"]);
        }),
        ("新建一个文件", |d| put(d, "old.txt", "一\n")),
        ("改名，提交并推送", |d| {
            std::fs::rename(d.join("old.txt"), d.join("renamed.txt")).unwrap();
            commit(d, "Mac 做完了");
            push(d);
        }),
    ];
    there_and_back("来回推送", true, &steps);
}

/// 做好快照、还没送出去时 ATM 关了：重新打开后仍算待上传，接着送。拔掉网线期间那台先从别处看到任务，说的是「还没到」。
#[test]
fn an_unsent_snapshot_survives_a_restart() {
    let t = two("重启");
    let dir = repo(&t.pc);
    std::fs::write(dir.join("a.txt"), "二\n").unwrap();
    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    t.sync();
    t.wire.unplugged.store(true, Ordering::SeqCst);
    hand(&t.pc, &s, &t.key, MAC);
    let unsent = pending(&t.p);
    assert!(unsent >= 2, "the change and the code: {unsent}");

    let Two {
        mac, pc, m, p, key, ..
    } = t;
    drop(p);
    let backup = pc.backup();
    let pc = pc.restore(&backup);
    let p = desk(&pc, PC, &Wire::new());
    p.start().unwrap();
    assert!(pending(&p) >= 1);
    p.sync_now(&user()).unwrap();
    assert_eq!(pending(&p), 0);
    // 送完的包不留在这台，只留一行说明。
    assert_eq!(kept(&pc, "out").len(), 1);

    // 只收项目、不收代码的那一刻：把信箱藏起来。PC 先停下，不然它的后台那一轮会把认不出的这一份当没用的删掉。
    drop(p);
    let relay = mac.dir.join("sync/lan-relay.sqlite");
    let hide = |from: &str, to: &str| {
        rusqlite::Connection::open(&relay)
            .unwrap()
            .execute(
                "UPDATE docs SET key = replace(key, ?1, ?2),
                        revision = revision + (SELECT max(revision) FROM docs)
                  WHERE key LIKE '%' || ?1 || '%'",
                [from, to],
            )
            .unwrap()
    };
    assert_eq!(hide("/h/0-1/", "/h/0-7/"), 1);
    m.sync_now(&user()).unwrap();
    let sm = begin(&mac, &mac.dir);
    let told = code(&mac, &sm);
    assert!(told.starts_with("代码还没到这台"), "{told}");
    let started = take(&mac, &key, None);
    assert_eq!(started, Some(told.clone()));
    // 没等代码就开了工，还记了一句：到了以后照样给。
    patch(&mac, &sm, &key, Operation::Start);
    let progress = atm_service::memory::ProgressRequest::task(&key, "先看需求，等代码");
    mac.service
        .add_progress(&agent(), &target(&sm), progress)
        .unwrap();
    assert_eq!(brief(&mac, &sm)["currentTask"]["code"], json!(told));
    hide("/h/0-7/", "/h/0-1/");
    m.sync_now(&user()).unwrap();
    let b = brief(&mac, &sm);
    let said = b["currentTask"]["code"].as_str().unwrap_or_default();
    assert!(said.starts_with(NO_REPO), "{b}");
}

/// 会话开在别的仓库里、带着 `project` 来交：带的是这个项目的代码，不是眼前那个仓库的。那台的会话也开在别处时，命令写明
/// 取到哪个仓库里，眼前那个不动。
#[test]
fn a_session_in_another_repository_hands_over_the_right_code() {
    let t = two("别的仓库");
    let dir = repo(&t.pc);
    std::fs::write(dir.join("a.txt"), "写了一半\n").unwrap();
    let other = |w: &World| {
        let dir = w.dir.join("别的项目");
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        std::fs::write(dir.join("other.txt"), "别的\n").unwrap();
        commit(&dir, "other");
        std::fs::write(dir.join("other.txt"), "别的，没提交\n").unwrap();
        dir
    };
    let s = begin(&t.pc, &other(&t.pc));
    let r = hand(&t.pc, &s, &t.key, MAC);
    assert!(r["code"].is_string(), "{r}");
    t.sync();

    git(
        &t.mac.dir,
        &["clone", "-q", &dir.display().to_string(), "clone"],
    );
    let clone = t.mac.dir.join("clone");
    bind(&t.mac, &clone);
    let elsewhere = other(&t.mac);
    let before = state(&elsewhere);
    let sm = begin(&t.mac, &elsewhere);
    let command = code(&t.mac, &sm);
    let (_, shell) = &shells()[0];
    let out = run(shell, &elsewhere, &command);
    assert_eq!(state(&elsewhere), before, "{out}");
    assert_eq!(files(&clone), files(&dir), "{out}");

    // 项目还没有登记过目录：说不准眼前这个是不是它的仓库，不带，说一声。
    let second = t.mac.seed_task("PA", "Mac 上的");
    t.mac
        .service
        .store()
        .write(|tx| tx.execute("DELETE FROM project_paths", []))
        .unwrap();
    let r = hand(&t.mac, &sm, &second, PC);
    assert!(r.get("code").is_none(), "{r}");
    assert!(
        r["warning"]
            .as_str()
            .unwrap()
            .contains("没找到这个项目的仓库"),
        "{r}"
    );
}

/// 还一次都没有提交过的仓库：交接照样成，说清先提交一次；照做以后就带过去了。
#[test]
fn a_repository_without_a_commit_needs_one_first() {
    let t = two("还没提交过");
    let dir = t.pc.dir.join("我的 项目");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "一半\n").unwrap();
    let s = begin(&t.pc, &dir);
    let r = hand(&t.pc, &s, &t.key, MAC);
    let said =
        "1 处改动没提交，没能随任务带过去（这个仓库还没有提交过）：先提交一次，再发一次这个 assign";
    assert_eq!(r["warning"], json!(said), "{r}");
    commit(&dir, "第一个提交");
    std::fs::write(dir.join("a.txt"), "又写了一点\n").unwrap();
    let r = hand(&t.pc, &s, &t.key, MAC);
    assert!(r["code"].is_string() && r.get("warning").is_none(), "{r}");
}

/// 在同一个仓库的另一个工作区里取的也算取过，回到主工作区不再提：有没提交的改动的、只有没推送的提交的都是。
#[test]
fn code_taken_in_a_linked_worktree_counts() {
    let t = two("工作区");
    let dir = repo(&t.pc);
    git(
        &t.mac.dir,
        &["clone", "-q", &dir.display().to_string(), "clone"],
    );
    let (clone, linked) = (t.mac.dir.join("clone"), t.mac.dir.join("linked"));
    bind(&t.mac, &clone);
    git(&clone, &["worktree", "add", "-q", "../linked"]);
    let s = begin(&t.pc, &dir);
    let sm = begin(&t.mac, &workplace(&t.mac));
    for commits in [false, true] {
        std::fs::write(dir.join("a.txt"), format!("又写了一点 {commits}\n")).unwrap();
        if commits {
            commit(&dir, "没推送");
        }
        hand(&t.pc, &s, &t.key, MAC);
        t.sync();
        let command = take(&t.mac, &t.key, Some(&sm)).unwrap();
        let there = command.replace(&slashed(&clone), &slashed(&linked));
        let (_, shell) = &shells()[0];
        let out = run(shell, &linked, &there);
        assert_eq!(files(&linked), files(&dir), "{out}");
        // 在那个工作区里不再提；从别处问，说得出在哪。
        let common = clone.join(".git");
        let a = begin_in_repo(&t.mac, &linked, Some(&common));
        assert_eq!(take(&t.mac, &t.key, Some(&a)), None, "{commits}");
        let said = take(&t.mac, &t.key, Some(&sm)).unwrap();
        assert!(
            said.starts_with("代码在这台上取过了")
                && said.contains(&*slashed(&linked).replace('"', "")),
            "{said}"
        );
        if !commits {
            // 在那里接着做、没提交，另一个会话来说「交回去」：带走的是那里的。
            patch(&t.mac, &a, &t.key, Operation::Start);
            std::fs::write(linked.join("a.txt"), "接着做\n").unwrap();
            let progress = atm_service::memory::ProgressRequest::task(&t.key, "写了一段");
            let done = t.mac.service.add_progress(&agent(), &target(&a), progress);
            done.unwrap();
            patch(&t.mac, &a, &t.key, Operation::Release);
            let other = begin_in_repo(&t.mac, &clone, Some(&common));
            for _ in 0..2 {
                let r = hand(&t.mac, &other, &t.key, PC);
                let said = r["code"].as_str().unwrap();
                assert!(said.contains(&*linked.display().to_string()), "{r}");
            }
            t.sync();
            commit(&linked, "接着做");
        }
    }

    // 那个工作区和分支都删了，也还记得取过。
    git(&clone, &["worktree", "remove", "--force", "../linked"]);
    let gone = git(
        &clone,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/handoff",
        ],
    );
    for branch in gone.lines() {
        git(&clone, &["branch", "-q", "-D", branch]);
    }
    assert_eq!(take(&t.mac, &t.key, Some(&sm)), None);

    // Mac 还没取就交回来的话，PC 接着用自己的，没有什么要取。
    std::fs::write(dir.join(".env"), "KEY=pc\n").unwrap();
    std::fs::write(dir.join("b.txt"), "PC\n").unwrap();
    hand(&t.pc, &s, &t.key, MAC);
    t.sync();
    hand(&t.mac, &sm, &t.key, PC);
    t.sync();
    assert_eq!(take(&t.pc, &t.key, Some(&s)), None);

    // 开工以后换到了另一个工作区：指明原来的会话再 begin 一次，交的就是那里的。
    git(&dir, &["worktree", "add", "-q", "../other"]);
    let other = t.pc.dir.join("other");
    std::fs::write(other.join("b.txt"), "另一个\n").unwrap();
    let common = dir.join(".git");
    let handed = |cwd: &Path, common: &Path, s: &str| {
        assert_eq!(begin_as(&t.pc, cwd, Some(common), Some(s)), s);
        hand(&t.pc, s, &t.key, MAC)["code"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // 换到的是别的项目的仓库：不拿它的，仍然是登记过的那个。
    let theirs = repo_only(&t.pc);
    std::fs::write(theirs.join("a.txt"), "别的项目，没提交\n").unwrap();
    let said = handed(&theirs, &theirs.join(".git"), &s);
    assert!(said.contains(&*dir.display().to_string()), "{said}");
    // 原来不在仓库里，换到了另一个工作区。
    let outside = begin(&t.pc, &workplace(&t.pc));
    let said = handed(&other, &common, &outside);
    assert!(said.contains(&*other.display().to_string()), "{said}");
}

/// 另开一个工作区，里面有没提交的改动；会话开在里面。
fn tree(w: &World, dir: &Path, name: &str) -> (String, PathBuf) {
    git(dir, &["worktree", "add", "-q", &format!("../{name}")]);
    let at = w.dir.join(name);
    std::fs::write(at.join("half.txt"), name).unwrap();
    (begin_in_repo(w, &at, Some(&dir.join(".git"))), at)
}

/// 连交两次，看的都是 `at`。
#[track_caller]
fn twice(w: &World, session: &str, key: &str, at: &Path) -> Value {
    let mut last = Value::Null;
    for _ in 0..2 {
        last = hand(w, session, key, MAC);
        let said = last["code"].as_str().unwrap();
        assert!(said.contains(&*at.display().to_string()), "{last}");
    }
    last
}

/// 活是谁在干，就看谁的目录：来交的会话自己（或它接续着的）在干，看它的；只是来说一声的，看干活的那个。连交两次也一样。
#[test]
fn the_code_comes_from_where_the_work_is_done() {
    let t = two("在哪干的");
    let dir = repo(&t.pc);
    let common = dir.join(".git");
    let tree = |name: &str| tree(&t.pc, &dir, name);
    let twice = |session: &str, key: &str, at: &Path| twice(&t.pc, session, key, at);
    let close = |session: &str| {
        let session = session.to_owned();
        t.pc.service
            .store()
            .write(move |tx| {
                tx.execute(
                    "UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'CLIENT_EXITED' WHERE id = ?1",
                    [&session],
                )?;
                tx.execute(
                    "UPDATE work_items SET claim_lease_until = '2026-01-01T00:00:00.000Z' WHERE claimed_by_session_id = ?1",
                    [&session],
                )
            })
            .unwrap();
    };
    // 接续着前一个会话，开在另一个工作区。
    let follow = |before: &str, name: &str| {
        git(&dir, &["worktree", "add", "-q", &format!("../{name}")]);
        let at = t.pc.dir.join(name);
        std::fs::write(at.join("half.txt"), name).unwrap();
        let next = BeginRequest {
            selector: ProjectSelector {
                code: Some("PA".into()),
                ..ProjectSelector::default()
            },
            cwd: Some(at.display().to_string()),
            git: Some(atm_service::session::GitContext {
                available: true,
                common_dir: Some(common.display().to_string()),
                ..Default::default()
            }),
            predecessor_session_id: Some(before.to_owned()),
            ..BeginRequest::new("claude")
        };
        let next = t.pc.service.begin(&agent(), next).unwrap();
        let next = next.result["session"]["id"].as_str().unwrap().to_owned();
        (next, at)
    };
    let main = begin(&t.pc, &dir);

    // 昨天的会话没有收工，窗口直接关了：领取还在它名下，过了期。今天在主检出新开的会话来交。主检出里别的事的改动与它无关，不提。
    let (sa, a) = tree("昨天的");
    patch(&t.pc, &sa, &t.key, Operation::Start);
    close(&sa);
    std::fs::write(dir.join("别的事.txt"), "没提交\n").unwrap();
    let r = twice(&main, &t.key, &a);
    assert!(r.get("warning").is_none(), "{r}");

    // 接续着它的会话换到了另一个工作区：看新的那个，旧的那里还有没提交的改动，说一声。
    let (next, b) = follow(&sa, "今天的");
    let r = twice(&next, &t.key, &b);
    let warning = r["warning"].as_str().unwrap();
    assert!(warning.contains("昨天的 里没提交的改动"), "{r}");

    // 接续来的会话直接接着写，不用再开工；收了工，由别的会话来交。拿着前一个会话来交也一样。
    let task = t.pc.seed_task("PA", "接续着做的");
    let (first, _) = tree("前一个");
    patch(&t.pc, &first, &task, Operation::Start);
    close(&first);
    let (second, d) = follow(&first, "后一个");
    let progress = atm_service::memory::ProgressRequest::task(&task, "接着写了一段");
    let done =
        t.pc.service
            .add_progress(&agent(), &target(&second), progress);
    done.unwrap();
    patch(&t.pc, &second, &task, Operation::Release);
    twice(&main, &task, &d);
    twice(&first, &task, &d);

    // 接续来的会话没单独写过进度，收工时留了话，也算。
    let task = t.pc.seed_task("PA", "收工才说的");
    let (first, _) = tree("收工的前一个");
    patch(&t.pc, &first, &task, Operation::Start);
    close(&first);
    let (second, d) = follow(&first, "收工的后一个");
    let mut wait = PatchItem::new(&task, Operation::WaitUser);
    wait.waiting_for = Some("用户看一眼".into());
    t.pc.service
        .patch_work_items(&agent(), &target(&second), vec![wait])
        .unwrap();
    let ending = EndRequest {
        outcome: Outcome::Paused,
        summary: "写到一半".into(),
        next: Vec::new(),
        release_claims: true,
        retirement_reason: None,
        git: None,
        code: None,
    };
    t.pc.service
        .end_session(&agent(), &target(&second), ending)
        .unwrap();
    twice(&main, &task, &d);

    // 做完的任务被重新打开，在另一个工作区接着修：之后不用再开工，也看新的那个；没推送的旧提交说一声。
    let task = t.pc.seed_task("PA", "做完又打开的");
    let (first, old) = tree("第一遍");
    patch(&t.pc, &first, &task, Operation::Complete);
    commit(&old, "第一遍做完");
    let (again, d) = tree("第二遍");
    let mut reopen = PatchItem::new(&task, Operation::Reopen);
    let no = task.rsplit('-').next().unwrap();
    let sql = format!("SELECT version FROM work_items WHERE local_no = {no}");
    reopen.expected_version = Some(scalar(&t.pc, &sql));
    t.pc.service
        .patch_work_items(&agent(), &target(&again), vec![reopen])
        .unwrap();
    let r = twice(&again, &task, &d);
    let warning = r["warning"].as_str().unwrap();
    assert!(warning.contains("第一遍 里没推送的提交"), "{r}");
    twice(&main, &task, &d);

    // 交的是父任务：自己没人干过的，看子任务那里。
    let parent = t.pc.seed_task("PA", "整个功能");
    let child = t.pc.seed_under("PA", Some(&parent), "其中一块");
    let (sc, c) = tree("子任务的");
    patch(&t.pc, &sc, &child, Operation::Start);
    close(&sc);
    twice(&main, &parent, &c);

    // 别的会话做过一块，来交的会话正做着另一块：正做着的跟着走，看它的，做过的那里点名。
    let parent = t.pc.seed_task("PA", "分两块的功能");
    let [one, two] =
        ["先做的一块", "正在做的一块"].map(|n| t.pc.seed_under("PA", Some(&parent), n));
    let (earlier, _) = tree("先做的");
    patch(&t.pc, &earlier, &one, Operation::Start);
    patch(&t.pc, &earlier, &one, Operation::Release);
    let (now, e) = tree("正在做的");
    patch(&t.pc, &now, &two, Operation::Start);
    let r = twice(&now, &parent, &e);
    let warning = r["warning"].as_str().unwrap();
    assert!(warning.contains("先做的 里没提交的改动"), "{r}");

    // 父任务自己有人干，子任务别人正做着、不跟着走：都不看子任务的。
    for own in [true, false] {
        let parent = t.pc.seed_task("PA", &format!("又一个功能 {own}"));
        let child =
            t.pc.seed_under("PA", Some(&parent), &format!("别人在做 {own}"));
        let (busy, theirs) = tree(if own { "别人甲" } else { "别人乙" });
        patch(&t.pc, &busy, &child, Operation::Start);
        if own {
            patch(&t.pc, &main, &parent, Operation::Start);
        }
        let progress = atm_service::memory::ProgressRequest::task(&child, "子任务写了一段");
        let done =
            t.pc.service
                .add_progress(&agent(), &target(&busy), progress);
        done.unwrap();
        twice(&main, &parent, &dir);
        // 子任务后来放下了，跟着一起走：父任务自己有人干过的，仍然看父任务那里，子任务那里没提交的说一声。
        if own {
            patch(&t.pc, &busy, &child, Operation::Release);
            let r = twice(&busy, &parent, &dir);
            let warning = r["warning"].as_str().unwrap();
            assert!(warning.contains("别人甲 里没提交的改动"), "{r}");
            commit(&theirs, "子任务做完了");
            let r = twice(&busy, &parent, &dir);
            let warning = r["warning"].as_str().unwrap();
            assert!(warning.contains("别人甲 里没推送的提交"), "{r}");
            assert!(!warning.contains("没提交的改动"), "{r}");
        }
    }
}

/// 跟着父任务走的是哪些子任务，就看是谁在干那些：做完的不抢，别人正做着的留下，它下面放下了的照样跟着走。
#[test]
fn the_subtasks_that_go_along_decide() {
    let t = two("跟着走的");
    let dir = repo(&t.pc);
    let main = begin(&t.pc, &dir);
    std::fs::write(dir.join("别的事.txt"), "没提交\n").unwrap();
    let tree = |name: &str| tree(&t.pc, &dir, name);
    let twice = |key: &str, at: &Path| twice(&t.pc, &main, key, at);
    let under = |parent: &str, title: &str| t.pc.seed_under("PA", Some(parent), title);
    let worked = |session: &str, key: &str| {
        patch(&t.pc, session, key, Operation::Start);
        patch(&t.pc, session, key, Operation::Release);
    };
    // 交给那台了没有。
    let went = |key: &str| {
        let no = key.rsplit('-').next().unwrap();
        let sql = format!("SELECT assigned_site IS 1 FROM work_items WHERE local_no = {no}");
        scalar(&t.pc, &sql) == 1
    };

    // 一块放下了、没提交，另一块后来在主检出里做完了：看没做完的那块；做完的那里还有没提交的，说一声。
    let parent = t.pc.seed_task("PA", "做完了一块的");
    let [half, done] = ["放下的", "主检出里做完的"].map(|n| under(&parent, n));
    let (s, at) = tree("没做完的");
    worked(&s, &half);
    patch(&t.pc, &main, &done, Operation::Complete);
    let r = twice(&parent, &at);
    let warning = r["warning"].as_str().unwrap();
    assert!(warning.contains("我的 项目 里没提交的改动"), "{r}");
    assert_eq!(
        [went(&parent), went(&half), went(&done)],
        [true, true, false]
    );

    // 剩下的还没人动过：看做完的那块，它的提交没推送。
    let parent = t.pc.seed_task("PA", "只做了一块的");
    let [done, rest] = ["在工作区里做完的", "没人动过的"].map(|n| under(&parent, n));
    let (s, at) = tree("做完的");
    patch(&t.pc, &s, &done, Operation::Complete);
    commit(&at, "做完了一块");
    twice(&parent, &at);
    assert_eq!([went(&done), went(&rest)], [false, true]);

    // 后来试过又取消了的一块不算，也不提：还是看做完的那块。
    let parent = t.pc.seed_task("PA", "取消过一块的");
    let [done, dropped, _rest] =
        ["做完没推送的", "试过又取消的", "还没人动的"].map(|n| under(&parent, n));
    let (s, at) = tree("真做完的");
    patch(&t.pc, &s, &done, Operation::Complete);
    let (trial, _) = tree("试过的");
    patch(&t.pc, &trial, &dropped, Operation::Start);
    let mut cancel = PatchItem::new(&dropped, Operation::Cancel);
    cancel.cancel_reason = Some("不要了".into());
    let no = dropped.rsplit('-').next().unwrap();
    let sql = format!("SELECT version FROM work_items WHERE local_no = {no}");
    cancel.expected_version = Some(scalar(&t.pc, &sql));
    t.pc.service
        .patch_work_items(&agent(), &target(&trial), vec![cancel])
        .unwrap();
    let r = twice(&parent, &at);
    assert!(r.get("warning").is_none(), "{r}");

    // 中间那层别人正做着，留下；它下面放下了的跟着走，看那里。
    let parent = t.pc.seed_task("PA", "三层的");
    let middle = under(&parent, "中间那层");
    let leaf = under(&middle, "最里面那层");
    let (busy, _) = tree("中间的");
    patch(&t.pc, &busy, &middle, Operation::Start);
    let (s, at) = tree("最里面的");
    worked(&s, &leaf);
    twice(&parent, &at);
    assert_eq!(
        [went(&parent), went(&middle), went(&leaf)],
        [true, false, true]
    );

    // 旧账本里没写租约的领取不会过期：会话关了也留下，不看它的。
    let parent = t.pc.seed_task("PA", "旧账本的");
    let child = under(&parent, "没写租约的");
    let (old, _) = tree("旧的");
    patch(&t.pc, &old, &child, Operation::Start);
    let id = old.clone();
    t.pc.service
        .store()
        .write(move |tx| {
            tx.execute("UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'CLIENT_EXITED' WHERE id = ?1", [&id])?;
            tx.execute("UPDATE work_items SET claim_lease_until = NULL WHERE claimed_by_session_id = ?1", [&id])
        })
        .unwrap();
    twice(&parent, &dir);
    assert!(!went(&child));
    // 单独交它也一样：还有人领着。
    let req = AssignRequest {
        task_key: child.clone(),
        to: MAC.into(),
        note: None,
        git: None,
    };
    let refused = t.pc.service.assign_work_item(&agent(), &target(&main), req);
    assert_eq!(refused.unwrap_err().code, ErrorCode::CLAIM_NOT_OWNED);

    // 父任务自己先后两个会话干过，前一个后来又去做子任务：看后一个的。
    let parent = t.pc.seed_task("PA", "先后两个人的");
    let child = under(&parent, "前一个后来做的");
    let (first, _) = tree("先来的");
    let (then, at) = tree("后来的");
    worked(&first, &parent);
    worked(&then, &parent);
    worked(&first, &child);
    twice(&parent, &at);
}

/// 记账不算干活：替人放下、改成在等的会话，子任务做完自动关上、又因为加了一块自动打开的父任务，都不改变看谁的目录。
#[test]
fn keeping_the_books_is_not_work() {
    let t = two("记账");
    let dir = repo(&t.pc);
    let main = begin(&t.pc, &dir);
    let under = |parent: &str, title: &str| t.pc.seed_under("PA", Some(parent), title);
    let expire = |session: &str| {
        let id = session.to_owned();
        let sql = "UPDATE work_items SET claim_lease_until = '2026-01-01T00:00:00.000Z' WHERE claimed_by_session_id = ?1";
        let closed = "UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'CLIENT_EXITED' WHERE id = ?1";
        t.pc.service
            .store()
            .write(move |tx| {
                tx.execute(closed, [&id])
                    .and_then(|_| tx.execute(sql, [&id]))
            })
            .unwrap();
    };
    let tidy = |key: &str, op: Operation| {
        let mut item = PatchItem::new(key, op);
        item.note = Some("昨天那个窗口关了，先收拾一下".into());
        item.takeover_stale = true;
        item.waiting_for = (op == Operation::WaitUser).then(|| "用户看一眼".into());
        let no = key.rsplit('-').next().unwrap();
        let sql = format!("SELECT version FROM work_items WHERE local_no = {no}");
        item.expected_version = Some(scalar(&t.pc, &sql));
        t.pc.service
            .patch_work_items(&agent(), &target(&main), vec![item])
            .unwrap();
    };

    // 昨天的窗口关了，今天新开的会话先替它收拾，再交出去。
    for (n, op) in [Operation::Release, Operation::WaitUser]
        .into_iter()
        .enumerate()
    {
        let task = t.pc.seed_task("PA", &format!("没收工的 {n}"));
        let (s, at) = tree(&t.pc, &dir, &format!("没收工的{n}"));
        patch(&t.pc, &s, &task, Operation::Start);
        expire(&s);
        tidy(&task, op);
        twice(&t.pc, &main, &task, &at);
    }

    // 第一块做完，父任务自动关上；主检出里的会话又加了一块，自动打开，另一个会话做到一半。
    let parent = t.pc.seed_task("PA", "一块一块加的");
    let first = under(&parent, "第一块");
    let (a, _) = tree(&t.pc, &dir, "第一块");
    patch(&t.pc, &a, &first, Operation::Complete);
    // 自动关上以后又补一句说明，收下，也不算。
    tidy(&parent, Operation::Complete);
    let more = atm_service::work::CreateItem {
        parent_key: Some(parent.clone()),
        title: "后加的一块".into(),
        ..Default::default()
    };
    let made =
        t.pc.service
            .create_work_items(&agent(), &target(&main), vec![more]);
    let second = made.unwrap().result["items"][0]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let (b, at) = tree(&t.pc, &dir, "第二块");
    patch(&t.pc, &b, &second, Operation::Start);
    patch(&t.pc, &b, &second, Operation::Release);
    twice(&t.pc, &main, &parent, &at);

    // 主检出里的会话只改了父任务的检查项、带一句说明，单个改和一起改都一样；活在子任务那里。
    let checks = atm_service::work::CreateItem {
        title: "带检查项的".into(),
        checklist: ["环境", "文案"]
            .map(|title| atm_service::work::NewChecklist {
                title: title.into(),
                evidence_required: false,
                weight: None,
            })
            .into(),
        ..Default::default()
    };
    let made =
        t.pc.service
            .create_work_items(&agent(), &target(&main), vec![checks]);
    let made = made.unwrap().result;
    let parent = made["items"][0]["key"].as_str().unwrap().to_owned();
    let ids: Vec<String> = made["checklist"][&*parent]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_owned())
        .collect();
    let child = under(&parent, "做到一半的");
    let (s, at) = tree(&t.pc, &dir, "检查项下面的");
    patch(&t.pc, &s, &child, Operation::Start);
    patch(&t.pc, &s, &child, Operation::Release);
    let note = Some("环境确认过了".to_owned());
    let one = atm_service::work::ChecklistSingle {
        task_key: Some(parent.clone()),
        checklist_id: ids[0].clone(),
        expected_checklist_version: Some(0),
        legacy_version_name: false,
        status: ChecklistStatus::Done,
        evidence: None,
        note: note.clone(),
    };
    t.pc.service
        .update_checklist(&agent(), &target(&main), one)
        .unwrap();
    twice(&t.pc, &main, &parent, &at);
    let no = parent.rsplit('-').next().unwrap();
    let sql = format!("SELECT version FROM work_items WHERE local_no = {no}");
    let all = atm_service::work::ChecklistBatch {
        task_key: parent.clone(),
        expected_version: Some(scalar(&t.pc, &sql)),
        items: vec![atm_service::work::ChecklistChange {
            checklist_id: ids[1].clone(),
            status: ChecklistStatus::Done,
            evidence: None,
        }],
        note,
    };
    t.pc.service
        .update_checklist_batch(&agent(), &target(&main), all)
        .unwrap();
    twice(&t.pc, &main, &parent, &at);
}

/// 最后干活的会话目录已经不在了（工作区合并后删掉），或在另一台：看再前一个，不直接落到来交的那里。
#[test]
fn the_one_before_counts_when_the_last_has_no_directory() {
    let t = two("再前一个");
    let dir = repo(&t.pc);
    let main = begin(&t.pc, &dir);
    let (first, at) = tree(&t.pc, &dir, "还在的");
    patch(&t.pc, &first, &t.key, Operation::Start);
    patch(&t.pc, &first, &t.key, Operation::Release);
    let (last, gone) = tree(&t.pc, &dir, "删掉的");
    patch(&t.pc, &last, &t.key, Operation::Start);
    patch(&t.pc, &last, &t.key, Operation::Release);
    git(
        &dir,
        &["worktree", "remove", "--force", &gone.display().to_string()],
    );
    twice(&t.pc, &main, &t.key, &at);
}

/// 同一个项目另外克隆的一份里有没推送的提交：这边的仓库里没有那个提交，也说一声。
#[test]
fn another_clone_is_named_too() {
    let t = two("另外克隆的");
    let dir = repo(&t.pc);
    let main = begin(&t.pc, &dir);
    git(&t.pc.dir, &["clone", "-q", "我的 项目", "另一份"]);
    let clone = t.pc.dir.join("另一份");
    let (path, common) = (clone.clone(), clone.join(".git"));
    t.pc.service
        .store()
        .write(move |tx| {
            tx.execute(
                "INSERT INTO project_paths (id, project_id, path_key, canonical_path, git_common_dir, is_primary, last_seen_at)
                 VALUES ('PQ', 'PA', ?1, ?1, ?2, 0, '2026-10-01T00:00:00.000Z')",
                [path.display().to_string(), common.display().to_string()],
            )
        })
        .unwrap();
    let there = begin(&t.pc, &clone);
    patch(&t.pc, &there, &t.key, Operation::Start);
    patch(&t.pc, &there, &t.key, Operation::Release);
    patch(&t.pc, &main, &t.key, Operation::Start);
    std::fs::write(dir.join("half.txt"), "一半\n").unwrap();
    let r = twice(&t.pc, &main, &t.key, &dir);
    assert!(r.get("warning").is_none(), "{r}");
    std::fs::write(clone.join("more.txt"), "另一半\n").unwrap();
    commit(&clone, "那边的一半");
    let r = twice(&t.pc, &main, &t.key, &dir);
    let warning = r["warning"].as_str().unwrap();
    assert!(warning.contains("另一份 里没推送的提交"), "{r}");
}

/// 先后交的两个任务，各是各的一份：交回时另一个分支上的提交带不走，没取过的也不冒充，取另一份时原来分支上的提交留在那里，
/// 都说一声。
#[test]
fn two_tasks_handed_over_at_different_times() {
    let t = two("先后两个");
    let dir = repo(&t.pc);
    let place = t.mac.dir.join("我们的");
    std::fs::create_dir_all(&place).unwrap();
    git(&place, &["init", "-q"]);
    bind(&t.mac, &place);
    let (s, sm) = (begin(&t.pc, &dir), begin(&t.mac, &place));
    let second = t.pc.seed_task("PA", "晚上的");
    std::fs::write(dir.join("a.txt"), "中午\n").unwrap();
    hand(&t.pc, &s, &t.key, MAC);
    std::fs::write(dir.join("b.txt"), "晚上\n").unwrap();
    hand(&t.pc, &s, &second, MAC);
    t.sync();
    let all = shells();
    let (_, shell) = all.last().unwrap();
    run(shell, &place, &take(&t.mac, &second, Some(&sm)).unwrap());
    assert_eq!(files(&place), files(&dir));
    commit(&place, "晚上的做完了");
    let on = git(&place, &["symbolic-ref", "--short", "HEAD"]);
    let r = hand(&t.mac, &sm, &second, PC);
    assert!(r["code"].is_string() && r.get("warning").is_none(), "{r}");
    std::fs::write(place.join("c.txt"), "接着写\n").unwrap();
    let r = hand(&t.mac, &sm, &t.key, PC);
    let warning = r["warning"].as_str().unwrap();
    assert!(warning.contains("带来的代码（在这里没取过）"), "{r}");
    git(&place, &["switch", "-q", "-c", "别处", "HEAD~1"]);
    let r = hand(&t.mac, &sm, &second, PC);
    let warning = r["warning"].as_str().unwrap();
    assert!(warning.contains(&format!("分支 {on} 上的提交")), "{r}");

    // 切过去以后，原来分支上多出来的提交列得出来：那台的新提交这里还没有，取之前比不了。
    commit(&place, "mine stays");
    commit(&dir, "PC 又做完一段");
    std::fs::write(dir.join("a.txt"), "再来一份\n").unwrap();
    let last = t.pc.seed_task("PA", "第三个");
    hand(&t.pc, &s, &last, MAC);
    t.sync();
    let command = take(&t.mac, &last, Some(&sm)).unwrap();
    for (name, shell) in &all {
        undo(&place);
        git(&place, &["switch", "-q", "别处"]);
        let out = run(shell, &t.mac.dir, &command);
        assert!(
            out.contains("only on ") && out.contains("mine stays"),
            "{name}: {out}"
        );
    }
    assert_eq!(files(&place), files(&dir));
}

/// 同步来的项目，开工以后才 `git init`，也没写过进度：说不准是不是它的仓库，不带，但要说一声。
#[test]
fn a_repository_made_after_the_session_began_is_mentioned() {
    let t = two("后来才建");
    t.sync();
    let place = t.mac.dir.join("新写的");
    std::fs::create_dir_all(&place).unwrap();
    let s = begin(&t.mac, &place);
    git(&place, &["init", "-q"]);
    std::fs::write(place.join("a.txt"), "一\n").unwrap();
    commit(&place, "first");
    let r = hand(&t.mac, &s, &t.key, PC);
    let said = r["warning"].as_str().unwrap_or_default();
    assert!(said.contains("没找到这个项目的仓库"), "{r}");
}

/// 这台自己忽略的文件（多半是本机的配置）：git 切换时默认直接盖掉，连个影子都不留。要停下来说清楚，挪开再跑一遍就行。
#[test]
fn an_ignored_file_is_never_overwritten() {
    let t = two("忽略的");
    let dir = repo(&t.pc);
    std::fs::write(dir.join("config.local.json"), "PC 的\n").unwrap();
    let s = begin(&t.pc, &dir);
    hand(&t.pc, &s, &t.key, MAC);
    t.sync();
    git(
        &t.mac.dir,
        &["clone", "-q", &dir.display().to_string(), "clone"],
    );
    let clone = t.mac.dir.join("clone");
    bind(&t.mac, &clone);
    std::fs::write(clone.join(".git/info/exclude"), "config.local.json\n").unwrap();
    let mine = clone.join("config.local.json");
    std::fs::write(&mine, "Mac 自己的\n").unwrap();
    let sm = begin(&t.mac, &clone);
    let command = code(&t.mac, &sm);
    let (_, shell) = &shells()[0];
    let out = run(shell, &clone, &command);
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "Mac 自己的\n");
    assert!(out.contains("config.local.json"), "{out}");
    assert!(out.ends_with("[败]"), "{out}");
    std::fs::rename(&mine, clone.join("mine.bak")).unwrap();
    let out = run(shell, &clone, &command);
    assert!(out.ends_with("[成]"), "{out}");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "PC 的\n");
}

/// 说明有一份暂时读不出来：停在这里，不把中继上那台还没取的当成没用的删掉。任务还没到的那台，先到的代码也留着，满 14 天为止。
#[test]
fn what_cannot_be_read_is_not_thrown_away() {
    let t = two("读不出");
    let dir = repo(&t.pc);
    std::fs::write(dir.join("a.txt"), "二\n").unwrap();
    let s = begin(&t.pc, &dir);
    hand(&t.pc, &s, &t.key, MAC);
    t.p.sync_now(&user()).unwrap();
    assert_eq!(mail(&t.mac), 1);
    let out = t.pc.dir.join("sync/handoff/out");
    let note = kept(&t.pc, "out").remove(0);
    std::fs::rename(out.join(&note), out.join("away")).unwrap();
    std::fs::create_dir(out.join(&note)).unwrap();
    assert!(t.p.sync_now(&user()).is_err());
    assert_eq!(mail(&t.mac), 1);
    std::fs::remove_dir(out.join(&note)).unwrap();
    std::fs::rename(out.join("away"), out.join(&note)).unwrap();
    t.p.sync_now(&user()).unwrap();
    t.m.sync_now(&user()).unwrap();
    assert_eq!(kept(&t.mac, "in").len(), 2);

    let fresh = world("代码 读不出 任务没到", &[]);
    let received = fresh.dir.join("sync/handoff/in");
    std::fs::create_dir_all(&received).unwrap();
    for name in kept(&t.mac, "in") {
        let from = t.mac.dir.join("sync/handoff/in").join(&name);
        std::fs::copy(from, received.join(&name)).unwrap();
    }
    tidy(&fresh, 1);
    assert_eq!(kept(&fresh, "in").len(), 2);
    tidy(&fresh, 15);
    assert_eq!(kept(&fresh, "in"), [""; 0]);
}

/// 在目录 `place` 里开工。
fn begin_in(w: &World, code: &str, place: &Path) -> String {
    let mut r = BeginRequest::new("claude");
    r.selector.code = Some(code.into());
    r.cwd = Some(place.display().to_string());
    let r = w.service.begin(&agent(), r).unwrap();
    r.result["session"]["id"].as_str().unwrap().to_owned()
}

/// 新建项目 `NEW`，在它的仓库里做了一半：项目 ID、任务键、会话。
fn half_done_in_new(w: &World) -> (String, String, String) {
    let mut r = atm_service::project::CreateProjectRequest::new("新项目");
    r.code = Some("NEW".into());
    w.service.create_project(&user(), r).unwrap();
    let id = w.service.ui_project(&user(), "NEW").unwrap()["id"].clone();
    let id = id.as_str().unwrap().to_owned();
    let place = w.dir.join("新项目");
    std::fs::create_dir_all(&place).unwrap();
    git(&place, &["init", "-q"]);
    std::fs::write(place.join("a.txt"), "一\n").unwrap();
    commit(&place, "first");
    std::fs::write(place.join("a.txt"), "一半\n").unwrap();
    let s = begin_in(w, "NEW", &place);
    let item = atm_service::work::CreateItem {
        title: "做到一半".into(),
        ..Default::default()
    };
    let to = Target::new(&*id, Some(&s), "seed-new");
    let made = w.service.create_work_items(&agent(), &to, vec![item]);
    let key = made.unwrap().result["items"][0]["key"].clone();
    (id, key.as_str().unwrap().to_owned(), s)
}

fn hand_new(w: &World, (id, key, session): &(String, String, String)) -> Value {
    let t = Target::new(&**id, Some(session), "hand-new");
    let git = w.service.pack_code(&agent(), &t, key, MAC).unwrap();
    let req = AssignRequest {
        task_key: key.clone(),
        to: MAC.into(),
        note: Some("还差联调".into()),
        git,
    };
    let r = w.service.assign_work_item(&agent(), &t, req).unwrap();
    r.result["assigned"].clone()
}

/// Mac 不在时新建项目、做到一半就交给它：项目开始同步时，交接说明和代码跟着一起到。
#[test]
fn a_project_handed_over_before_it_was_synced_arrives_whole() {
    let t = two("还没同步");
    t.wire.unplugged.store(true, Ordering::SeqCst);
    let new = half_done_in_new(&t.pc);
    hand_new(&t.pc, &new);
    t.wire.unplugged.store(false, Ordering::SeqCst);
    t.sync();
    assert_eq!(pending(&t.p), 0);

    let r = BriefRequest {
        session: Some(begin_in(&t.mac, "NEW", &workplace(&t.mac))),
        max_chars: 5000,
        ..BriefRequest::default()
    };
    let b = t.mac.service.brief(&agent(), "NEW", &r).unwrap();
    let assigned = &b["assigned"][0];
    assert_eq!(
        (&assigned["key"], &assigned["from"]),
        (&json!(new.1), &json!(PC)),
        "{b}"
    );
    assert!(
        assigned["note"].as_str().unwrap().starts_with("还差联调"),
        "{b}"
    );
    assert!(
        assigned["code"].as_str().unwrap().starts_with(NO_REPO),
        "{b}"
    );
}

/// 断着网时两台各建了一个同代码的项目，这台还把任务交了过去：连上以后才知道到不了。任务还给这台，能接着做；代码也不送。
#[test]
fn a_task_that_can_never_arrive_comes_back() {
    let t = two("撞代码");
    t.wire.unplugged.store(true, Ordering::SeqCst);
    let mut r = atm_service::project::CreateProjectRequest::new("Mac 上的");
    r.code = Some("NEW".into());
    t.mac.service.create_project(&user(), r).unwrap();
    t.m.sync_now(&user()).unwrap();
    let new = half_done_in_new(&t.pc);
    assert!(hand_new(&t.pc, &new)["code"].is_string());
    t.wire.unplugged.store(false, Ordering::SeqCst);
    t.sync();
    assert_eq!(
        t.p.status(&user()).unwrap()["skipped"],
        json!([{ "code": "NEW", "reason": "SAME_CODE_OTHER_ID" }])
    );
    assert_eq!(pending(&t.p), 0);
    assert_eq!((mail(&t.mac), kept(&t.mac, "in").len()), (0, 0));
    let (id, key, s) = &new;
    let start = vec![PatchItem::new(key, Operation::Start)];
    let to = Target::new(&**id, Some(s), "start-new");
    t.pc.service.patch_work_items(&agent(), &to, start).unwrap();
}

/// 连上之前就在主机上的项目只留在主机：交给那台，那台永远看不到，不能说交好了。
#[test]
fn a_task_in_a_project_that_stays_here_cannot_be_handed_over() {
    let mac = world("代码 只留在这 mac", &[("OLD", "OLD", true)]);
    let pc = world("代码 只留在这 pc", &[("PA", "PA", true)]);
    let key = mac.seed_task("OLD", "只在 Mac 上");
    let (m, p) = (desk(&mac, MAC, &Wire::new()), desk(&pc, PC, &Wire::new()));
    pair(&mac, &m, &p);
    m.sync_now(&user()).unwrap();
    let s = begin_in(&mac, "OLD", &repo_only(&mac));
    let assign = |to: &str| {
        let req = AssignRequest {
            task_key: key.clone(),
            to: to.into(),
            note: None,
            git: None,
        };
        let t = Target::new("OLD", Some(&s), format!("old-{to}"));
        mac.service.assign_work_item(&agent(), &t, req)
    };
    let e = assign(PC).unwrap_err();
    assert_eq!(e.details["reason"], "PROJECT_LOCAL_ONLY", "{e:?}");
    assert!(assign("here").is_ok());
    // 收工时也不叫人去交。
    let start = vec![PatchItem::new(&key, Operation::Start)];
    let t = Target::new("OLD", Some(&s), "old-start");
    mac.service.patch_work_items(&agent(), &t, start).unwrap();
    let facts = mac.service.code_facts(&agent(), "OLD", &s).unwrap();
    assert_eq!(facts, None);
    let shown = mac.service.ui_work_item(&user(), "OLD", &key).unwrap();
    assert!(shown.get("computers").is_none(), "{shown}");
}

/// 改了再交：那台只留最新的一份，中继上不积旧的。任务做完，两边的文件、仓库里的 ref 都清掉；没做完也只留 14 天。
#[test]
fn a_newer_snapshot_replaces_the_old_one_and_the_end_cleans_up() {
    let t = two("换新");
    let dir = repo(&t.pc);
    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    std::fs::write(dir.join("a.txt"), "第一次\n").unwrap();
    hand(&t.pc, &s, &t.key, MAC);
    t.p.sync_now(&user()).unwrap();
    assert_eq!(mail(&t.mac), 1);
    // Mac 还没来取，又交了一次。
    std::fs::write(dir.join("a.txt"), "第二次\n").unwrap();
    hand(&t.pc, &s, &t.key, MAC);
    assert_eq!(
        pending(&t.p)
            - scalar(
                &t.pc,
                "SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'"
            ),
        1
    );
    t.p.sync_now(&user()).unwrap();
    tidy(&t.pc, 0);
    t.p.sync_now(&user()).unwrap();
    assert_eq!(mail(&t.mac), 1, "only the newer one is left on the relay");
    t.m.sync_now(&user()).unwrap();
    t.p.sync_now(&user()).unwrap();
    let sm = begin(&t.mac, &t.mac.dir);
    let there = settle(&t.mac, &code(&t.mac, &sm));
    let (_, shell) = &shells()[0];
    run(shell, &t.mac.dir, &code(&t.mac, &sm));
    assert_eq!(
        std::fs::read_to_string(there.join("a.txt")).unwrap(),
        "第二次\n"
    );
    assert_eq!(kept(&t.mac, "in").len(), 2);

    // 没有变化的一轮仍然只有一个请求。
    let before = t.wire.count();
    t.p.sync_now(&user()).unwrap();
    assert_eq!(t.wire.count() - before, 1);

    // 没做完：13 天还在，14 天以后没有了。
    let refs = |dir: &Path| git(dir, &["for-each-ref", "--format=%(refname)", "refs/atm"]);
    tidy(&t.mac, 13);
    tidy(&t.pc, 13);
    assert_eq!((kept(&t.mac, "in").len(), kept(&t.pc, "out").len()), (2, 1));
    assert_eq!(refs(&dir), "refs/atm/handoff/PA-T-0001");
    tidy(&t.mac, 15);
    assert_eq!(kept(&t.mac, "in"), [""; 0]);

    // 做完了：交出去的那台随后也清掉，用户的分支照旧。
    patch(&t.mac, &sm, &t.key, Operation::Start);
    patch(&t.mac, &sm, &t.key, Operation::Complete);
    t.m.sync_now(&user()).unwrap();
    t.p.sync_now(&user()).unwrap();
    tidy(&t.pc, 0);
    assert_eq!((kept(&t.pc, "out"), refs(&dir)), (vec![], String::new()));
    assert_eq!(git(&dir, &["branch"]), "* main");
}

/// 交接没写成（这里是任务已经由别人领着）、或写成了却没人点名的快照：不送、不算待上传，之后清掉。退出同步也清掉。
#[test]
fn a_snapshot_nobody_named_is_never_sent() {
    let t = two("没点名");
    let dir = repo(&t.pc);
    std::fs::write(dir.join("a.txt"), "二\n").unwrap();
    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    t.sync();
    let clean = pending(&t.p);
    let made =
        t.pc.service
            .pack_code(&agent(), &target(&s), &t.key, MAC)
            .unwrap()
            .unwrap();
    assert!(made.code.unwrap().tip.is_some());
    assert_eq!(kept(&t.pc, "out").len(), 2);
    assert_eq!(pending(&t.p), clean);
    t.p.sync_now(&user()).unwrap();
    assert_eq!(mail(&t.mac), 0);
    tidy(&t.pc, 0);
    assert_eq!(
        kept(&t.pc, "out").len(),
        2,
        "the write may still be on its way"
    );
    tidy(&t.pc, 1);
    assert_eq!(kept(&t.pc, "out"), [""; 0]);
    assert_eq!(git(&dir, &["for-each-ref", "refs/atm"]), "");

    // 留在这台、名字写错、任务不存在：什么都不做。
    for (key, to) in [(&*t.key, "here"), (&*t.key, PC), (&*t.key, "笔记本")] {
        let made = t.pc.service.pack_code(&agent(), &target(&s), key, to);
        assert!(made.unwrap().is_none(), "{to}");
    }
    assert_eq!(kept(&t.pc, "out"), [""; 0]);

    hand(&t.pc, &s, &t.key, MAC);
    t.p.leave(&user()).unwrap();
    assert_eq!(kept(&t.pc, "out"), [""; 0]);
    assert_eq!(git(&dir, &["for-each-ref", "refs/atm"]), "");
}

/// 中继上的一份坏了、缺了一段、自称大得离谱：跳过它，项目照常同步，那台如实说代码还没到；重新交一次就好。
#[test]
fn a_broken_snapshot_never_stops_the_sync() {
    let t = two("坏的");
    let dir = repo(&t.pc);
    std::fs::write(dir.join("a.txt"), "二\n").unwrap();
    std::fs::write(dir.join("n.bin"), noise(300_000, 9)).unwrap();
    let s = begin(&t.pc, &dir);
    patch(&t.pc, &s, &t.key, Operation::Start);
    let relay = t.mac.dir.join("sync/lan-relay.sqlite");
    let sm = begin(&t.mac, &t.mac.dir);
    // 每次先只让 PC 送，动过手脚再让 Mac 取。
    for (n, spoil) in [
        "UPDATE docs SET data = replace(data, '\"c\":\"', '\"c\":\"AAAA') WHERE key = (SELECT max(key) FROM docs WHERE key LIKE '%/h/%/0')",
        "UPDATE docs SET data = replace(data, '\"n\":', '\"n\":9') WHERE key = (SELECT max(key) FROM docs WHERE key LIKE '%/h/%/0')",
        "DELETE FROM docs WHERE key = (SELECT max(key) FROM docs WHERE key LIKE '%/h/%.1')",
    ]
    .into_iter()
    .enumerate()
    {
        hand(&t.pc, &s, &t.key, MAC);
        t.p.sync_now(&user()).unwrap();
        let c = rusqlite::Connection::open(&relay).unwrap();
        assert_eq!(c.execute(spoil, []).unwrap(), 1, "{spoil}");
        let title = format!("之后加的 {n}");
        t.pc.seed_task("PA", &title);
        t.p.sync_now(&user()).unwrap();
        for _ in 0..2 {
            let r = t.m.sync_now(&user()).unwrap();
            assert_eq!(r.code.received, 0, "{spoil}");
        }
        assert!(titles(&t.mac, "PA").contains(&title), "{spoil}");
        assert!(code(&t.mac, &sm).starts_with("代码还没到"), "{spoil}");
    }
    hand(&t.pc, &s, &t.key, MAC);
    t.sync();
    assert!(code(&t.mac, &sm).starts_with(NO_REPO));
    assert_eq!(mail(&t.mac), 0, "the broken ones went with it");
}

/// 经自建中继：写请求每轮有限，几轮送完，没送完就仍是待上传；对方收到一半被限流，下一轮从断的那段接着收。
#[test]
fn over_a_relay_with_limits_it_takes_a_few_rounds() {
    let relay = MemoryRelay::new(false);
    let manual = |w: &World, name: &str| {
        let wire: Arc<dyn atm_sync::transport::Transport> = Arc::new(relay.clone());
        desk_with(w, name, wire, MANUAL, None)
    };
    let pc = world("代码 中继 pc", &[("PA", "PA", true)]);
    let mac = world("代码 中继 mac", &[]);
    fence(&mac);
    fence(&pc);
    let key = pc.seed_task("PA", "写到一半");
    let (p, m) = (manual(&pc, PC), manual(&mac, MAC));
    let on = p
        .enable(&user(), support::world::RELAY_URL, TOKEN, None)
        .unwrap();
    m.join(&user(), on["pairingCode"].as_str().unwrap(), None)
        .unwrap();
    pc.service.on_sync_soon(None);
    // 见到 Mac 写的东西，才会重读名册。
    mac.seed_task("PA", "Mac 加的");
    m.sync_now(&user()).unwrap();
    p.sync_now(&user()).unwrap();
    p.sync_now(&user()).unwrap();

    let dir = repo(&pc);
    std::fs::write(dir.join("n.bin"), noise(6_500_000, 21)).unwrap();
    let s = begin(&pc, &dir);
    patch(&pc, &s, &key, Operation::Start);
    hand(&pc, &s, &key, MAC);
    // 出站暂停（别的程序动过库）：不写也不删，仍是待上传。
    let db = pc.dir.join("atm.sqlite");
    let raw = |sql: &str| {
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute(sql, [])
            .unwrap()
    };
    p.sync_now(&user()).unwrap();
    let uploaded = relay.keys().iter().filter(|k| k.contains("/h/")).count();
    assert!(uploaded > 0);
    raw("INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('PA', 'wic', '\"X\"')");
    let r = p.sync_now(&user()).unwrap();
    assert_eq!(
        relay.keys().iter().filter(|k| k.contains("/h/")).count(),
        uploaded
    );
    assert!(r.paused, "{r:?}");
    assert_eq!(pending(&p), 1);
    raw("DELETE FROM sync_dirty");

    let mut rounds = 1;
    while pending(&p) > 0 {
        // 还没送完的，那台不去碰。
        assert_eq!(m.sync_now(&user()).unwrap().code.received, 0);
        let from = relay.request_count();
        p.sync_now(&user()).unwrap();
        let code = |k: &&String| k.contains("/h/");
        assert!(relay.puts_since(from).iter().filter(code).count() <= 16);
        rounds += 1;
        assert!(rounds < 10);
    }
    assert!(rounds >= 3, "{rounds}");

    let second = relay
        .keys()
        .into_iter()
        .find(|k| k.contains("/h/") && k.ends_with("/1"))
        .unwrap();
    {
        let mut state = relay.state();
        state.retry_after = Some(0);
        for _ in 0..5 {
            state
                .faults
                .push(("GET", second.clone(), 429, "RATE_LIMITED".into()));
        }
    }
    assert_eq!(m.sync_now(&user()).unwrap().code.received, 0);
    let from = relay.request_count();
    assert_eq!(m.sync_now(&user()).unwrap().code.received, 1);
    let first_again = relay.state().requests[from..]
        .iter()
        .filter(|r| r.method == "GET")
        .filter_map(|r| r.key.clone())
        .any(|k| k.contains("/h/") && k.rsplit('/').next().unwrap().starts_with('0'));
    assert!(!first_again, "the first segment is not read twice");
    assert!(!relay.keys().iter().any(|k| k.contains("/h/")));
    let sm = begin(&mac, &mac.dir);
    let there = settle(&mac, &code(&mac, &sm));
    let (_, shell) = &shells()[0];
    let out = run(shell, &mac.dir, &code(&mac, &sm));
    assert_eq!(files(&there), files(&dir), "{out}");
}
