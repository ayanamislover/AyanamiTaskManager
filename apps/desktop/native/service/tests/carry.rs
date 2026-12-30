//! 做快照的各种仓库（ADR-021 第 4 节）：还没有提交、合并到一半、子模块、LFS、链接工作区、用户的奇怪设置。哪一种都不挡住
//! 交接，没带的都说得出来。送到另一台、照命令取，在 `atm-sync` 的 `tests/desk_code.rs`。

mod support;

use atm_service::carry::Outgoing;
use atm_service::work::{AssignRequest, Carried, GitFacts};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;

const THERE: &str = "办公室";

fn git(dir: &Path, args: &[&str]) -> String {
    let (code, out) = try_git(dir, args);
    assert!(code, "git {args:?}: {out}");
    out
}

fn try_git(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let said = [&out.stdout[..], &out.stderr].concat();
    let said = String::from_utf8_lossy(&said).trim_end().to_owned();
    (out.status.success(), said)
}

/// 这台是 0 号，另一台叫「办公室」；一个仓库，里面一个提交；一个从仓库目录开工的会话、一个开了工的任务。
struct Desk {
    w: World,
    dir: PathBuf,
    session: String,
    key: String,
}

fn desk(name: &str) -> Desk {
    let w = world(name);
    w.exec(&format!(
        "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, 'SP', 'pc-000000000000', 0, '5a5a000000000000', 1, '0000000000000000', 'ACTIVE', '{T0}')"
    ));
    let names = BTreeMap::from([(0, "mac-mini".to_owned()), (1, THERE.to_owned())]);
    w.svc
        .store()
        .write(move |tx| atm_service::sites::store_names(tx, &names).map(|_| ()))
        .unwrap();
    let dir = w.dir.join("仓 库");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "core.autocrlf", "false"]);
    let key = w.task("写到一半");
    Desk {
        session: begin(&w, &dir),
        w,
        dir,
        key,
    }
}

fn begin(w: &World, cwd: &Path) -> String {
    let mut req = atm_service::session::BeginRequest::new("claude");
    req.selector.code = Some("ATM".into());
    req.cwd = Some(cwd.display().to_string());
    let r = w.svc.begin(&agent(), req).unwrap();
    r.result["session"]["id"].as_str().unwrap().to_owned()
}

impl Desk {
    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.join(name), text).unwrap();
    }

    fn commit(&self, message: &str) {
        git(&self.dir, &["add", "-A"]);
        git(&self.dir, &["commit", "-q", "-m", message]);
    }

    fn pack(&self) -> GitFacts {
        let target = self.w.target(Some(&self.session));
        let facts = self
            .w
            .svc
            .pack_code(&agent(), &target, &self.key, THERE)
            .unwrap();
        facts.unwrap()
    }

    /// 交出去，返回写成进度的那段话。
    fn hand(&self, note: Option<&str>, facts: GitFacts) -> String {
        let target = self.w.target(Some(&self.session));
        let req = AssignRequest {
            task_key: self.key.clone(),
            to: THERE.into(),
            note: note.map(str::to_owned),
            git: Some(facts),
        };
        self.w.svc.assign_work_item(&agent(), &target, req).unwrap();
        let last = "SELECT summary FROM progress_updates ORDER BY created_at DESC, id DESC LIMIT 1";
        self.w.scalar(last).as_str().unwrap().to_owned()
    }

    fn code(&self) -> Carried {
        self.pack().code.unwrap()
    }

    fn sent(&self) -> Outgoing {
        let mut all = self.w.svc.carry().outgoing().unwrap();
        all.sort_by(|a, b| a.parcel.rev.cmp(&b.parcel.rev));
        all.pop().unwrap()
    }

    fn bundle_path(&self) -> PathBuf {
        let p = self.sent().parcel;
        let name = format!("{}-{}.bundle", p.key, p.rev);
        self.w.dir.join("sync/handoff/out").join(name)
    }

    fn bundle(&self) -> Vec<u8> {
        std::fs::read(self.bundle_path()).unwrap()
    }

    /// 在一个空仓库里取出来，返回它的目录与分支上的提交说明。
    fn take(&self) -> (PathBuf, String) {
        let o = self.sent();
        let there = self.w.dir.join(format!("那台-{}", o.parcel.rev));
        std::fs::create_dir_all(&there).unwrap();
        let bundle = there.join("x.bundle");
        std::fs::write(&bundle, self.bundle()).unwrap();
        git(&there, &["init", "-q", "-b", "none"]);
        let spec = format!("refs/atm/handoff/{}:refs/heads/x", o.parcel.key);
        git(&there, &["fetch", "-q", "x.bundle", &spec]);
        git(&there, &["checkout", "-q", "x"]);
        std::fs::remove_file(bundle).unwrap();
        let log = git(&there, &["log", "--format=%s"]);
        (there, log)
    }
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

/// 刚 `git init`、一个提交都没有：不带，请先提交一次。用户的仓库不动。
#[test]
fn a_repository_without_commits() {
    let d = desk("carry-unborn");
    d.write("a.txt", "一\n");
    d.write("b.txt", "二\n");
    git(&d.dir, &["add", "b.txt"]);
    let facts = d.pack();
    assert_eq!((facts.head, facts.uncommitted), (None, 2));
    let (why, how) = facts.code.unwrap().failed.unwrap();
    assert_eq!(why, "这个仓库还没有提交过");
    assert!(how.starts_with("先提交一次"), "{how}");
    assert_eq!(git(&d.dir, &["for-each-ref"]), "");
    assert_eq!(
        git(&d.dir, &["status", "--porcelain"]),
        "A  b.txt\n?? a.txt"
    );
    // 一个文件都没有：没有要带的。
    let empty = desk("carry-empty");
    assert_eq!(empty.pack().code, None);
    // Finder 写的不算改动：不说「有改动没提交」。
    empty.write(".DS_Store", "Finder");
    let facts = empty.pack();
    assert_eq!((facts.uncommitted, facts.code), (0, None));
    // 已经暂存进去的也不带。
    empty.write("a.txt", "一\n");
    git(&empty.dir, &["add", "a.txt"]);
    git(&empty.dir, &["commit", "-q", "-m", "first"]);
    empty.write("a.txt", "二\n");
    git(&empty.dir, &["add", "-A"]);
    let code = empty.pack().code.unwrap();
    assert_eq!(code.left_out, [""; 0]);
    let tree = ["ls-tree", "--name-only", code.tip.as_deref().unwrap()];
    assert_eq!(git(&empty.dir, &tree), "a.txt");
}

/// 合并到一半有冲突：文件现在的内容（带冲突标记）过去，说清合并的状态没有；这台的合并原样能接着做。
#[test]
fn a_merge_in_progress() {
    let d = desk("carry-merge");
    d.write("a.txt", "一\n");
    d.commit("first");
    git(&d.dir, &["checkout", "-q", "-b", "side"]);
    d.write("a.txt", "边上\n");
    d.commit("side");
    git(&d.dir, &["checkout", "-q", "main"]);
    d.write("a.txt", "主线\n");
    d.commit("main");
    assert!(!try_git(&d.dir, &["merge", "side"]).0);
    let before = git(&d.dir, &["ls-files", "-s"]);
    let code = d.code();
    assert_eq!(
        code.left_out,
        ["没做完的合并或变基（只带了文件现在的内容）"]
    );
    assert_eq!(
        git(&d.dir, &["ls-files", "-s"]),
        before,
        "still three stages"
    );
    let (there, log) = d.take();
    assert!(read(&there, "a.txt").contains("<<<<<<<"));
    assert!(log.ends_with("main\nfirst"), "{log}");
    d.write("a.txt", "合好了\n");
    d.commit("merged");
}

/// 子模块里有改动、LFS 文件、链接工作区里的活：能带的带，带不了的点名。
#[test]
fn submodules_lfs_and_linked_worktrees() {
    let d = desk("carry-odd");
    let lib = d.w.dir.join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    git(&lib, &["commit", "-q", "--allow-empty", "-m", "lib"]);
    d.write("a.txt", "一\n");
    git(&d.dir, &["submodule", "add", "-q", "../lib", "libs/a"]);
    d.commit("first");
    std::fs::write(d.dir.join("libs/a/new.txt"), "里面的\n").unwrap();
    d.write("a.txt", "二\n");
    let code = d.code();
    assert!(code.tip.is_some());
    assert_eq!(code.left_out, ["libs/a（子模块里的改动）"]);

    // 只有 LFS 规则、没有 LFS 程序：指针照样是普通文件。
    git(&d.dir, &["config", "filter.lfs.clean", ""]);
    git(&d.dir, &["config", "filter.lfs.smudge", ""]);
    git(&d.dir, &["config", "filter.lfs.process", ""]);
    git(&d.dir, &["config", "filter.lfs.required", "false"]);
    d.write(
        ".gitattributes",
        "*.psd filter=lfs diff=lfs merge=lfs -text\n",
    );
    d.write("图.psd", "version https://git-lfs.github.com/spec/v1\n");
    let left_out = d.code().left_out;
    assert!(
        left_out.contains(&"LFS 文件的内容（只带了指针）".to_owned()),
        "{left_out:?}"
    );

    // 链接工作区有自己的索引与 HEAD。
    let tree = d.w.dir.join("tree");
    let at = tree.display().to_string();
    git(&d.dir, &["worktree", "add", "-q", "-b", "topic", &at]);
    std::fs::write(tree.join("b.txt"), "工作区里的\n").unwrap();
    git(&tree, &["add", "b.txt"]);
    let linked = Desk {
        session: begin(&d.w, &tree),
        dir: tree,
        key: d.key.clone(),
        w: d.w,
    };
    let facts = linked.pack();
    assert_eq!(facts.branch.as_deref(), Some("topic"));
    assert!(facts.code.unwrap().tip.is_some());
    let (there, _) = linked.take();
    assert_eq!(read(&there, "b.txt"), "工作区里的\n");
    assert_eq!(
        read(&there, "a.txt"),
        "一\n",
        "not the other tree's changes"
    );
}

/// 已经提交过的密钥照历史走；改过却没提交的，过去的是 HEAD 里那一版，并且点名。换行检查开到最严也不碍事。
#[test]
fn a_tracked_secret_goes_as_it_was_committed() {
    let d = desk("carry-secret");
    git(&d.dir, &["config", "core.safecrlf", "true"]);
    git(&d.dir, &["config", "core.autocrlf", "input"]);
    d.write(".env", "OLD=1\n");
    d.write("dev.key", "老的\n");
    d.write("a.txt", "一\n");
    git(&d.dir, &["add", "-A"]);
    git(&d.dir, &["commit", "-q", "-m", "first"]);
    d.write(".env", "NEW=2\n");
    d.write("a.txt", "二\r\n三\n");
    std::fs::remove_file(d.dir.join("dev.key")).unwrap();
    let code = d.code();
    assert_eq!(code.left_out, [".env（像密钥）"]);
    let (there, _) = d.take();
    assert_eq!(read(&there, ".env"), "OLD=1\n");
    assert_eq!(read(&there, "a.txt"), "二\n三\n");
    assert!(!there.join("dev.key").exists());
    assert_eq!(read(&d.dir, "a.txt"), "二\r\n三\n");

    // 只剩不该带的：没有要送的，但说出来。
    d.write("a.txt", "一\n");
    d.write("dev.key", "老的\n");
    git(&d.dir, &["init", "-q", "--bare", "../remote.git"]);
    git(
        &d.dir,
        &[
            "remote",
            "add",
            "origin",
            "https://user:pw@example.com/a.git",
        ],
    );
    git(&d.dir, &["push", "-q", "../remote.git", "main"]);
    git(
        &d.dir,
        &[
            "fetch",
            "-q",
            "../remote.git",
            "main:refs/remotes/origin/main",
        ],
    );
    let code = d.code();
    assert_eq!((code.tip, code.failed), (None, None));
    assert_eq!(code.left_out, [".env（像密钥）"]);
    // 远端地址里的口令不跟着走。
    d.write("a.txt", "四\n");
    d.code();
    let remote = d.sent().parcel.remote.unwrap();
    assert_eq!(remote.url, "https://example.com/a.git");
}

/// 远端只在这台自己的盘上、提交只推到了另一个远端：那台够不到的，包里都得有，全都推送过、工作树干净也一样。
#[test]
fn what_the_other_computer_cannot_reach_is_in_the_bundle() {
    let d = desk("carry-near");
    for name in ["near.git", "far.git", "fork.git"] {
        git(&d.w.dir, &["init", "-q", "--bare", "-b", "main", name]);
    }
    let near = d.w.dir.join("near.git").display().to_string();
    d.write("a.txt", "一\n");
    d.commit("first");
    git(&d.dir, &["remote", "add", "origin", &near]);
    git(&d.dir, &["push", "-q", "origin", "main"]);
    let facts = d.pack();
    assert_eq!((facts.uncommitted, facts.unpushed), (0, Some(false)));
    assert_eq!(facts.code.clone().unwrap().tip, facts.head);
    assert!(!d.sent().parcel.needs_remote);
    assert_eq!(d.take().1, "first");
    // 说的是带过去了，不说「都已推送」，也不说没推送。
    let note = d.hand(Some("剩联调"), facts);
    assert!(
        note.contains("代码：分支 main @ ") && note.contains("；随任务带过去了（快照 "),
        "{note}"
    );
    assert!(!note.contains("推送"), "{note}");
    d.write("a.txt", "二\n");
    assert!(d.code().tip.is_some());
    assert_eq!(d.sent().parcel.remote, None);
    let (there, log) = d.take();
    assert!(log.ends_with("first"), "{log}");
    assert_eq!(read(&there, "a.txt"), "二\n");

    // 推给别处的那个提交，`origin` 上没有：不能算「已经推送、不用带」。
    git(
        &d.dir,
        &["remote", "set-url", "origin", "git@example.com:a/b.git"],
    );
    d.write("a.txt", "三\n");
    d.commit("on the fork");
    git(
        &d.dir,
        &["remote", "add", "fork", "https://example.com/fork.git"],
    );
    git(&d.dir, &["push", "-q", "../fork.git", "main"]);
    git(&d.dir, &["update-ref", "refs/remotes/fork/main", "HEAD"]);
    let facts = d.pack();
    assert_eq!((facts.uncommitted, facts.unpushed), (0, Some(false)));
    assert_eq!(facts.code.unwrap().tip, facts.head);
    d.write("a.txt", "四\n");
    d.code();
    let sent = d.sent().parcel;
    assert_eq!(sent.remote.unwrap().url, "git@example.com:a/b.git");
    assert!(sent.needs_remote);
    git(&there, &["fetch", "-q", &near, "main"]);
    std::fs::write(there.join("x.bundle"), d.bundle()).unwrap();
    let spec = format!("refs/atm/handoff/{}:refs/heads/y", d.key);
    git(&there, &["fetch", "-q", "x.bundle", &spec]);
    let log = git(&there, &["log", "--format=%s", "y"]);
    assert!(log.ends_with("on the fork\nfirst"), "{log}");
}

/// 收到的要对得上才留：改了一个字节、说得比实际大、提交对不上的都不要，之前收好的那份还在；存着的包不算数了就不送。
#[test]
fn only_a_sound_bundle_is_kept() {
    let d = desk("carry-sound");
    d.write("a.txt", "一\n");
    d.commit("first");
    d.write("a.txt", "二\n");
    d.code();
    let carry = d.w.svc.carry();
    let o = d.sent();
    let blob = carry.blob(&o).unwrap();
    assert!(carry.receive(&blob).unwrap());
    let mut flipped = blob.clone();
    *flipped.last_mut().unwrap() ^= 1;
    let head = blob.iter().position(|b| *b == b'\n').unwrap();
    let with = |change: &dyn Fn(&mut Value)| {
        let mut said: Value = serde_json::from_slice(&blob[..head]).unwrap();
        change(&mut said);
        [said.to_string().as_bytes(), &blob[head..]].concat()
    };
    let huge = with(&|v| v["size"] = json!(1_u64 << 40));
    let other = with(&|v| v["tip"] = json!("a".repeat(40)));
    let odd = with(&|v| v["base"] = json!("$(calc)"));
    for bad in [
        &flipped,
        &huge,
        &other,
        &odd,
        &blob[..blob.len() - 1].to_vec(),
        &Vec::new(),
    ] {
        assert!(!carry.receive(bad).unwrap());
    }
    assert_eq!(carry.received().unwrap(), std::slice::from_ref(&o.parcel));
    std::fs::write(d.bundle_path(), b"changed").unwrap();
    assert_eq!(carry.blob(&o), None);
}

/// 仓库在、却查不出状态，或者登记过的仓库不见了：说出来，不能与「这个项目没有仓库」混在一起。从来没有过仓库的照旧不提。
#[test]
fn a_repository_that_cannot_be_read_is_not_the_same_as_none() {
    let d = desk("carry-unread");
    d.write("a.txt", "一\n");
    d.commit("first");
    git(
        &d.dir,
        &["remote", "add", "origin", "https://example.com/a.git"],
    );
    let failed = || d.code().failed.unwrap();
    let index = d.dir.join(".git/index");
    let good = std::fs::read(&index).unwrap();
    std::fs::write(&index, "坏的").unwrap();
    let (why, how) = failed();
    assert!(why.starts_with("git："), "{why}");
    assert!(how.starts_with("提交并推送后再发一次"), "{how}");
    let note = d.hand(Some("剩联调"), d.pack());
    assert!(
        note.starts_with("剩联调\n代码：没能带过去（git："),
        "{note}"
    );
    std::fs::write(&index, good).unwrap();

    let config = d.dir.join(".git/config");
    let good = std::fs::read(&config).unwrap();
    std::fs::write(&config, "[坏的").unwrap();
    let (why, how) = failed();
    assert!(why.starts_with("git："), "{why}");
    assert!(how.contains("git status"), "{how}");
    std::fs::write(&config, good).unwrap();
    // 再交一次、没再写说明：没查成的那一行换掉，原来的话还在。
    let note = d.hand(None, d.pack());
    assert!(note.starts_with("剩联调\n代码：分支 main @ "), "{note}");
    assert_eq!(note.matches("代码：").count(), 1, "{note}");

    // 会话开在别处：用项目登记过的仓库。那个目录没了，说一声。
    let used = d.dir.clone();
    d.w.exec(&format!(
        "INSERT INTO project_paths (id, project_id, path_key, canonical_path, git_common_dir, is_primary, last_seen_at)
         VALUES ('PP', (SELECT id FROM projects), 'used', '{0}', '{0}/.git', 1, '{T0}')",
        used.display()
    ));
    let place = d.w.dir.join("别处");
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(place.join(".git"), "gitdir: nowhere\n").unwrap();
    let elsewhere = Desk {
        session: begin(&d.w, &place),
        dir: place,
        key: d.w.task("没有仓库的"),
        w: d.w,
    };
    let target = elsewhere.w.target(Some(&elsewhere.session));
    let pack = || {
        let svc = &elsewhere.w.svc;
        svc.pack_code(&agent(), &target, &elsewhere.key, THERE)
            .unwrap()
    };
    assert_eq!(pack().unwrap().branch.as_deref(), Some("main"));
    std::fs::rename(&used, used.with_file_name("挪走了")).unwrap();
    let (why, how) = pack().unwrap().code.unwrap().failed.unwrap();
    assert_eq!(why, "没找到这个项目的仓库");
    assert!(how.contains("atm_begin"), "{how}");
    // 眼前这个是别的仓库，也不拿它顶替。
    std::fs::remove_file(elsewhere.dir.join(".git")).unwrap();
    git(&elsewhere.dir, &["init", "-q", "-b", "other"]);
    std::fs::write(elsewhere.dir.join("other.txt"), "别的\n").unwrap();
    elsewhere
        .w
        .exec("UPDATE agent_sessions SET git_common_dir = 'other/.git'");
    let (why, _) = pack().unwrap().code.unwrap().failed.unwrap();
    assert_eq!(why, "没找到这个项目的仓库");
}

/// 做不成（这里是数据目录写不进）：交接照样成，提醒里有原因与今天的办法。
#[test]
fn a_failure_never_stops_the_handover() {
    let d = desk("carry-fails");
    d.write("a.txt", "一\n");
    d.commit("first");
    d.write("a.txt", "二\n");
    std::fs::create_dir_all(d.w.dir.join("sync")).unwrap();
    std::fs::write(d.w.dir.join("sync/handoff"), "占着").unwrap();
    let target = d.w.target(Some(&d.session));
    let facts = d.pack();
    let (why, _) = facts.code.clone().unwrap().failed.unwrap();
    assert!(!why.is_empty());
    let req = AssignRequest {
        task_key: d.key.clone(),
        to: THERE.into(),
        note: None,
        git: Some(facts),
    };
    let r = d.w.svc.assign_work_item(&agent(), &target, req).unwrap();
    let assigned = &r.result["assigned"];
    let warning = assigned["warning"].as_str().unwrap();
    assert_eq!(assigned["to"], THERE);
    assert!(
        warning.contains("没能随任务带过去") && warning.contains("没有那台够得到的远端"),
        "{warning}"
    );
    assert!(assigned.get("code").is_none());
}
