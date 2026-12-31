//! 本事务的捕获状态（§6.1.2 的 `TxState`）。放在连接钩子的槽里，提交与回滚时清空（`sync_hooks`）。

use atm_sync_protocol::desk::ids::Hlc;
use atm_sync_protocol::desk::record::Op;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::clock::TimeSource;
use crate::sync_hooks::ConnHooks;

/// `sync_heads` 里的一行（事务开始时的原始头版本，改了又改回时原样恢复）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Head {
    pub rev: String,
    pub base: Option<String>,
    pub cr: Option<String>,
    pub deleted: bool,
    pub mirror_json: Option<String>,
    pub o_ref: Option<String>,
}

/// 一个项目累积的 op：按第一次出现的顺序，同一单元后一次覆盖前一次。
#[derive(Default, Debug)]
pub(crate) struct Ops {
    order: Vec<String>,
    by_key: HashMap<String, (String, Op)>,
}

impl Ops {
    /// `group`：同一业务行的组合单元（`wic`/`wis`/`wia`、`rr`/`rrn`、`rs`/`rsn`）共用的组键（§5.8）。
    pub fn put(&mut self, key: String, group: String, op: Op) {
        if !self.by_key.contains_key(&key) {
            self.order.push(key.clone());
        }
        self.by_key.insert(key, (group, op));
    }

    /// 按组排好的 op：组按第一次出现的顺序，组内按 op 第一次出现的顺序。
    pub fn groups(&self) -> Vec<Vec<&Op>> {
        let mut index: HashMap<&str, usize> = HashMap::new();
        let mut out: Vec<Vec<&Op>> = Vec::new();
        for key in &self.order {
            let (group, op) = &self.by_key[key];
            let at = *index.entry(group.as_str()).or_insert_with(|| {
                out.push(Vec::new());
                out.len() - 1
            });
            out[at].push(op);
        }
        out
    }
}

#[derive(Default, Debug)]
pub(crate) struct TxState {
    pub ltx: Option<String>,
    pub hlc: Option<Hlc>,
    pub source: TimeSource,
    /// 本事务第一次碰到 `(project, unit_key)` 时的原始头版本（L 单元；`None` = 没有头）。
    pub base: HashMap<(String, String), Option<Head>>,
    /// 本事务第一次碰到 M 单元时它在 `sync_acts` 里的值（`None` = 没有）。每次 flush 都按「事务前的值 ＋ 本事务
    /// 最终的行」重算，原始状态里不留只在事务中间出现过的值（评审 R1-P1-02）。
    pub acts_base: HashMap<(String, String), Option<String>>,
    pub ops: BTreeMap<String, Ops>,
    /// 本事务插入的事件：项目 → seq → 线上形状。
    pub ev: BTreeMap<String, BTreeMap<i64, Value>>,
    /// 本事务在项目流里的第一个 `q`。
    pub q0: HashMap<String, u64>,
    /// 被 touch 的单元：值没变也要发出。
    pub touched: HashSet<(String, String)>,
    /// 本事务给单元写过的 `sync_versions` 行（rev），重写或撤销时先删掉。
    pub versions: HashMap<(String, String), String>,
    /// 本连接本事务标过脏的单元 `(project, unit_type, unit_id)`，按第一次出现的顺序。每次 flush 都从事务开始时的
    /// 原始状态按它们整体重算。
    pub units: Vec<(String, String, String)>,
    /// 本事务写过 `sync_heads` 的单元：重算前按 `base` 恢复（没有 `base` 的是从没同步过的闭包目标，删掉）。
    pub wrote_heads: HashSet<(String, String)>,
    /// 本事务写过 `sync_acts` 的单元：重算前按 `acts_base` 恢复。
    pub wrote_acts: HashSet<(String, String)>,
    /// 本事务新插进 `sync_known` 的单元。
    pub known_added: HashSet<(String, String)>,
    /// 本事务新插进 `sync_rows` 的事实。
    pub rows_added: HashSet<(String, String)>,
    /// 本事务写过发件记录的项目（重算后没有内容的要删掉记录）。
    pub projects: BTreeSet<String>,
    /// 不经业务行、直接发出的 L 版本（改号让出的是还没物化的条目，§6.7.2）。写入方同时给这个单元插一行
    /// 标脏，好让 flush 运行；计划时这个单元不读业务行，按这里的镜像与 base 发出。
    pub inject: Vec<Inject>,
    /// 版本时间另有所指的单元（[`super::apply`] 判定「该回来」的搁置：那次动静的时间，不是收到它的时间）。
    pub at: HashMap<(String, String), Hlc>,
    /// 本事务收走以前留下的标脏（[`super::lifecycle::adopt`]）：搁置按行上的时间，不算刚搁置的。
    pub adopted: bool,
    /// 整个重发的项目（[`super::lifecycle::publish_existing`]）：没改过的单元按原来的头版本发出，op 一律不带 base——
    /// 收的一方可能是第一次见到它们。
    pub republish: HashSet<String>,
    /// 必须原样补发（`fw`）的单元 `(project, 单元, 身份)`，即使接收方应该已经有了：改号事务带上编号单元的同行
    /// 单元（`wic` 带 `wis`，`rrn` 带 `rr`，`rsn` 带 `rs`），好让任何机器都能独立落库（§6.7.2）。
    pub force: Vec<(String, &'static str, Value)>,
}

/// 见 [`TxState::inject`]。
#[derive(Clone, Debug)]
pub(crate) struct Inject {
    pub project: String,
    pub code: &'static str,
    pub id: Value,
    pub mirror: serde_json::Map<String, Value>,
    /// 被改写的那个版本（暂存事务里该单元 rev 最大的 op）。
    pub base: String,
    pub cr: Option<String>,
    /// 同行单元的原样补发（取自暂存事务，`fw`，不写原始状态）。
    pub forwards: Vec<Op>,
}

pub(crate) fn take(hooks: &ConnHooks) -> TxState {
    hooks.with_tx_state(|s: &mut TxState| std::mem::take(s))
}

pub(crate) fn put(hooks: &ConnHooks, st: TxState) {
    hooks.with_tx_state(|s: &mut TxState| *s = st);
}
