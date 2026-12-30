//! 半成品代码随任务过去（ADR-021 第 4 节）。
//!
//! 任务交给别的电脑时，把那台拿不到的部分（没提交的改动、没推送的提交）做成一个快照，打成 `git bundle`（[`snapshot`]），
//! 放进 `<数据目录>/sync/handoff/out`，由 `atm_sync::desk_code` 经加密通道送过去。收到的放在 `in`，不碰任何仓库：
//! brief 与开工的回执给出一条命令，由 Agent 在自己的仓库里取。
//!
//! 哪一份算数，只看任务（连同它上面的父任务：子任务是跟着走的）最近一次 `work.assigned` 事件的 `snapshot` 点了谁：点了名的
//! 才传、才算待上传，那台也只给它的命令。
//! 文件先于写事务落盘，所以事务没成、是重放、或在两步之间断电，剩下的只是一份没人点名的文件，之后清掉；点了名的则
//! 一定已经在盘上。

mod snapshot;

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use atm_domain::capability::{self, Capability};
use atm_domain::error::DomainError;
use atm_domain::keys::KeyClass;
use atm_domain::principal::Principal;
use atm_domain::time::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::git::Git;
use crate::project::{db, dom_read_error};
use crate::sites::{HERE_SQL, OURS_SQL, Sites};
use crate::work::GitFacts;
use crate::write::Service;

/// 代码包的上限；再大就不送，说清怎么手工带。
pub const MAX_BUNDLE: usize = 24 * 1024 * 1024;
/// 任务没结束也只留这么久。
const KEEP_MS: i64 = 14 * 24 * 60 * 60 * 1000;
/// 认一个目录是不是这个项目的仓库，最多这么久。
const LOOK: Duration = Duration::from_secs(3);
/// 没人点名的等这么久再清：点它名的那个写事务可能还没提交。
const UNNAMED_MS: i64 = 10 * 60 * 1000;

/// 快照的 ref。
fn reference(key: &str) -> String {
    format!("refs/atm/handoff/{}", safe(key))
}

/// 用在文件名、ref 与分支名里的写法：任务键里只有 `~` 要换掉；另一台来的更不能带路径。
fn safe(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '_' | '-' => c,
            _ => '-',
        })
        .collect()
}

/// 仓库目录的名字，那台照着建：只留文字、数字与几个安全的符号。
fn folder(name: &str) -> String {
    let kept: String = name
        .chars()
        .map(|c| match c {
            '_' | '-' | '.' | ' ' => c,
            c if c.is_alphanumeric() => c,
            _ => '-',
        })
        .collect();
    match kept.trim_matches(['-', '.', ' ']) {
        "" => "code".to_owned(),
        kept => kept.to_owned(),
    }
}

/// 代码随任务过去的情况：写进交接说明与回执。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Carried {
    /// 快照的提交号；没有要带的、没带成是 `None`。
    pub tip: Option<String>,
    /// 代码包有多大。
    pub size: u64,
    /// 没带上的文件，各带原因。
    pub left_out: Vec<String>,
    /// 没带成：`(原因, 手工带过去的办法)`。
    pub failed: Option<(String, String)>,
}

/// 一份快照的说明，与代码包一起传。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parcel {
    pub project: String,
    /// 任务的 ID（任务键会随项目代码改）。
    pub task: String,
    pub key: String,
    /// 先后与内容（`atm_sync_protocol::desk::keys::is_code_rev`）。
    pub rev: String,
    pub tip: String,
    /// 最上面的提交是没提交的改动时，它下面的那个。
    pub base: Option<String>,
    /// 仓库目录叫什么：那台还没有仓库时照着建。
    pub repo: String,
    /// 那台也够得到的远端；没有就是把全部历史都装进了包里。
    pub remote: Option<Remote>,
    /// 包里不含已经推送的提交：要先从远端取。
    pub needs_remote: bool,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

impl Parcel {
    fn at_ms(&self) -> i64 {
        self.rev
            .get(..12)
            .and_then(|at| i64::from_str_radix(at, 16).ok())
            .unwrap_or(0)
    }
}

/// 这台送出去的一份。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outgoing {
    #[serde(flatten)]
    pub parcel: Parcel,
    pub to: u16,
    /// 从哪个目录做的：清的时候删掉那个仓库里的 ref。
    pub dir: String,
    /// 送到了，或者太大没送（留着只为清掉 ref）。
    pub sent: bool,
    /// 没带上的文件：交回来时收拾工作树，不能把它们一起收走。
    #[serde(default)]
    pub left: Vec<String>,
}

/// `<数据目录>/sync/handoff` 里的文件。每份两个：`<名字>.json` 是说明，后写，它在就是齐了；`<名字>.bundle` 是代码包。
pub struct Carry {
    home: PathBuf,
}

/// 目录里的全部说明。有一份暂时读不出来（比如正被安全软件扫着）就是错误，不能当作没有：没有意味着中继上的也可以删。
fn read_all<T: DeserializeOwned>(dir: &Path) -> io::Result<Vec<T>> {
    let gone = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    let entries = match std::fs::read_dir(dir) {
        Err(e) if gone(&e) => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        match std::fs::read(&path) {
            Ok(text) => out.extend(serde_json::from_slice(&text).ok()),
            // 刚被别的线程清掉。
            Err(e) if gone(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// 整份替换；macOS 上只有本人能读（目录与文件都是）。
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    atm_store::publication::write_atomic(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn private_dir(dir: &Path) -> io::Result<()> {
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        make.mode(0o700);
    }
    make.create(dir)
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn is_hex(s: &str) -> bool {
    (40..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 代码包开头那几行：`(要先有的提交, [(提交, ref)])`。不是 bundle 是 `None`。
fn bundle_head(bytes: &[u8]) -> Option<(bool, Vec<(String, String)>)> {
    let end = bytes.windows(2).position(|w| w == b"\n\n")?;
    let head = std::str::from_utf8(&bytes[..end]).ok()?;
    let mut lines = head.lines();
    if !matches!(lines.next()?, "# v2 git bundle" | "# v3 git bundle") {
        return None;
    }
    let (mut needs, mut refs) = (false, Vec::new());
    for line in lines.filter(|l| !l.starts_with('@')) {
        if line.starts_with('-') {
            needs = true;
        } else if let Some((sha, name)) = line.split_once(' ') {
            refs.push((sha.to_owned(), name.to_owned()));
        }
    }
    Some((needs, refs))
}

impl Carry {
    fn at(db: &Path) -> Carry {
        let data = db.parent().unwrap_or(Path::new(""));
        Carry {
            home: data.join("sync").join("handoff"),
        }
    }

    fn out(&self) -> PathBuf {
        self.home.join("out")
    }

    fn inbox(&self) -> PathBuf {
        self.home.join("in")
    }

    fn out_stem(&self, p: &Parcel) -> PathBuf {
        self.out().join(format!("{}-{}", safe(&p.key), p.rev))
    }

    /// 这台送出去的，还没清掉的都在。
    pub fn outgoing(&self) -> io::Result<Vec<Outgoing>> {
        read_all(&self.out())
    }

    fn put_out(&self, o: &Outgoing, bundle: &[u8]) -> io::Result<()> {
        let stem = self.out_stem(&o.parcel);
        if !o.sent {
            write(&stem.with_extension("bundle"), bundle)?;
        }
        write(&stem.with_extension("json"), &serde_json::to_vec(o)?)
    }

    /// 要传的全部内容：一行说明，接着代码包。盘上的包不见了、变了是 `None`。
    pub fn blob(&self, o: &Outgoing) -> Option<Vec<u8>> {
        let bundle = std::fs::read(self.out_stem(&o.parcel).with_extension("bundle")).ok()?;
        if sha256_hex(&bundle) != o.parcel.sha256 {
            return None;
        }
        let mut blob = serde_json::to_vec(&o.parcel).ok()?;
        blob.push(b'\n');
        blob.extend(bundle);
        Some(blob)
    }

    /// 送到了：代码包用不着了，说明留到任务结束，好把仓库里的 ref 与中继上的一起清掉。
    pub fn mark_sent(&self, o: &Outgoing) -> io::Result<()> {
        let o = Outgoing {
            sent: true,
            ..o.clone()
        };
        self.put_out(&o, b"")?;
        remove(&self.out_stem(&o.parcel).with_extension("bundle"));
        Ok(())
    }

    /// 清掉一份送出去的，连同仓库里还指着它的 ref；同样的内容又交过一次时，ref 归后来的那一份。
    fn forget(&self, o: &Outgoing) {
        let same = |x: &Outgoing| {
            x.parcel.rev != o.parcel.rev
                && (&x.parcel.task, &x.parcel.tip, &x.dir)
                    == (&o.parcel.task, &o.parcel.tip, &o.dir)
        };
        if self.outgoing().is_ok_and(|all| !all.iter().any(same)) {
            let git = crate::git::Git::new(Path::new(&o.dir), std::time::Duration::from_secs(5));
            let _ = git.line(&["update-ref", "-d", &reference(&o.parcel.key), &o.parcel.tip]);
        }
        let stem = self.out_stem(&o.parcel);
        remove(&stem.with_extension("json"));
        remove(&stem.with_extension("bundle"));
    }

    /// 从开头一段读出说明与全部内容的长度；说明还没收全、读不懂、大小不对是 `None`。
    pub fn peek(first: &[u8]) -> Option<(Parcel, usize)> {
        let line = first.split(|b| *b == b'\n').next()?;
        if line.len() == first.len() {
            return None;
        }
        let p: Parcel = serde_json::from_slice(line).ok()?;
        let size = usize::try_from(p.size).ok().filter(|n| *n <= MAX_BUNDLE)?;
        Some((p, line.len() + 1 + size))
    }

    /// 收下另一台送来的一份，换掉同一个任务上一次的。内容对不上是 `false`，什么都不留。
    pub fn receive(&self, blob: &[u8]) -> io::Result<bool> {
        let Some((p, len)) = Self::peek(blob).filter(|(_, len)| *len == blob.len()) else {
            return Ok(false);
        };
        let bundle = &blob[len - p.size as usize..];
        let listed = bundle_head(bundle)
            .is_some_and(|(_, refs)| refs.contains(&(p.tip.clone(), reference(&p.key))));
        let sound = is_hex(&p.tip) && p.base.as_deref().is_none_or(is_hex);
        if !listed || !sound || sha256_hex(bundle) != p.sha256 {
            return Ok(false);
        }
        let stem = self.in_stem(&p);
        // 说明先撤下：换到一半断电时，不会拿旧的说明配新的包。
        remove(&stem.with_extension("json"));
        write(&stem.with_extension("bundle"), bundle)?;
        write(&stem.with_extension("json"), &serde_json::to_vec(&p)?)?;
        Ok(true)
    }

    fn in_stem(&self, p: &Parcel) -> PathBuf {
        self.inbox().join(safe(&p.key))
    }

    /// 收到的，还没清掉的都在。
    pub fn received(&self) -> io::Result<Vec<Parcel>> {
        read_all(&self.inbox())
    }

    /// 收到的这一份怎么取。取之前工作树要干净：还有没提交的改动时直接切换，撞上的会被 git 拒绝，没撞上的（那台已经改了名、
    /// 删掉的）就悄悄留下来，混进取来的代码里。
    fn command(&self, p: &Parcel, repo: &Repo) -> String {
        let take = command(p, &self.in_stem(p).with_extension("bundle"), repo);
        // 这台交出去过的没提交的改动，还在工作树里。
        let mine = self.outgoing().unwrap_or_default().into_iter();
        let mine = mine.filter(|o| o.parcel.project == p.project && o.parcel.base.is_some());
        // 同一个项目可能从几个工作区交出去过：先看从这一个交的。
        let top = Git::new(repo.dir(), LOOK).line(&["rev-parse", "--show-toplevel"]);
        let top = top.ok().map(PathBuf::from);
        let from = |o: &Outgoing| {
            let here = top.as_deref() == Some(Path::new(&o.dir));
            (here, o.parcel.rev.clone())
        };
        let left = mine.max_by_key(from).map(|o| o.left);
        match dirty(repo, left.as_deref()) {
            true => format!("{}。再取：{take}", put_away(repo, left.as_deref())),
            false => take,
        }
    }
}

fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// PowerShell 把弯引号也当引号。
const QUOTES: &str = "'‘’‚‛“”„";

/// 在 PowerShell（含 5.1）、zsh、bash 里都是同一个意思的引号。
fn quote(s: &str) -> String {
    let q = if s.contains(['$', '`', '"', '\\', '!']) {
        '\''
    } else {
        '"'
    };
    format!("{q}{s}{q}")
}

/// 这台上放这个项目代码的仓库：会话就开在里面，或者是登记过的（会话开在别处）。
enum Repo {
    Here(PathBuf),
    At(PathBuf),
}

impl Repo {
    fn dir(&self) -> &Path {
        let (Repo::Here(dir) | Repo::At(dir)) = self;
        dir
    }
}

/// 命令里的路径。git 在 Windows 上也认正斜杠，而反斜杠在 bash 里会被吃掉。
fn path(dir: &Path) -> String {
    quote(&dir.display().to_string().replace('\\', "/"))
}

/// 命令里的 git，写明在哪个仓库。
fn git_in(repo: &Repo) -> String {
    match repo {
        Repo::Here(_) => "git".to_owned(),
        Repo::At(dir) => format!("git -C {}", path(dir)),
    }
}

/// 快照在这个仓库里取过了。只看仓库里的样子，不看任务开没开工、写没写进度：开工的先后、一次开几个，都说明不了代码取没取。
///
/// 切换过去的那一刻，HEAD 到过快照，记在 reflog 里；被拒了就没有，得再跑一遍。之后分支删了、合并了、改名了都不影响。各个工作区的
/// reflog 是分开的，在别的工作区里取的看分支：它离开了快照，或者正在哪个工作区里开着。
fn taken(repo: &Repo, tip: &str) -> bool {
    let git = Git::new(repo.dir(), LOOK);
    let short: String = tip.chars().take(7).collect();
    let branch = format!("refs/heads/handoff/*-{short}");
    let any = |args: &[&str], is: &dyn Fn(&str) -> bool| {
        git.line(args).is_ok_and(|out| out.lines().any(is))
    };
    any(&["reflog", "show", "--format=%H", "HEAD"], &|at| at == tip)
        || any(
            &[
                "for-each-ref",
                "--format=%(objectname)%(worktreepath)",
                &branch,
            ],
            &|at| at != tip,
        )
}

/// 这台上找不到这个项目的仓库：不替 Agent 猜该建在哪、已有的同名目录是不是它，请它准备好，再在里面 `atm_begin`。那一次把目录
/// 登记下来，以后都认得。带上原来的会话：已经开了工的，任务还在它名下。
fn no_repo(p: &Parcel, code: &str, session: Option<&str>) -> String {
    // 地址是那台来的：引号圈不住的、会被当成选项的，不写进命令。
    let plain = |url: &&str| {
        !url.starts_with('-') && !url.contains(|c: char| c.is_control() || QUOTES.contains(c))
    };
    let url = p.remote.as_ref().map(|r| r.url.as_str()).filter(plain);
    let make = match url {
        Some(url) => format!("git clone {}", quote(url)),
        None => format!(
            "新建一个空目录（那台上叫 {}），在里面 git init",
            quote(&folder(&p.repo))
        ),
    };
    let session = session.map_or_else(String::new, |s| format!(", session:\"{s}\""));
    format!(
        "代码已经到这台了，可这台上找不到这个项目的仓库：有就用现成的，没有就 {make}；再 atm_begin(cwd:\"<仓库目录>\", project:\"{code}\"{session}, allow_project_create:true)，开工时写过 agent_id、role 的照写，回执里就有取代码的命令"
    )
}

/// 工作树里有没提交的改动。这台交出去过的（`left` 是当初没带走、留在原地的），没跟踪的文件也算；没交出去过的只看跟踪着的，
/// 别的是这台自己的。查不出来时，交出去过的当作有：收一次空的不碍事，漏掉的会悄悄留下。
fn dirty(repo: &Repo, left: Option<&[String]>) -> bool {
    let untracked = match left {
        Some(_) => "--untracked-files=all",
        None => "--untracked-files=no",
    };
    // 子模块里的收不走，不算。
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--ignore-submodules=all",
        untracked,
    ];
    let left = left.unwrap_or_default();
    // `XY 路径`
    let kept = |line: &str| {
        line.get(3..)
            .is_none_or(|path| left.iter().any(|l| l == path))
    };
    match Git::new(repo.dir(), LOOK).run(&args, b"", 1 << 20) {
        Ok(out) => !out.text().split('\0').all(kept),
        Err(_) => untracked == "--untracked-files=all",
    }
}

/// 取之前怎么把没提交的改动收起来。没带走的文件（`.env` 之类）不收：收了程序就跑不起来。名字在哪种 shell 里拼不进命令、或太多
/// 时，只说要留下哪些。
fn put_away(repo: &Repo, left: Option<&[String]>) -> String {
    let git = git_in(repo);
    let Some(left) = left else {
        return format!("那个仓库里还有没提交的改动，先提交，或 {git} stash");
    };
    // 外面是双引号：单引号在里面是普通字符，弯的双引号 PowerShell 也认。
    let plain = |p: &String| !p.contains(|c: char| c.is_control() || "\"“”„`$\\".contains(c));
    let how = if left.len() > 20 || !left.iter().all(plain) {
        format!(
            "stash 起来（当初没带走的留在原地：{}）",
            crate::work::reply::clip(&left.join("、"), 1000)
        )
    } else {
        let mut stash = format!("{git} stash push -u");
        if !left.is_empty() {
            stash += " -- \":/\"";
        }
        for path in left {
            stash += &format!(" \":(top,exclude,literal){path}\"");
        }
        stash
    };
    format!(
        "当初从这里交出去的改动还在，那台的代码里已经有，先收起来：{how}；别提交它们，交出去之后又在这里改的，取完从这个 stash 里按文件拿回来"
    )
}

/// 一条命令把代码取成与那台一样的状态：一个新分支，没提交的改动仍然没提交（都已暂存）。
///
/// 几步之间用 `;`：Windows 自带的 PowerShell 5.1 不认 `&&`。所以每一步都写成「前一步没成就什么也做不了」：不用 `cd`，仓库
/// 都写明，免得它没成时后面的落在别的仓库里；分支由取的那一步建；最后一步只在 HEAD 就是快照时才退回去。切换没成时分支还停
/// 在快照上，内容都在，以后只切换过去、或整条再跑都行。取的时候不让 git 顺手在后台整理仓库：它删掉空的对象目录，紧接着的
/// 命令正要往里写就会失败（macOS 上 170 次里有一次）。被忽略的文件（多半是这台自己的配置）git 默认直接盖掉，这里不许。
fn command(p: &Parcel, bundle: &Path, repo: &Repo) -> String {
    let short = |sha: &str, n: usize| sha.chars().take(n).collect::<String>();
    let branch = format!("handoff/{}-{}", safe(&p.key), short(&p.tip, 7));
    let git = git_in(repo);
    let mut steps = Vec::new();
    if p.needs_remote {
        // 远端在这台上不一定叫同一个名字。
        steps.push(format!("{git} fetch --all --no-auto-gc"));
    }
    steps.push(format!(
        "{git} fetch --no-auto-gc {} {}:refs/heads/{branch}",
        path(bundle),
        reference(&p.key)
    ));
    steps.push(format!("{git} switch --no-overwrite-ignore {branch}"));
    if let Some(base) = &p.base {
        steps.push(format!(
            "{git} update-ref HEAD {} {}",
            short(base, 12),
            short(&p.tip, 12)
        ));
    }
    steps.join("; ")
}

/// 任务最近一次指定电脑时点名的快照；跟着父任务走的，看父任务那一次。
struct Named {
    /// 当时交的是哪个任务。
    task: String,
    tip: String,
    /// 从哪台来；在这台上指定的是 `None`。
    from: Option<u16>,
}

fn named(c: &Connection, project: &str, task: &str) -> rusqlite::Result<Option<Named>> {
    let row = c
        .prepare_cached(
            "WITH RECURSIVE line(id) AS (
               VALUES (?2)
               UNION
               SELECT w.parent_id FROM line JOIN work_items w ON w.project_id = ?1 AND w.id = line.id
                WHERE w.parent_id IS NOT NULL
             )
             SELECT e.aggregate_id, json_extract(e.payload_json, '$.snapshot'),
                    NULLIF(json_extract(e.payload_json, '$.site'), (SELECT site FROM sync_space))
             FROM events e
             WHERE e.project_id = ?1 AND e.type = 'work.assigned' AND e.aggregate_id IN (SELECT id FROM line)
             ORDER BY e.seq DESC LIMIT 1",
        )?
        .query_row([project, task], |r| {
            let tip: Option<String> = r.get(1)?;
            Ok(tip.map(|tip| {
                Ok(Named {
                    task: r.get(0)?,
                    tip,
                    from: r.get(2)?,
                })
            }))
        })
        .optional()?;
    row.flatten().transpose()
}

/// 归这台电脑的任务，另一台带过来的代码怎么取；没带代码、已经取过（[`taken`]）是 `None`。
pub(crate) fn to_take(
    c: &Connection,
    project: &str,
    task: &str,
    session: Option<&str>,
) -> rusqlite::Result<Option<String>> {
    let here: bool = c
        .prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM work_items w WHERE w.project_id = ?1 AND w.id = ?2 AND {HERE_SQL})"
        ))?
        .query_row([project, task], |r| r.get(0))?;
    if !here {
        return Ok(None);
    }
    let Some(n) = named(c, project, task)?.filter(|n| n.from.is_some()) else {
        return Ok(None);
    };
    let repo = places(c, project, session, None, None)?.repo();
    if repo.as_ref().is_some_and(|repo| taken(repo, &n.tip)) {
        return Ok(None);
    }
    let carry = Carry::at(Path::new(c.path().unwrap_or_default()));
    let mut received = carry.received().unwrap_or_default().into_iter();
    let Some(p) = received.find(|p| {
        (p.project == project && p.task == n.task && p.tip == n.tip)
            && carry.in_stem(p).with_extension("bundle").exists()
    }) else {
        return Ok(Some(
            "代码还没到这台：过一会儿再调一次 atm_brief；一直没有就是那台关着、没传完，或者放过 14 天已经清掉了，要那台重新交一次"
                .to_owned(),
        ));
    };
    let Some(repo) = repo else {
        let code: String =
            c.query_row("SELECT code FROM projects WHERE id = ?1", [project], |r| {
                r.get(0)
            })?;
        return Ok(Some(no_repo(&p, &code, session)));
    };
    Ok(Some(carry.command(&p, &repo)))
}

/// 要交出去的任务，以及到哪些目录里找它的代码：第一个在仓库里的算。
struct Errand {
    places: Vec<PathBuf>,
    project: String,
    task: String,
    key: String,
    to: u16,
    /// 这台有过它的代码：登记过仓库，或者收到过另一台带来的。同步来、还没登记过仓库、会话又开在哪个仓库里的也算：
    /// 说不准那是不是它的仓库，要说一声。
    had_code: bool,
    /// 另一台带来过的快照，这个项目的都在。
    came: Vec<String>,
    /// 其中这个任务最近一次带来的，里面有没提交的改动：那台的工作树里还留着它们。
    owed: Option<String>,
}

/// 这个项目的代码可能在哪些目录里，第一个在仓库里的算。交出去、取回来、收工时看状态，都问这里。
struct Places {
    dirs: Vec<PathBuf>,
    /// 头一个是调用方自己的会话。
    own: bool,
    /// 有会话开在别的仓库里。
    elsewhere: bool,
}

impl Places {
    fn repo(self) -> Option<Repo> {
        let mut dirs = self.dirs.into_iter().enumerate();
        let (i, dir) = dirs.find(|(_, dir)| in_repo(dir))?;
        Some(match i == 0 && self.own {
            true => Repo::Here(dir),
            false => Repo::At(dir),
        })
    }
}

fn in_repo(dir: &Path) -> bool {
    Git::new(dir, LOOK)
        .line(&["rev-parse", "--git-dir"])
        .is_ok()
}

/// 依次是：调用方自己的会话、领着任务的会话、最后写过进度的会话（只认这台电脑的），再是项目登记过的目录里现在有仓库的。
fn places(
    c: &Connection,
    project: &str,
    session: Option<&str>,
    holder: Option<&str>,
    task: Option<&str>,
) -> rusqlite::Result<Places> {
    let known = crate::project::known(c, project)?;
    // 目录、当时在哪个仓库、是不是调用方自己的、那个仓库是不是别的项目的。
    let sessions: Vec<(String, Option<String>, bool, bool)> = c
        .prepare_cached(
            "WITH who(rank, id) AS (
               VALUES (0, ?2), (1, ?3), (2, (SELECT session_id FROM progress_updates
                                              WHERE project_id = ?1 AND work_item_id = ?4 AND session_id IS NOT NULL
                                              ORDER BY created_at DESC, id DESC LIMIT 1))
             )
             SELECT s.cwd, s.git_common_dir, who.rank = 0,
                    EXISTS (SELECT 1 FROM project_paths WHERE project_id <> ?1 AND git_common_dir = s.git_common_dir)
             FROM who JOIN agent_sessions s ON s.project_id = ?1 AND s.id = who.id
              WHERE s.origin_site IS NULL AND s.cwd IS NOT NULL
             ORDER BY who.rank",
        )?
        .query_map(params![project, session, holder, task], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let settled = is_synced(c, project)?
        || known
            .iter()
            .any(|k| k.git_common_dir.is_some() || k.has_repo());
    // 会话开在别的仓库里、只是带着 `project` 来看的，不算。算的是：就在登记过的仓库或目录里；这台自己建的项目，从没登记
    // 过仓库，眼前这个又不是别的项目的。
    let ours = |cwd: &str, repo: &Option<String>, theirs: bool| {
        known
            .iter()
            .any(|k| repo.is_some() && k.git_common_dir == *repo)
            || !theirs && (!settled || known.iter().any(|k| k.holds(cwd)))
    };
    let mut out = Places {
        dirs: Vec::new(),
        own: false,
        elsewhere: false,
    };
    for (cwd, repo, own, theirs) in &sessions {
        if ours(cwd, repo, *theirs) {
            out.own |= *own;
            out.dirs.push(PathBuf::from(cwd));
        } else {
            // 开工以后才 `git init` 的，会话上还没有记。
            out.elsewhere |= repo.is_some() || in_repo(Path::new(cwd));
        }
    }
    let registered = known.iter().filter(|k| k.has_repo());
    out.dirs.extend(registered.map(|k| PathBuf::from(&k.dir)));
    Ok(out)
}

/// 项目是从另一台同步来的。
fn is_synced(c: &Connection, project: &str) -> rusqlite::Result<bool> {
    c.prepare_cached(&format!(
        "SELECT EXISTS (SELECT 1 FROM projects p WHERE p.id = ?1 AND {})",
        crate::project::SYNCED_SQL
    ))?
    .query_row([project], |r| r.get(0))
}

/// 交给别的电脑时才有。
fn errand(
    c: &rusqlite::Transaction<'_>,
    project: &str,
    task_key: &str,
    to: &str,
    session: Option<&str>,
) -> Result<Option<Errand>, DomainError> {
    let Some(sites) = Sites::load(c).map_err(db)? else {
        return Ok(None);
    };
    // 名字写错由写入那一步报。
    let Some(to) = sites.resolve(to).ok().flatten().filter(|s| *s != sites.me) else {
        return Ok(None);
    };
    if crate::sites::local_only(c, project).map_err(db)? {
        return Ok(None);
    }
    let keys = crate::keyring::load(c, project)?;
    let intent = crate::keyring::Intent::Read;
    let no = crate::keyring::resolve(c, &keys, project, KeyClass::Task, task_key, intent)?;
    let Some(no) = no else {
        return Ok(None);
    };
    let found: Option<(String, Option<String>)> = c
        .query_row(
            "SELECT id, claimed_by_session_id FROM work_items
              WHERE project_id = ?1 AND local_no = ?2 AND status NOT IN ('DONE', 'CANCELLED')",
            params![project, no],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db)?;
    let Some((task, holder)) = found else {
        return Ok(None);
    };
    let places = places(c, project, session, holder.as_deref(), Some(&task)).map_err(db)?;
    let came: Vec<String> = c
        .prepare_cached(&format!(
            "SELECT DISTINCT json_extract(e.payload_json, '$.snapshot') FROM events e
              WHERE e.project_id = ?1 AND e.type = 'work.assigned'
                AND json_extract(e.payload_json, '$.snapshot') IS NOT NULL AND NOT {OURS_SQL}"
        ))
        .and_then(|mut q| q.query_map([project], |r| r.get(0))?.collect())
        .map_err(db)?;
    let bound: bool = c
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM project_paths WHERE project_id = ?1 AND git_common_dir IS NOT NULL)",
            [project],
            |r| r.get(0),
        )
        .map_err(db)?;
    let had_code =
        bound || !came.is_empty() || places.elsewhere && is_synced(c, project).map_err(db)?;
    let last = named(c, project, &task).map_err(db)?;
    let received = Carry::at(Path::new(c.path().unwrap_or_default())).received();
    let owed = last.filter(|n| n.from.is_some()).and_then(|n| {
        let mut received = received.unwrap_or_default().into_iter();
        received
            .find(|p| p.project == project && p.task == n.task && p.tip == n.tip)
            .filter(|p| p.base.is_some())
            .map(|p| p.tip)
    });
    Ok(Some(Errand {
        had_code,
        came,
        owed,
        places: places.dirs,
        project: project.to_owned(),
        task,
        key: keys.task(no),
        to,
    }))
}

fn unreadable(e: io::Error) -> DomainError {
    crate::write::internal(format!("读不出随任务带的代码的说明：{e}"))
}

impl Service {
    pub fn carry(&self) -> Carry {
        Carry::at(self.store().path())
    }

    /// 交给别的电脑之前：现查代码状态，那台拿不到的部分做成快照、放进待传。总共不超过十秒左右；做不成也不挡住交接，
    /// 原因在返回的 [`GitFacts::code`] 里。不是交给别的电脑、从来没有过仓库的项目是 `None`。
    pub fn pack_code(
        &self,
        principal: &Principal,
        target: &crate::work::Target,
        task_key: &str,
        to: &str,
    ) -> Result<Option<GitFacts>, DomainError> {
        capability::require(principal, Capability::WorkPatch)?;
        let session = target.session.as_deref();
        let errand = self
            .store()
            .read(|tx| errand(tx, &target.project_id, task_key, to, session))
            .map_err(dom_read_error)?;
        Ok(errand.and_then(|e| snapshot::pack(&self.carry(), &e)))
    }

    /// 收工前看一眼这个项目的代码：与交出去时查的一样，只是不带走。没开同步、手上没有开过工的任务、项目只留在这台时不看。
    pub fn code_facts(
        &self,
        principal: &Principal,
        project: &str,
        session: &str,
    ) -> Result<Option<GitFacts>, DomainError> {
        capability::require(principal, Capability::SessionRead)?;
        let found = self
            .store()
            .read(|tx| {
                let half: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM sync_space WHERE state = 'ACTIVE') AND EXISTS (
                        SELECT 1 FROM work_items w WHERE w.project_id = ?1 AND w.claimed_by_session_id = ?2
                           AND w.status NOT IN ('CLAIMED', 'DONE', 'CANCELLED'))",
                    [project, session],
                    |r| r.get(0),
                )?;
                match half && !crate::sites::local_only(tx, project)? {
                    true => Ok(places(tx, project, Some(session), None, None)?.dirs),
                    false => Ok(Vec::new()),
                }
            })
            .map_err(crate::write::read_error)?;
        Ok(snapshot::facts(&found))
    }

    /// 开工之前问：这个任务带过来的代码怎么取（见 [`to_take`]）。
    pub fn code_to_take(
        &self,
        principal: &Principal,
        project: &str,
        task_key: &str,
        session: Option<&str>,
    ) -> Result<Option<String>, DomainError> {
        capability::require(principal, Capability::ProjectRead)?;
        self.store()
            .read(|tx| {
                let keys = crate::keyring::load(tx, project)?;
                let intent = crate::keyring::Intent::Read;
                let no =
                    crate::keyring::resolve(tx, &keys, project, KeyClass::Task, task_key, intent)?;
                let id: Option<String> = tx
                    .query_row(
                        "SELECT id FROM work_items WHERE project_id = ?1 AND local_no = ?2",
                        params![project, no],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db)?;
                match id {
                    Some(id) => to_take(tx, project, &id, session).map_err(db),
                    None => Ok(None),
                }
            })
            .map_err(dom_read_error)
    }

    /// 等着送过去的：点了名、还没送到。
    pub fn code_waiting(&self) -> Result<Vec<Outgoing>, DomainError> {
        let mut out = self.carry().outgoing().map_err(unreadable)?;
        out.retain(|o| !o.sent);
        // 新的在前：同样的内容交了两次（只改了说明）时，送后来的那一份。
        out.sort_by(|a, b| b.parcel.rev.cmp(&a.parcel.rev));
        if out.is_empty() {
            return Ok(out);
        }
        self.store()
            .read(|tx| {
                let mut waiting: Vec<Outgoing> = Vec::new();
                for o in out {
                    let p = &o.parcel;
                    // 交出去以后才发现与那台的项目撞了代码的：到不了，也不送。
                    let stays = crate::sites::local_only(tx, &p.project).map_err(db)?;
                    if stays || waiting.iter().any(|w| w.parcel.task == p.task) {
                        continue;
                    }
                    let named = named(tx, &p.project, &p.task).map_err(db)?;
                    if named.is_some_and(|n| {
                        n.from.is_none() && (n.task, n.tip) == (p.task.clone(), p.tip.clone())
                    }) {
                        waiting.push(o);
                    }
                }
                Ok(waiting)
            })
            .map_err(dom_read_error)
    }

    /// 清掉用不着的快照，收到的、送出去的都看（每小时一次的维护）：任务结束了、满 14 天、被更新的一份取代、没人点名。
    pub fn tidy_code(&self, principal: &Principal, at: Timestamp) -> Result<(), DomainError> {
        capability::require(principal, Capability::StoreMaintain)?;
        let carry = self.carry();
        let out = carry.outgoing().map_err(unreadable)?;
        let received = carry.received().map_err(unreadable)?;
        if out.is_empty() && received.is_empty() {
            return Ok(());
        }
        let waiting = self.code_waiting()?;
        let old = |p: &Parcel, ms: i64| at.millis() - p.at_ms() > ms;
        let newer = |o: &Outgoing| {
            out.iter()
                .any(|x| x.parcel.task == o.parcel.task && x.parcel.rev > o.parcel.rev && x.sent)
        };
        // 查不到的：送出去的是任务已经不在了；收到的是任务还没到，留着。
        let ended = self
            .store()
            .read(|tx| -> rusqlite::Result<Vec<String>> {
                let mut status = tx.prepare(
                    "SELECT status IN ('DONE', 'CANCELLED') FROM work_items WHERE project_id = ?1 AND id = ?2",
                )?;
                let all = out.iter().map(|o| (&o.parcel, true));
                let mut ended = Vec::new();
                for (p, gone) in all.chain(received.iter().map(|p| (p, false))) {
                    let is = status.query_row([&p.project, &p.task], |r| r.get(0));
                    if is.optional()?.unwrap_or(gone) {
                        ended.push(p.task.clone());
                    }
                }
                Ok(ended)
            })
            .map_err(|e| crate::write::internal(format!("{e:?}")))?;
        for o in &out {
            let p = &o.parcel;
            let unnamed = !o.sent && old(p, UNNAMED_MS) && !waiting.contains(o);
            if ended.contains(&p.task) || old(p, KEEP_MS) || newer(o) || unnamed {
                carry.forget(o);
            }
        }
        for p in &received {
            if ended.contains(&p.task) || old(p, KEEP_MS) {
                let stem = carry.in_stem(p);
                remove(&stem.with_extension("json"));
                remove(&stem.with_extension("bundle"));
            }
        }
        Ok(())
    }

    /// 退出同步：没有别的电脑可送了。收到的留着。
    pub fn drop_outgoing_code(&self) {
        let carry = self.carry();
        for o in carry.outgoing().unwrap_or_default() {
            carry.forget(&o);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parcel() -> Parcel {
        Parcel {
            project: "P".into(),
            task: "T".into(),
            key: "ATM-T-1".into(),
            rev: "0123456789ab-0123456789ab".into(),
            tip: "a".repeat(40),
            base: Some("b".repeat(40)),
            repo: "我的 项目".into(),
            remote: Some(Remote {
                name: "origin".into(),
                url: "https://example.com/a.git".into(),
            }),
            needs_remote: true,
            size: 0,
            sha256: String::new(),
        }
    }

    /// 有一个名字拼不进命令、或太多了：不给一条会漏掉几个的命令，说清哪些要留下。
    #[test]
    fn every_file_that_stayed_behind_is_accounted_for() {
        let say = |left: &[&str]| {
            let left: Vec<String> = left.iter().map(|s| (*s).to_owned()).collect();
            put_away(&Repo::At("/Users/me/a b".into()), Some(&left))
        };
        assert!(say(&[]).contains("先收起来：git -C \"/Users/me/a b\" stash push -u；"));
        let said = say(&[".env", "Bob's [x] 证书.pem"]);
        let want = "stash push -u -- \":/\" \":(top,exclude,literal).env\" \":(top,exclude,literal)Bob's [x] 证书.pem\"；";
        assert!(said.contains(want), "{said}");
        for odd in ["a“; calc; ”", "$HOME/.env"] {
            let said = say(&[".env", odd]);
            assert!(!said.contains("stash push"), "{said}");
            assert!(said.contains(".env") && said.contains(odd), "{said}");
        }
        assert!(!say(&[".env"; 21]).contains("stash push"));
        // 没从这里交出去过：不替用户决定。
        assert!(put_away(&Repo::Here("/a".into()), None).ends_with("先提交，或 git stash"));
    }

    /// 查不出工作树的样子：交出去过改动的，照样先请它收起来。
    #[test]
    fn a_work_tree_that_cannot_be_read_is_not_called_clean() {
        let nowhere = Repo::Here("/nowhere/at all".into());
        assert!(dirty(&nowhere, Some(&[])));
        assert!(!dirty(&nowhere, None));
    }

    #[test]
    fn the_command_fits_what_this_computer_has() {
        let p = parcel();
        let take = |git: &str| {
            format!(
                "{git} fetch --no-auto-gc \"/Users/a b/中文/ATM-T-1.bundle\" refs/atm/handoff/ATM-T-1:refs/heads/handoff/ATM-T-1-aaaaaaa; \
                 {git} switch --no-overwrite-ignore handoff/ATM-T-1-aaaaaaa; \
                 {git} update-ref HEAD bbbbbbbbbbbb aaaaaaaaaaaa"
            )
        };
        let file = Path::new("/Users/a b/中文/ATM-T-1.bundle");
        assert_eq!(
            command(&p, file, &Repo::Here("/src/a".into())),
            format!("git fetch --all --no-auto-gc; {}", take("git"))
        );
        // 会话开在别处：每一步都写明是哪个仓库。
        assert_eq!(
            command(&p, file, &Repo::At(r"C:\src\a b".into())),
            format!(
                "git -C \"C:/src/a b\" fetch --all --no-auto-gc; {}",
                take("git -C \"C:/src/a b\"")
            )
        );
        let alone = Parcel {
            remote: None,
            needs_remote: false,
            base: None,
            repo: "../a$tm".into(),
            ..p.clone()
        };
        assert_eq!(
            command(&alone, file, &Repo::Here("/src/a".into())),
            "git fetch --no-auto-gc \"/Users/a b/中文/ATM-T-1.bundle\" \
             refs/atm/handoff/ATM-T-1:refs/heads/handoff/ATM-T-1-aaaaaaa; \
             git switch --no-overwrite-ignore handoff/ATM-T-1-aaaaaaa"
        );

        // 这台还没有仓库：说清放好以后在里面开工。
        let said = no_repo(&p, "ATM", Some("S1"));
        assert!(
            said.contains("git clone \"https://example.com/a.git\"")
                && said.contains("project:\"ATM\", session:\"S1\", allow_project_create:true"),
            "{said}"
        );
        let said = no_repo(&alone, "ATM", None);
        assert!(
            said.contains("（那台上叫 \"a-tm\"），在里面 git init")
                && said.contains("project:\"ATM\", allow_project_create:true"),
            "{said}"
        );
        // 那台来的地址不能变成别的命令、别的选项。
        for url in ["-u calc", "https://a/'; calc; '", "https://a/”; calc; “"] {
            let mut odd = p.clone();
            odd.remote.as_mut().unwrap().url = url.into();
            let said = no_repo(&odd, "ATM", None);
            assert!(
                said.contains("git init") && !said.contains("calc"),
                "{said}"
            );
        }
    }
}
