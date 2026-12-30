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
use std::time::{Duration, UNIX_EPOCH};

use atm_domain::capability::{self, Capability};
use atm_domain::error::DomainError;
use atm_domain::keys::KeyClass;
use atm_domain::principal::Principal;
use atm_domain::time::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::git::Git;
use crate::project::{db, dom_read_error};
use crate::sites::{HERE_SQL, OURS_SQL, Sites, begun_sql};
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

    /// 什么时候收下的。
    fn received_at(&self, p: &Parcel) -> Option<Timestamp> {
        let at = std::fs::metadata(self.in_stem(p).with_extension("json"));
        let at = at.ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let ms = i64::try_from(at.as_millis()).ok()?;
        Some(Timestamp::from_millis(ms))
    }

    /// 收到的这一份怎么取。
    fn command(&self, p: &Parcel, repo: &Repo) -> String {
        let take = command(p, &self.in_stem(p).with_extension("bundle"), repo);
        // 这台当初交出去的就是没提交的改动：它们还在工作树里，切换一定被拒。写成注释，三种 shell 里都不影响执行。
        let mine = self.outgoing().unwrap_or_default().into_iter();
        let mine = mine.filter(|o| {
            (&o.parcel.project, &o.parcel.task) == (&p.project, &p.task) && o.parcel.base.is_some()
        });
        match mine.max_by(|a, b| a.parcel.rev.cmp(&b.parcel.rev)) {
            Some(o) => format!("{take} # {}", put_away(repo, &o.left)),
            None => take,
        }
    }

    /// 这个项目的代码最近一次是从这台的哪个仓库交出去的。
    fn sent_from(&self, project: &str) -> Option<PathBuf> {
        let all = self.outgoing().unwrap_or_default().into_iter();
        let last = all
            .filter(|o| o.parcel.project == project)
            .max_by(|a, b| a.parcel.rev.cmp(&b.parcel.rev))?;
        Some(PathBuf::from(last.dir)).filter(|dir| dir.is_dir())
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

/// 在哪个仓库里取。
enum Repo {
    /// 会话就开在这个项目的仓库里：在它自己的工作区里取。
    Here,
    /// 会话在别处（别的仓库、上一层目录）：取到这个仓库里。
    At(String),
    /// 这台还没有：在会话的目录下一层建这么一个。
    New(String),
}

/// 命令里的 git，写明在哪个仓库。
fn git_in(repo: &Repo) -> String {
    match repo {
        Repo::Here => "git".to_owned(),
        // git 在 Windows 上也认正斜杠，而反斜杠在 bash 里会被吃掉。
        Repo::At(path) => format!("git -C {}", quote(&path.replace('\\', "/"))),
        Repo::New(name) => format!("git -C {}", quote(name)),
    }
}

/// 目录 `at` 下一层里放这个项目代码的那个。已经有的：照我们的命令取过这个项目的代码（留着 `handoff/<项目>-…` 分支），或者
/// 就是同一个远端的克隆。名字被别的占了就往后换，绝不在别人的仓库里取。
fn below(at: &Path, code: &str, p: &Parcel) -> Repo {
    let name = folder(&p.repo);
    let taken = format!("refs/heads/handoff/{}-*", safe(code));
    let ours = |dir: &Path| {
        let git = Git::new(dir, LOOK);
        let is =
            |args: &[&str], want: &dyn Fn(&str) -> bool| git.line(args).is_ok_and(|s| want(&s));
        let same = |r: &Remote| {
            let url = format!("remote.{}.url", r.name);
            is(&["config", "--get", &url], &|s| s == r.url)
        };
        is(&["for-each-ref", "--count=1", &taken], &|s| !s.is_empty())
            || p.remote.as_ref().is_some_and(same)
    };
    let mut names = (1..20).map(|n| match n {
        1 => name.clone(),
        2 => format!("{name}-{}", folder(code)),
        n => format!("{name}-{}-{n}", folder(code)),
    });
    let found = names.find_map(|name| {
        let dir = at.join(&name);
        match dir.exists() {
            false => Some(Repo::New(name)),
            true => ours(&dir).then(|| Repo::At(dir.display().to_string())),
        }
    });
    found.unwrap_or(Repo::New(format!("{name}-{}", safe(&p.key))))
}

/// 交回来的代码切换被拒时怎么收拾。没带走的文件（`.env` 之类）不收：收了程序就跑不起来。名字在哪种 shell 里拼不进命令、
/// 或太多时，只说要留下哪些。
fn put_away(repo: &Repo, left: &[String]) -> String {
    // 外面是双引号：单引号在里面是普通字符，弯的双引号 PowerShell 也认。
    let plain = |p: &String| !p.contains(|c: char| c.is_control() || "\"“”„`$\\".contains(c));
    let how = if left.len() > 20 || !left.iter().all(plain) {
        format!(
            "先把它们 stash 起来（当初没带走的留在原地：{}）",
            crate::work::reply::clip(&left.join("、"), 200)
        )
    } else {
        let mut stash = format!("先 {} stash push -u", git_in(repo));
        if !left.is_empty() {
            stash += " -- \":/\"";
        }
        for path in left {
            stash += &format!(" \":(top,exclude,literal){path}\"");
        }
        stash
    };
    format!(
        "切换被拒：当初交出去的改动还在这里，取来的分支里已经有。{how}，再跑一遍；别提交它们。交出去之后又在这里改的不在分支里，取完从这个 stash 里按文件拿回来"
    )
}

/// 一条命令把代码取成与那台一样的状态：一个新分支，没提交的改动仍然没提交（都已暂存）。
///
/// 几步之间用 `;`：Windows 自带的 PowerShell 5.1 不认 `&&`。所以每一步都写成「前一步没成就什么也做不了」：不用 `cd`，仓库
/// 都写明，免得它没成时后面的落在别的仓库里；分支由取的那一步建；最后一步只在 HEAD 就是快照时才退回去。切换没成时分支还停
/// 在快照上，内容都在，以后只切换过去、或整条再跑都行。被忽略的文件（多半是这台自己的配置）git 默认直接盖掉，这里不许。
fn command(p: &Parcel, bundle: &Path, repo: &Repo) -> String {
    let short = |sha: &str, n: usize| sha.chars().take(n).collect::<String>();
    let branch = format!("handoff/{}-{}", safe(&p.key), short(&p.tip, 7));
    // 地址是那台来的：引号圈不住的、会被当成选项的，都不拼进命令。
    let plain = |url: &str| {
        !url.starts_with('-') && !url.contains(|c: char| c.is_control() || QUOTES.contains(c))
    };
    let remote = p
        .remote
        .as_ref()
        .filter(|r| plain(&r.url) && safe(&r.name) == r.name && !r.name.starts_with('-'));
    let git = git_in(repo);
    let mut steps = Vec::new();
    match (repo, remote) {
        (Repo::New(new), Some(r)) => {
            // 远端照那台的叫法：下一次交过来时按这个名字去取。
            let named = match r.name.as_str() {
                "origin" => String::new(),
                name => format!("-o {name} "),
            };
            steps.push(format!("git clone {named}{} {}", quote(&r.url), quote(new)));
        }
        (Repo::New(new), None) => steps.push(format!("git init {}", quote(new))),
        (_, Some(r)) if p.needs_remote => steps.push(format!("{git} fetch {}", r.name)),
        _ => {}
    }
    steps.push(format!(
        "{git} fetch {} {}:refs/heads/{branch}",
        quote(&bundle.display().to_string().replace('\\', "/")),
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
    /// 那次是第几号事件。
    seq: i64,
    tip: String,
    /// 从哪台来；在这台上指定的是 `None`。
    from: Option<u16>,
    /// 交过来还没满 [`KEEP_MS`]：代码要是不在，就是还没到，不是清掉了。
    fresh: bool,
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
             SELECT e.aggregate_id, e.seq, json_extract(e.payload_json, '$.snapshot'),
                    NULLIF(json_extract(e.payload_json, '$.site'), (SELECT site FROM sync_space)),
                    unixepoch(e.created_at) * 1000 > unixepoch('now') * 1000 - ?3
             FROM events e
             WHERE e.project_id = ?1 AND e.type = 'work.assigned' AND e.aggregate_id IN (SELECT id FROM line)
             ORDER BY e.seq DESC LIMIT 1",
        )?
        .query_row(params![project, task, KEEP_MS], |r| {
            let tip: Option<String> = r.get(2)?;
            Ok(tip.map(|tip| {
                Ok(Named {
                    task: r.get(0)?,
                    seq: r.get(1)?,
                    tip,
                    from: r.get(3)?,
                    fresh: r.get(4)?,
                })
            }))
        })
        .optional()?;
    row.flatten().transpose()
}

/// 这份代码交过来以后，这台上已经开过工的任务，先开工的在前，连同什么时候开的工：它自己、跟着它走的子任务，还有带着同一份
/// 代码的别的任务。
fn takers(c: &Connection, project: &str, n: &Named) -> rusqlite::Result<Vec<(String, String)>> {
    c.prepare_cached(&format!(
        "WITH RECURSIVE given(id, seq) AS (
           SELECT e.aggregate_id, e.seq FROM events e
            WHERE e.project_id = ?1 AND e.type = 'work.assigned' AND json_extract(e.payload_json, '$.snapshot') = ?2
              AND NOT {OURS_SQL} AND (e.aggregate_id <> ?3 OR e.seq = ?4)
         ), {}
         SELECT t.who, e.created_at FROM (
             SELECT begun.who, MIN(begun.seq) AS seq FROM given JOIN begun ON begun.id = given.id AND begun.seq > given.seq
              GROUP BY begun.who
           ) t JOIN events e ON e.project_id = ?1 AND e.seq = t.seq ORDER BY t.seq",
        begun_sql("given")
    ))?
    .query_map(params![project, n.tip, n.task, n.seq], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?
    .collect()
}

/// 归这台电脑的任务，另一台带过来的代码怎么取；没带代码、已经取过是 `None`。
///
/// 只给第一个开工的（`started`：`task` 已经开了工）：之后的改动都做在这份代码上面，再取一次会切回当初的半成品。代码到之前就
/// 开了工的，谁都还没见过命令，先来问的那个拿到。开了工又写过进度，就当已经取过；代码到之前写的不算。
fn to_take(
    c: &Connection,
    project: &str,
    task: &str,
    session: Option<&str>,
    started: bool,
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
    let carry = Carry::at(Path::new(c.path().unwrap_or_default()));
    let here = carry
        .received()
        .unwrap_or_default()
        .into_iter()
        .find(|p| p.project == project && p.task == n.task && p.tip == n.tip);
    let first = match started {
        true => {
            let came = here.as_ref().and_then(|p| carry.received_at(p));
            let begun = takers(c, project, &n)?;
            let early =
                |at: &str| here.is_none() || came.is_some_and(|came| at < &*came.to_string());
            // 排在它前面、见过命令的一个都没有。代码交过来之前它就开着工的（先拿回来，那台后来才交）不在里面，算头一个。
            let mine = begun.iter().position(|(id, _)| id == task).unwrap_or(0);
            let mut taken = false;
            if here.is_some() || !n.fresh {
                for id in begun.iter().map(|(id, _)| &**id).chain([task]) {
                    taken = taken || written(c, project, id, n.seq, came)?;
                }
            }
            !taken && begun[..mine].iter().all(|(_, at)| early(at))
        }
        false => takers(c, project, &n)?.is_empty(),
    };
    if !first {
        return Ok(None);
    }
    let Some(p) = here else {
        return Ok(Some(
            "代码还没到这台：过一会儿再调一次 atm_brief；一直没有就是那台关着或没传完；交过来超过 14 天的已经清掉，要那台重新交一次"
                .to_owned(),
        ));
    };
    let repo = c
        .query_row(
            "SELECT canonical_path, EXISTS (
                      SELECT 1 FROM agent_sessions s JOIN project_paths q
                          ON q.project_id = s.project_id AND q.git_common_dir = s.git_common_dir
                       WHERE s.project_id = ?1 AND s.id = ?2)
             FROM project_paths WHERE project_id = ?1 AND git_common_dir IS NOT NULL
             ORDER BY is_primary DESC, last_seen_at DESC LIMIT 1",
            params![project, session],
            |r| match r.get(1)? {
                true => Ok(Repo::Here),
                false => r.get(0).map(Repo::At),
            },
        )
        .optional()?;
    let repo = match repo {
        Some(repo) => repo,
        None => {
            let (code, cwd): (String, Option<String>) = c.query_row(
                "SELECT code, (SELECT cwd FROM agent_sessions WHERE project_id = ?1 AND id = ?2) FROM projects WHERE id = ?1",
                params![project, session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            match (carry.sent_from(project), cwd) {
                (Some(dir), _) => Repo::At(dir.display().to_string()),
                (None, Some(cwd)) => below(Path::new(&cwd), &code, &p),
                (None, None) => Repo::New(folder(&p.repo)),
            }
        }
    };
    Ok(Some(carry.command(&p, &repo)))
}

/// 第 `seq` 号事件之后（给了 `since` 时，还要在那之后），这台给这个任务写过进度。
fn written(
    c: &Connection,
    project: &str,
    task: &str,
    seq: i64,
    since: Option<Timestamp>,
) -> rusqlite::Result<bool> {
    c.prepare_cached(&format!(
        "SELECT EXISTS (SELECT 1 FROM events e WHERE e.project_id = ?1 AND e.seq > ?3 AND e.aggregate_id = ?2
                          AND e.type IN ('work.progressed', 'work.blocked') AND {OURS_SQL}
                          AND (?4 IS NULL OR e.created_at > ?4))"
    ))?
    .query_row(
        params![project, task, seq, since.map(|t| t.to_string())],
        |r| r.get(0),
    )
}

/// 还没开工的（brief 的 `assigned`、开工的回执）。
pub(crate) fn before_start(
    c: &Connection,
    project: &str,
    task: &str,
    session: Option<&str>,
) -> rusqlite::Result<Option<String>> {
    to_take(c, project, task, session, false)
}

/// 开了工、还没写过进度的（brief 的 `currentTask`）。
pub(crate) fn after_start(
    c: &Connection,
    project: &str,
    task: &str,
    session: Option<&str>,
) -> rusqlite::Result<Option<String>> {
    to_take(c, project, task, session, true)
}

/// 要交出去的任务，以及到哪些目录里找它的代码：第一个在仓库里的算。
struct Errand {
    places: Vec<PathBuf>,
    project: String,
    task: String,
    key: String,
    to: u16,
    /// 这台有过它的代码：登记过仓库，或者收到过另一台带来的。同步来、还没登记过目录、会话又开在哪个仓库里的也算：
    /// 说不准那是不是它的仓库，要说一声。
    had_code: bool,
}

/// 项目是同步来的、还没认过目录。`?1` 是项目。
fn unbound_sql() -> String {
    format!(
        "EXISTS (SELECT 1 FROM projects p WHERE p.id = ?1 AND {})",
        crate::project::SYNCED_WITHOUT_PATH_SQL
    )
}

/// 到哪些目录里找这个项目的代码，依次是：调用方自己的会话、领着任务的会话、最后写过进度的会话（只认这台电脑的），再是项目
/// 登记过的仓库。会话开在别的仓库里、只是带着 `project` 来看的，不算：那是别的项目的代码；有这样的，第二项是真。
fn places(
    c: &Connection,
    project: &str,
    session: Option<&str>,
    holder: Option<&str>,
    task: Option<&str>,
) -> rusqlite::Result<(Vec<PathBuf>, bool)> {
    // 会话开工时在哪个仓库，与登记过的比。项目还没有登记过仓库的（界面里建的、建好以后才 `git init`），不是别的项目的就算；
    // 同步来、还没认过目录的除外：说不准。
    let seen: Vec<(PathBuf, bool)> = c
        .prepare_cached(&format!(
            "WITH who(rank, id) AS (
               VALUES (0, ?2), (1, ?3), (2, (SELECT session_id FROM progress_updates
                                              WHERE project_id = ?1 AND work_item_id = ?4 AND session_id IS NOT NULL
                                              ORDER BY created_at DESC, id DESC LIMIT 1))
             ), known AS (SELECT project_id = ?1 AS mine, git_common_dir AS dir FROM project_paths WHERE git_common_dir IS NOT NULL)
             SELECT s.cwd, who.rank,
                    s.git_common_dir IS NULL
                      OR EXISTS (SELECT 1 FROM known WHERE mine AND dir = s.git_common_dir)
                      OR NOT EXISTS (SELECT 1 FROM known WHERE mine OR dir = s.git_common_dir) AND NOT {}
             FROM who JOIN agent_sessions s ON s.project_id = ?1 AND s.id = who.id
              WHERE s.origin_site IS NULL AND s.cwd IS NOT NULL
             UNION ALL
             SELECT canonical_path, 4 - is_primary, 1 FROM project_paths
              WHERE project_id = ?1 AND git_common_dir IS NOT NULL
             ORDER BY 2",
            unbound_sql()
        ))?
        .query_map(params![project, session, holder, task], |r| {
            Ok((PathBuf::from(r.get::<_, String>(0)?), r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let elsewhere = seen.iter().any(|(_, ours)| !ours);
    let places = seen
        .into_iter()
        .filter_map(|(p, ours)| ours.then_some(p))
        .collect();
    Ok((places, elsewhere))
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
    let (places, elsewhere) =
        places(c, project, session, holder.as_deref(), Some(&task)).map_err(db)?;
    let unbound = unbound_sql();
    let had_code = c
        .query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM project_paths WHERE project_id = ?1 AND git_common_dir IS NOT NULL)
                     OR EXISTS (SELECT 1 FROM events e WHERE e.project_id = ?1 AND e.type = 'work.assigned'
                                   AND json_extract(e.payload_json, '$.snapshot') IS NOT NULL AND NOT {OURS_SQL})
                     OR ?2 AND {unbound}"
            ),
            params![project, elsewhere],
            |r| r.get(0),
        )
        .map_err(db)?;
    Ok(Some(Errand {
        had_code,
        places,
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
        let Some(mut e) = errand else {
            return Ok(None);
        };
        let carry = self.carry();
        e.places = self.with_taken(e.places, &e.project)?;
        Ok(snapshot::pack(&carry, &e))
    }

    /// 项目登记过的以外，还有两处也是它的仓库：照我们的命令在会话目录下一层建出来的（先看），这台以前交出去时用的（最后看）。
    fn with_taken(&self, places: Vec<PathBuf>, project: &str) -> Result<Vec<PathBuf>, DomainError> {
        if places.is_empty() {
            return Ok(places);
        }
        let carry = self.carry();
        let sent = carry.sent_from(project);
        let received = carry.received().unwrap_or_default();
        let mut out = Vec::new();
        if let Some(p) = received.iter().find(|p| p.project == project) {
            let code: String = self
                .store()
                .read(|tx| {
                    tx.query_row("SELECT code FROM projects WHERE id = ?1", [project], |r| {
                        r.get(0)
                    })
                })
                .map_err(crate::write::read_error)?;
            for place in &places {
                if let Repo::At(dir) = below(place, &code, p) {
                    out.push(PathBuf::from(dir));
                }
            }
        }
        out.extend(places);
        out.extend(sent);
        Ok(out)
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
                    true => Ok(places(tx, project, Some(session), None, None)?.0),
                    false => Ok(Vec::new()),
                }
            })
            .map_err(crate::write::read_error)?;
        let places = self.with_taken(found, project)?;
        Ok(snapshot::facts(&places))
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
                    Some(id) => before_start(tx, project, &id, session).map_err(db),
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
            put_away(&Repo::At("/Users/me/a b".into()), &left)
        };
        assert!(say(&[]).contains("先 git -C \"/Users/me/a b\" stash push -u，再跑一遍"));
        let said = say(&[".env", "Bob's [x] 证书.pem"]);
        let want = "stash push -u -- \":/\" \":(top,exclude,literal).env\" \":(top,exclude,literal)Bob's [x] 证书.pem\"，再";
        assert!(said.contains(want), "{said}");
        for odd in ["a“; calc; ”", "$HOME/.env"] {
            let said = say(&[".env", odd]);
            assert!(!said.contains("stash push"), "{said}");
            assert!(said.contains(".env") && said.contains(odd), "{said}");
        }
        assert!(!say(&[".env"; 21]).contains("stash push"));
    }

    #[test]
    fn the_command_fits_what_this_computer_has() {
        let p = parcel();
        let take = |git: &str| {
            format!(
                "{git} fetch \"/Users/a b/中文/ATM-T-1.bundle\" refs/atm/handoff/ATM-T-1:refs/heads/handoff/ATM-T-1-aaaaaaa; \
                 {git} switch --no-overwrite-ignore handoff/ATM-T-1-aaaaaaa; \
                 {git} update-ref HEAD bbbbbbbbbbbb aaaaaaaaaaaa"
            )
        };
        let file = Path::new("/Users/a b/中文/ATM-T-1.bundle");
        assert_eq!(
            command(&p, file, &Repo::Here),
            format!("git fetch origin; {}", take("git"))
        );
        // 会话开在别处：每一步都写明是哪个仓库。
        assert_eq!(
            command(&p, file, &Repo::At(r"C:\src\a b".into())),
            format!(
                "git -C \"C:/src/a b\" fetch origin; {}",
                take("git -C \"C:/src/a b\"")
            )
        );
        assert_eq!(
            command(&p, file, &Repo::New("我的 项目".into())),
            format!(
                "git clone \"https://example.com/a.git\" \"我的 项目\"; {}",
                take("git -C \"我的 项目\"")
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
            command(&alone, file, &Repo::New(folder(&alone.repo))),
            "git init \"a-tm\"; git -C \"a-tm\" fetch \"/Users/a b/中文/ATM-T-1.bundle\" \
             refs/atm/handoff/ATM-T-1:refs/heads/handoff/ATM-T-1-aaaaaaa; \
             git -C \"a-tm\" switch --no-overwrite-ignore handoff/ATM-T-1-aaaaaaa"
        );
        // 远端不叫 origin 的，克隆出来也照那个名字。
        let mut fork = p.clone();
        fork.remote.as_mut().unwrap().name = "fork".into();
        let made = command(&fork, file, &Repo::New("a".into()));
        assert!(
            made.starts_with("git clone -o fork \"https://example.com/a.git\" \"a\"; "),
            "{made}"
        );
        // 那台来的地址不能变成别的命令、别的选项。
        for url in ["-u calc", "https://a/'; calc; '", "https://a/”; calc; “"] {
            let mut odd = p.clone();
            odd.remote.as_mut().unwrap().url = url.into();
            let made = command(&odd, file, &Repo::New("api".into()));
            assert!(
                made.starts_with("git init ") && !made.contains("calc"),
                "{made}"
            );
        }
    }
}
