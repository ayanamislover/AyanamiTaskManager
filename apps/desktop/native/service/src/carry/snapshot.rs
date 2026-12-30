//! 做一份快照：临时索引从真的索引抄来，按工作树更新，写成一个提交，接在 HEAD 后面。用户的分支、索引、工作树、
//! reflog、stash 都不动，仓库的钩子不跑；仓库里只多几个 git 对象和 `refs/atm/handoff/<任务键>`。
//!
//! 已经推送到远端的提交不带，那台从远端取。不带的文件（像密钥的、过大的新文件、嵌套的仓库与子模块）都列出来。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{
    Carried, Carry, Errand, MAX_BUNDLE, Outgoing, Parcel, Remote, TAKEN, bundle_head, private_dir,
    reference, sha256_hex, taken,
};
use crate::git::{Git, GitError, STATUS, changed, parse_status};
use crate::work::GitFacts;

/// 查状态加做快照，一共这么久。
const LIMIT: Duration = Duration::from_secs(10);
const MB: u64 = 1024 * 1024;
/// 新文件过了这么大就不带。
const MAX_NEW_FILE: u64 = 10 * MB;
/// 列文件的输出上限。
const MAX_LIST: usize = 32 * 1024 * 1024;

/// 一次只做一份：临时索引只有一个文件，断电留下的下次覆盖。
static ONE: Mutex<()> = Mutex::new(());

pub(super) fn pack(carry: &Carry, e: &Errand) -> Option<GitFacts> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let git = Git::new(Path::new(""), LIMIT);
    // 不在仓库里的、目录已经没了的（git 起不来），看下一个。
    let found = e.places.iter().find_map(|place| {
        let git = git.at(place);
        match remote(&git) {
            Err(GitError::NotGit) => None,
            Err(GitError::Failed(line)) if line.is_empty() => None,
            remote => Some((git, remote, place)),
        }
    });
    let lost = |why: String, how: String| GitFacts {
        code: Some(Carried {
            failed: Some((why, how)),
            ..Carried::default()
        }),
        ..GitFacts::default()
    };
    let Some((git, remote, place)) = found else {
        let how =
            "在仓库目录里 atm_begin(cwd, project, allow_project_create:true) 后再发一次这个 assign"
                .to_owned();
        return e
            .had_code
            .then(|| lost("没找到这个项目的仓库".to_owned(), how));
    };
    let remote = match remote {
        Ok(remote) => remote,
        Err(e) => {
            let how = "等 git status 在仓库里跑得通，再发一次这个 assign".to_owned();
            return Some(lost(why(e), how));
        }
    };
    let mut facts = match look(&git, remote.as_ref()) {
        // 没有提交可以垫在下面，到那台就分不出哪些是没提交的，交回来也没法收拾。
        Ok(seen) if seen.facts.head.is_none() && seen.facts.uncommitted > 0 => GitFacts {
            code: Some(Carried {
                failed: Some((
                    "这个仓库还没有提交过".to_owned(),
                    "先提交一次，再发一次这个 assign".to_owned(),
                )),
                ..Carried::default()
            }),
            ..seen.facts
        },
        Ok(mut seen) => {
            let something = seen.facts.uncommitted > 0 || seen.away;
            seen.after = git
                .line(&["reflog", "show", "--format=%H", TAKEN])
                .ok()
                .and_then(|out| out.lines().next().map(str::to_owned));
            let came = e.came.as_deref().map(|tip| (tip, taken(&git, tip)));
            seen.owed = matches!(came, Some((_, true)));
            seen.aside = other_branches(&git, &e.key, e.came.as_deref());
            if something && matches!(came, Some((_, false))) {
                let line = "那台当初随这个任务带来的代码（在这里没取过）";
                seen.aside.push(line.to_owned());
            }
            seen.aside.extend(left_elsewhere(&git, &e.others));
            if something || seen.owed || !seen.aside.is_empty() {
                seen.facts.code = Some(carried(carry, e, &git, &seen, remote));
            }
            seen.facts
        }
        Err(e) => lost(why(e), by_hand(remote.is_some(), None)),
    };
    facts.dir = Some(place.display().to_string());
    Some(facts)
}

/// 只看状态，不做快照。第一个在仓库里的算；看不成就当没有。
pub(super) fn facts(places: &[PathBuf]) -> Option<GitFacts> {
    let git = Git::new(Path::new(""), super::LOOK);
    places
        .iter()
        .find_map(|p| Some(look(&git.at(p), None).ok()?.facts))
}

/// 看到的仓库。
struct Seen {
    facts: GitFacts,
    /// [`STATUS`] 的输出。
    status: String,
    /// 有那台取不到的提交。
    away: bool,
    /// 这个仓库最近取过的快照。
    after: Option<String>,
    /// 任务是带着代码来的，在这里取过了。
    owed: bool,
    /// 与这个任务有关、但不在眼前这份代码里的。
    aside: Vec<String>,
}

fn look(git: &Git, remote: Option<&Remote>) -> Result<Seen, GitError> {
    let status = git.run(&STATUS, b"", MAX_LIST)?.text();
    let (head, branch, _) = parse_status(&status);
    // 有没有提交不在这些远端分支上，一个就够说明问题；从来没推过的分支、没有远端的仓库也认得出。
    let beyond = |remotes: &str| {
        let args = ["rev-list", "--max-count=1", "HEAD", "--not", remotes];
        git.line(&args).map(|out| !out.is_empty())
    };
    let unpushed = head.as_ref().map(|_| beyond("--remotes")).transpose()?;
    // 推送过，但只推到了那台够不到的、或不是它要去取的远端，也得带。
    let away = match (unpushed, remote) {
        (Some(false), Some(r)) => beyond(&format!("--remotes={}", r.name))?,
        (Some(false), None) => true,
        (unpushed, _) => unpushed == Some(true),
    };
    let facts = GitFacts {
        branch,
        head,
        uncommitted: changed(&status).filter(|line| !litter(line)).count(),
        unpushed,
        code: None,
        dir: None,
    };
    Ok(Seen {
        facts,
        status,
        away,
        after: None,
        owed: false,
        aside: Vec::new(),
    })
}

/// 失败时给人看的原因。
fn why(e: GitError) -> String {
    match e {
        GitError::Timeout => "10 秒内没做完".to_owned(),
        GitError::NotGit => "不在 git 仓库里".to_owned(),
        GitError::Failed(line) if line.is_empty() => "git 没有成功".to_owned(),
        GitError::Failed(line) => format!("git：{}", crate::work::reply::clip(&line, 120)),
    }
}

/// 没带成时怎么办。`made`：快照做好了、记在这个 ref 下。
fn by_hand(has_remote: bool, made: Option<&str>) -> String {
    match made {
        _ if has_remote => "提交并推送后再发一次这个 assign，交接说明会跟着更新".to_owned(),
        Some(r) => {
            let branch = r.rsplit_once("atm/").map_or("", |(_, b)| b);
            format!(
                "这个仓库没有那台够得到的远端，要手工带：在仓库里 git bundle create <U 盘上的文件> {r}，到那台再 git fetch <这个文件> {r}:refs/heads/{branch}"
            )
        }
        None => "这个仓库没有那台够得到的远端，要手工把整个目录拷过去".to_owned(),
    }
}

fn carried(carry: &Carry, e: &Errand, git: &Git, seen: &Seen, remote: Option<Remote>) -> Carried {
    let mut left_out = seen.aside.clone();
    let has_remote = remote.is_some();
    let failed = match snap(carry, e, git, seen, &mut left_out) {
        Ok(None) => {
            return Carried {
                left_out,
                ..Carried::default()
            };
        }
        Ok(Some((top, tip, base))) => match wrap(carry, e, git, &top, (tip, base), remote) {
            Ok(parcel) => {
                return Carried {
                    tip: Some(parcel.tip),
                    size: parcel.size,
                    left_out,
                    failed: None,
                };
            }
            Err(why) => (why, by_hand(has_remote, Some(&reference(&e.key)))),
        },
        Err(e) => (why(e), by_hand(has_remote, None)),
    };
    Carried {
        failed: Some(failed),
        ..Carried::default()
    }
}

/// 看名字像密钥的。
fn secret(name: &str) -> bool {
    let name = name.to_lowercase();
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    let env = name.starts_with(".env") && !matches!(ext, "example" | "sample" | "template");
    let ssh = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];
    // `secrets.local.json` 也算：看第一段。
    let first = name.split('.').next().unwrap_or_default();
    let named = name.starts_with("credentials") || matches!(first, "secrets" | "token" | "tokens");
    env || matches!(
        ext,
        "pem" | "key" | "p8" | "p12" | "pfx" | "jks" | "keystore" | "token"
    ) || matches!(
        &*name,
        ".netrc" | "_netrc" | ".npmrc" | ".pypirc" | ".git-credentials" | "token"
    ) || (ext != "pub" && ssh.iter().any(|k| name.starts_with(k)))
        || (named && atm_metrics::code_kind(&name).is_none())
}

/// Finder 随手写的，不是谁的改动。
fn litter(path: &str) -> bool {
    path.rsplit(['/', ' ']).next() == Some(".DS_Store")
}

/// 工作树里有没有没提交的改动；有的话，收的时候哪些要留在原地：交出去时不会带的那些。
pub(super) fn loose(git: &Git) -> Result<Option<Vec<String>>, GitError> {
    let top = PathBuf::from(git.line(&["rev-parse", "--show-toplevel"])?);
    // 子模块里的收不走，不算。
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--ignore-submodules=all",
        "--untracked-files=all",
    ];
    let (mut any, mut stays) = (false, Vec::new());
    for line in lossy(&list(git, &args)?).split('\0') {
        // `XY 路径`
        let Some((state, path)) = line.split_at_checked(3) else {
            continue;
        };
        let new = state.starts_with(['?', 'A']);
        match path.ends_with('/') || refuse(&top, path, new).is_some() {
            _ if litter(path) => {}
            true => stays.push(path.to_owned()),
            false => any = true,
        }
    }
    Ok(any.then_some(stays))
}

/// 这个任务的提交还在它自己的 `handoff/…` 分支上，现在检出的不含它们。`came`：取来以后没动过的不算。
fn other_branches(git: &Git, key: &str, came: Option<&str>) -> Vec<String> {
    let mine = format!("refs/heads/handoff/{}-*", super::safe(key));
    let args = [
        "for-each-ref",
        "--no-merged=HEAD",
        "--format=%(objectname) %(refname:short)",
        &mine,
    ];
    let found = git.line(&args).unwrap_or_default();
    let found = found.lines().filter_map(|l| l.split_once(' '));
    found
        .filter(|(at, _)| Some(*at) != came)
        .map(|(_, branch)| format!("分支 {branch} 上的提交（现在检出的不是它）"))
        .collect()
}

/// 干过这个任务的其他工作区里，还有没提交的改动、或这里没有的没推送的提交的。
fn left_elsewhere(here: &Git, others: &[PathBuf]) -> Vec<String> {
    let top = |git: &Git| git.line(&["rev-parse", "--show-toplevel"]).ok();
    let mut seen: Vec<String> = top(here).into_iter().collect();
    let mut out = Vec::new();
    for dir in others {
        let git = here.at(dir);
        let Some(at) = top(&git).filter(|at| !seen.contains(at)) else {
            continue;
        };
        if let Ok(there) = look(&git, None) {
            let only_there = |head: &String| {
                let args = [
                    "rev-list",
                    "--max-count=1",
                    head,
                    "--not",
                    "HEAD",
                    "--remotes",
                ];
                // 另外克隆的一份，它的提交这里没有：看它自己推了没有。
                here.line(&args)
                    .map_or(there.facts.unpushed == Some(true), |out| !out.is_empty())
            };
            if there.facts.uncommitted > 0 {
                out.push(format!("{at} 里没提交的改动"));
            }
            if there.facts.head.as_ref().is_some_and(only_there) {
                out.push(format!("{at} 里没推送的提交"));
            }
        }
        seen.push(at);
    }
    out
}

/// 不带这个文件的话，列表里怎么写。`new`：HEAD 里没有它。
fn refuse(top: &Path, path: &str, new: bool) -> Option<String> {
    if secret(path.rsplit('/').next().unwrap_or(path)) {
        return Some(format!("{path}（像密钥）"));
    }
    let size = std::fs::symlink_metadata(top.join(path)).map_or(0, |m| m.len());
    (new && size > MAX_NEW_FILE).then(|| format!("{path}（{} MB）", size / MB))
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn list(git: &Git, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let out = git.run(args, b"", MAX_LIST)?;
    if out.cut {
        return Err(GitError::Failed("改动的文件太多".to_owned()));
    }
    Ok(out.bytes)
}

/// `(仓库目录, 快照的提交, 它下面那个提交)`；没有要带的是 `None`。最上面不是我们做的提交时没有第三项。
type Made = (PathBuf, String, Option<String>);

fn snap(
    carry: &Carry,
    e: &Errand,
    git: &Git,
    seen: &Seen,
    left_out: &mut Vec<String>,
) -> Result<Option<Made>, GitError> {
    let Some(head) = seen.facts.head.as_deref() else {
        return Ok(None);
    };
    let places = git.line(&["rev-parse", "--show-toplevel", "--absolute-git-dir"])?;
    let (top, git_dir) = places.split_once('\n').unwrap_or((&places, ""));
    let (top, git_dir) = (PathBuf::from(top.trim()), PathBuf::from(git_dir.trim()));

    let broken = |e: std::io::Error| GitError::Failed(e.to_string());
    let index = carry.out().join("index");
    private_dir(&carry.out()).map_err(broken)?;
    let _ = std::fs::remove_file(index.with_extension("lock"));
    match std::fs::copy(git_dir.join("index"), &index) {
        // 抄来的索引要保留修改时间（Windows 与 macOS 的 copy 都会）：git 靠它认出与暂存在同一秒里又改过的文件。
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let _ = std::fs::remove_file(&index);
        }
        copied => drop(copied.map_err(broken)?),
    }
    let git = git.at(&top).env("GIT_INDEX_FILE", index.as_os_str());
    let quiet = ["-c", "core.safecrlf=false"];

    // 已经跟踪的，照工作树更新（合并到一半的，连同冲突标记）。
    git.line(&[&quiet[..], &["add", "-u"]].concat())?;
    // 没跟踪的，挑一遍再加：过大的不先读一遍。
    let mut add = Vec::new();
    let others = list(&git, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for raw in others.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let path = lossy(raw);
        match path.ends_with('/') {
            _ if litter(&path) => {}
            true => left_out.push(format!("{path}（另一个仓库）")),
            false => match refuse(&top, &path, true) {
                Some(line) => left_out.push(line),
                None => {
                    add.extend(raw);
                    add.push(0);
                }
            },
        }
    }
    if !add.is_empty() {
        let args = ["update-index", "--add", "--replace", "-z", "--stdin"];
        git.run(&[&quiet[..], &args].concat(), &add, MAX_LIST)?;
    }

    // 与 HEAD 比：用户自己暂存过的密钥、大文件，换回 HEAD 里的样子（新的就是没有）。
    let raw = [
        "diff-index",
        "--cached",
        "--raw",
        "-z",
        "--no-renames",
        "--no-abbrev",
        "HEAD",
    ];
    let diff = list(&git, &raw)?;
    let mut fields = diff.split(|b| *b == 0);
    let (mut back, mut kept) = (Vec::new(), 0);
    while let (Some(meta), Some(raw)) = (fields.next(), fields.next()) {
        // `:旧模式 新模式 旧对象 新对象 状态`
        let meta = lossy(meta);
        let meta: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [mode, _, object, _, state] = meta[..] else {
            continue;
        };
        let path = lossy(raw);
        let line = match state {
            "D" => None,
            _ => refuse(&top, &path, state == "A"),
        };
        if line.is_some() || litter(&path) {
            left_out.extend(line);
            back.extend(format!("{mode} {object}\t").as_bytes());
            back.extend(raw);
            back.push(0);
        } else {
            kept += 1;
        }
    }
    if !back.is_empty() {
        git.run(&["update-index", "-z", "--index-info"], &back, MAX_LIST)?;
    }
    // `1 XY S<c><m><u> …`：子模块里有新提交或改动。
    left_out.extend(
        changed(&seen.status)
            .filter(|l| l.starts_with("1 ") && l.split(' ').nth(2).is_some_and(|s| s != "N..."))
            .filter_map(|l| l.splitn(9, ' ').last())
            .map(|path| format!("{path}（子模块里的改动）")),
    );

    let (tip, base) = match kept {
        // 带着代码来的，交回去就一定有一份：这里撤掉了、提交了、推送了，那台的工作树里还留着它当初交过来的，得有一份回音，它才知道
        // 该收起来。别的任务没有没提交的改动时，那台取不到的提交自己就是一份；没有这样的提交就不用带。
        0 if !seen.owed && !seen.away => return Ok(None),
        0 if !seen.owed => (head.to_owned(), None),
        _ => {
            let tip = wrapped(&git, head, seen.after.as_deref())?;
            (tip, Some(head.to_owned()))
        }
    };
    let update = ["-c", "core.logAllRefUpdates=false", "update-ref"];
    git.line(&[&update[..], &[&reference(&e.key), &tip]].concat())?;

    let lfs = ["ls-files", "-z", "--", ":(attr:filter=lfs)"];
    if std::fs::read_to_string(top.join(".gitattributes")).is_ok_and(|t| t.contains("filter=lfs"))
        && list(&git, &lfs).is_ok_and(|files| !files.is_empty())
    {
        left_out.push("LFS 文件的内容（只带了指针）".to_owned());
    }
    let doing = [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ];
    if doing.iter().any(|f| git_dir.join(f).exists()) {
        left_out.push("没做完的合并或变基（只带了文件现在的内容）".to_owned());
    }
    Ok(Some((top, tip, base)))
}

/// 把临时索引写成一个提交，接在 HEAD 后面。
///
/// 同样的内容得到同一个提交：时间取 HEAD 的，说明里不提是哪个任务，几个任务一起交时，那台认得出是同一份。`after` 是这里最近取过
/// 的那一份，写进说明里：来回几趟，改了又改回去，也不会与以前的哪一份相同，被当成取过了。
fn wrapped(git: &Git, head: &str, after: Option<&str>) -> Result<String, GitError> {
    let tree = git.line(&["write-tree"])?;
    let at = git.line(&["rev-list", "--max-count=1", "--timestamp", head])?;
    let at = format!("@{} +0000", at.split(' ').next().unwrap_or("0"));
    let mut message = "ATM 交接快照：没提交的改动".to_owned();
    if let Some(after) = after {
        message += &format!("\n\n接在 {after} 之后");
    }
    git.clone()
        .env("GIT_AUTHOR_NAME", "ATM")
        .env("GIT_AUTHOR_EMAIL", "atm@localhost")
        .env("GIT_AUTHOR_DATE", &at)
        .env("GIT_COMMITTER_NAME", "ATM")
        .env("GIT_COMMITTER_EMAIL", "atm@localhost")
        .env("GIT_COMMITTER_DATE", &at)
        .line(&["commit-tree", "-m", &message, "-p", head, &tree])
}

/// 那台去取的远端：名字与地址；地址里的用户名与口令去掉。没有远端、或它在这台自己的盘上那台够不到，是 `None`。
fn remote(git: &Git) -> Result<Option<Remote>, GitError> {
    let names = git.line(&["remote"])?;
    let Some(name) = names
        .lines()
        .find(|n| *n == "origin")
        .or(names.lines().next())
        .map(str::to_owned)
    else {
        return Ok(None);
    };
    let Ok(url) = git.line(&["config", "--get", &format!("remote.{name}.url")]) else {
        return Ok(None);
    };
    // `C:\…`、`../x`、`//主机/共享` 都不是地址；`git@host:path` 是。
    let far = |(scheme, _): (&str, &str)| scheme.len() > 1 && !scheme.contains(['/', '\\']);
    if url.starts_with("file:") || !url.split_once(':').is_some_and(far) {
        return Ok(None);
    }
    let url = match url.split_once("://") {
        Some((scheme @ ("http" | "https"), rest)) => {
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
            format!("{scheme}://{host}/{path}")
        }
        _ => url,
    };
    Ok(Some(Remote { name, url }))
}

/// 打成代码包，放进待传。
fn wrap(
    carry: &Carry,
    e: &Errand,
    git: &Git,
    top: &Path,
    (tip, base): (String, Option<String>),
    remote: Option<Remote>,
) -> Result<Parcel, String> {
    let tip_ref = reference(&e.key);
    let pushed = remote.as_ref().map(|r| format!("--remotes={}", r.name));
    let mut args = vec!["bundle", "create", "-", &tip_ref];
    args.extend(pushed.iter().flat_map(|p| ["--not", p]));
    let made = git
        .at(top)
        .run(&args, b"", MAX_BUNDLE)
        .map_err(why)
        .and_then(|out| match out.cut {
            true => Err(format!("超过 {} MB", MAX_BUNDLE as u64 / MB)),
            false => Ok(out.bytes),
        });
    let bundle = made.as_deref().unwrap_or_default();
    let digest = sha256_hex(bundle);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let parcel = Parcel {
        project: e.project.clone(),
        task: e.task.clone(),
        key: e.key.clone(),
        rev: format!("{ms:012x}-{}", &digest[..12]),
        tip,
        base,
        repo: top
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        needs_remote: bundle_head(bundle).is_some_and(|(needs, _)| needs),
        remote,
        size: bundle.len() as u64,
        sha256: digest,
    };
    // 没打成的也记一笔：ref 留着给人手工带，任务结束后照样清掉。
    let kept = carry.put_out(
        &Outgoing {
            parcel: parcel.clone(),
            to: e.to,
            dir: top.display().to_string(),
            sent: made.is_err(),
        },
        bundle,
    );
    made?;
    kept.map_err(|e| format!("写不进数据目录：{e}"))?;
    Ok(parcel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_look_like_secrets() {
        for name in [
            ".env",
            ".env.local",
            ".envrc",
            "server.pem",
            "Server.KEY",
            "id_rsa",
            "id_ed25519.bak",
            "a.pfx",
            "AuthKey_X.p8",
            "credentials",
            "credentials.json",
            "secrets.yaml",
            "secrets.local.json",
            "token.dev.json",
            "token",
            "token.txt",
            "local.token",
            ".npmrc",
        ] {
            assert!(secret(name), "{name}");
        }
        for name in [
            ".env.example",
            "environment.ts",
            "id_rsa.pub",
            "credentials.rs",
            "token.ts",
            "token.test.ts",
            "tokens.css",
            "tokenizer.json",
            "keyboard.md",
            "key",
        ] {
            assert!(!secret(name), "{name}");
        }
    }
}
