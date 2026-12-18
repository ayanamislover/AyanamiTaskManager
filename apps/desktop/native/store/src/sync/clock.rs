//! HLC 的分配与吸收（§2.3、§2.3.1）。`sync_space.hlc` 只由这里的两个函数读写。
//!
//! ```text
//! tx_hlc(tx):      没有 sync_space 行 → None；本事务分配过 → 同一个值；
//!                  否则 h = max(hlc_last + 1, phys() << 16)，写回 sync_space，记进本事务状态
//! absorb_hlc(tx, h): 本事务已经分配过 → SYNC_HLC_ORDER；否则 sync_space.hlc = max(hlc, h)
//! ```
//!
//! 物理时间来源（§2.4）由连接器维护（WI-07 用 [`set_clock`] 装进来）；没装或来源给不出合法值时用本机时钟。

use atm_sync_protocol::desk::ids::Hlc;
use rusqlite::{Connection, OptionalExtension};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{internal, state};
use crate::sync_hooks;

/// 这次写入的物理时间取自哪里（记进 `sync_outbox.time_source`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeSource {
    #[default]
    Local,
    Relay,
}

impl TimeSource {
    pub fn as_str(self) -> &'static str {
        match self {
            TimeSource::Local => "LOCAL",
            TimeSource::Relay => "RELAY",
        }
    }
}

/// 连接器的物理时间：`Some((Unix 毫秒, 来源))`；给不出时 `None`（按本机时钟）。
pub type PhysClock = fn() -> Option<(u64, TimeSource)>;

static CLOCK: OnceLock<PhysClock> = OnceLock::new();

/// 装上连接器的时间来源（WI-07，进程里一次）。已经装过时返回 `false`。
pub fn set_clock(c: PhysClock) -> bool {
    CLOCK.set(c).is_ok()
}

const PHYS_LIMIT: u64 = 1 << 48;

fn local_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// §2.4 的 `phys()`：来源给出的值超出 48 位时拒绝这次来源、回退本机时钟；本机时钟本身超出 48 位是内部错误。
fn phys() -> rusqlite::Result<(u64, TimeSource)> {
    if let Some((ms, src)) = CLOCK.get().and_then(|c| c())
        && ms < PHYS_LIMIT
    {
        return Ok((ms, src));
    }
    let ms = local_ms();
    if ms >= PHYS_LIMIT {
        return Err(internal("SYNC_CLOCK_RANGE", "本机时钟超出 48 位"));
    }
    Ok((ms, TimeSource::Local))
}

/// `max(last + 1, phys << 16)`：计数部分 +1 溢出时自然进位到毫秒部分。结果超出 64 位时 `None`。
pub fn next_hlc(last: u64, phys_ms: u64) -> Option<u64> {
    let floor = last.checked_add(1)?;
    let at = phys_ms.checked_mul(1 << 16)?;
    Some(floor.max(at))
}

fn space_hlc(conn: &Connection) -> rusqlite::Result<Option<Hlc>> {
    let raw: Option<String> = conn
        .query_row("SELECT hlc FROM sync_space WHERE singleton = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    raw.map(|s| Hlc::parse(&s).map_err(|e| internal("SYNC_SPACE_HLC", e.to_string())))
        .transpose()
}

/// 在本事务状态里分配（flush 内部用：它已经把状态取出来了）。
pub(crate) fn alloc(conn: &Connection, st: &mut state::TxState) -> rusqlite::Result<Option<Hlc>> {
    if let Some(h) = st.hlc {
        return Ok(Some(h));
    }
    let Some(last) = space_hlc(conn)? else {
        return Ok(None);
    };
    let (ms, src) = phys()?;
    let h = next_hlc(last.0, ms).ok_or_else(|| internal("SYNC_CLOCK_RANGE", "hlc 溢出"))?;
    let h = Hlc(h);
    conn.execute(
        "UPDATE sync_space SET hlc = ?1 WHERE singleton = 1",
        [h.to_string()],
    )?;
    st.hlc = Some(h);
    st.source = src;
    Ok(Some(h))
}

/// 本机写入要一个时间戳（§2.3.1）。本机没加入机器空间时 `None`。一个写事务至多分配一次，所有写者共用。
pub fn tx_hlc(conn: &Connection) -> rusqlite::Result<Option<Hlc>> {
    let hooks = sync_hooks::of(conn)
        .ok_or_else(|| internal("SYNC_NO_HOOKS", "tx_hlc 需要注册了钩子的连接"))?;
    if conn.is_autocommit() {
        return Err(internal("SYNC_NOT_IN_TX", "tx_hlc 只能在写事务里调用"));
    }
    let mut st = state::take(&hooks);
    let out = alloc(conn, &mut st);
    state::put(&hooks, st);
    out
}

/// 本机看到了一个 HLC 为 `h` 的版本（应用、安装检查点、重建；§2.3.1）。本事务已经分配过 HLC 是实现错误。
pub fn absorb_hlc(conn: &Connection, h: Hlc) -> rusqlite::Result<()> {
    if let Some(hooks) = sync_hooks::of(conn) {
        // 取出来只为查看，原样放回（没有状态时放回的是空状态，提交或回滚时清掉）。
        let st = state::take(&hooks);
        let allocated = st.hlc.is_some();
        state::put(&hooks, st);
        if allocated {
            return Err(internal("SYNC_HLC_ORDER", "本事务已经分配过 hlc"));
        }
    }
    conn.execute(
        "UPDATE sync_space SET hlc = ?1 WHERE singleton = 1 AND hlc < ?1",
        [h.to_string()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::next_hlc;

    #[test]
    fn the_counter_carries_and_a_slow_clock_never_goes_back() {
        let ms = 1_765_400_000_000u64;
        // 时钟领先：取物理时间，计数从 0 起。
        assert_eq!(next_hlc(0, ms), Some(ms << 16));
        // 同一毫秒再分配：计数 +1。
        assert_eq!(next_hlc(ms << 16, ms), Some((ms << 16) + 1));
        // 本机时钟回拨：仍比见过的大。
        assert_eq!(next_hlc((ms << 16) + 5, ms - 1000), Some((ms << 16) + 6));
        // 计数用满：进位到毫秒部分。
        assert_eq!(next_hlc((ms << 16) | 0xffff, ms), Some((ms + 1) << 16));
        assert_eq!(next_hlc(u64::MAX, 0), None);
    }
}
