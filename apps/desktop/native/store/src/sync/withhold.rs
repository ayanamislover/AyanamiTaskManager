//! 暂扣规则（评审 R2-P1-01）：在 [`super::plan`] 算出的计划里挑出不能发的单元。

use std::collections::{HashMap, HashSet};

use super::plan::{Plan, Slot};
use super::units;

/// 暂扣的单元（评审 R2-P1-01）。规则按顺序反复套用，直到不再变化：
///
/// 1. 被污染的单元暂扣：内容取自本机当前行，且有不属于本连接本事务的标脏。
/// 2. 依赖暂扣单元的单元暂扣：它的闭包目标或同行组（不在 `sync_known` 的）被暂扣了。接收方缺外键或缺另一组时
///    会一直暂存（§5.8「缺外键的照常暂存」、§6.2 `INCOMPLETE`），所以不发半截。
/// 3. 同一业务行（`wic`/`wis`/`wia`、`rr`/`rrn`、`rs`/`rsn`）：接收方还没有这一行（本事务计划里这一行有
///    新建行必需的组——`wic`、`wis`、`rr`、`rrn`、`rs`、`rsn`——不在 `sync_known`）时，有一组暂扣就整行暂扣，
///    不发半行（§6.2 物化：新建的行缺组成单元整事务暂存）。接收方已有这一行时各组分开处理（`wia` 是 M，
///    不是新建行必需的组）。
///
/// 接收方已有的目标（`sync_known`）不构成依赖：暂扣它不影响引用它的单元。有头版本的目标按头版本原样补发，内容
/// 不取自本机行，本身不会被污染。
pub(crate) fn withheld(plan: &Plan) -> HashSet<Slot> {
    let mut held: HashSet<Slot> = plan
        .order
        .iter()
        .filter(|s| plan.items[*s].tainted)
        .cloned()
        .collect();
    let mut rows: HashMap<(String, String), Vec<&Slot>> = HashMap::new();
    for s in &plan.order {
        let p = &plan.items[s];
        let group = units::group_key(p.unit.code, &s.1, &p.id);
        if group != s.1 {
            rows.entry((s.0.clone(), group)).or_default().push(s);
        }
    }
    loop {
        let before = held.len();
        for s in &plan.order {
            if !held.contains(s) && plan.items[s].deps.iter().any(|d| held.contains(d)) {
                held.insert(s.clone());
            }
        }
        for members in rows.values() {
            let new_row = members.iter().any(|m| {
                let p = &plan.items[*m];
                required(p.unit.code) && !p.known
            });
            if new_row && members.iter().any(|m| held.contains(*m)) {
                held.extend(members.iter().map(|m| (*m).clone()));
            }
        }
        if held.len() == before {
            return held;
        }
    }
}

/// 新建一行时必须一起到达的组（§6.2「新建的行缺组成单元」）。
fn required(code: &str) -> bool {
    matches!(code, "wic" | "wis" | "rr" | "rrn" | "rs" | "rsn")
}

/// 要发的单元：本连接标脏、没暂扣的单元，加上它们（递归）依赖的闭包目标。只被暂扣单元引用的闭包目标不补发
/// ——引用它的单元没发，补发它没有意义。
pub(crate) fn sent(plan: &Plan, held: &HashSet<Slot>) -> HashSet<Slot> {
    let mut out: HashSet<Slot> = HashSet::new();
    let mut todo: Vec<&Slot> = plan
        .order
        .iter()
        .filter(|s| plan.items[*s].own && !held.contains(*s))
        .collect();
    while let Some(s) = todo.pop() {
        if out.insert(s.clone()) {
            todo.extend(plan.items[s].deps.iter().filter(|d| !held.contains(*d)));
        }
    }
    out
}
