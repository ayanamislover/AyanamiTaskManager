//! 折行的值（ATM-T-1323）：Windows PowerShell 5.1 的报错、`base64`、`Format-List` 会按终端宽度在长值中间插进换行
//! 和缩进，逐字节比的 [`crate::mask::ByteMasker`] 就认不出来，整个值会露在输出里。
//!
//! 做法：对着「去掉换行和换行两侧空格、制表符」的一份视图找**整条**的值，命中而且中间确实折过行，才把落在每一行里的
//! 那几段换成 `[REDACTED]`，换行和缩进照原样放出。没折行的命中不管（交给后面的 `ByteMasker`），对不上整条的一个
//! 字节也不改——拿值的片段去匹配会误伤普通输出（保存的网址和日志里别的网址有相同的开头）。
//!
//! 还可能长成一条的尾巴先扣住，与 `ByteMasker` 相同。一行刚好以值的开头结尾、又对上不到 [`HOLD_MIN`] 个字节时照常
//! 放出，免得普通命令的最后一行出不来；放出的那几个字节仍记着，后面接上了，余下的照样遮掉。

use std::sync::Arc;

use zeroize::Zeroizing;

use crate::mask::{Patterns, REDACTED};

/// 至少这么长的值才按折行找：太短的，两行普通文字接起来就可能碰巧一样。
const FOLD_MIN: usize = 12;
/// 换行之前至少对上这么多字节，才把这一行扣住等下一行。
pub const HOLD_MIN: usize = 8;

pub struct FoldMasker {
    patterns: Arc<Patterns>,
    /// 还没定案的原始字节；开头的 `sent` 个已经放出，留着只为了和后面的接起来比。
    raw: Zeroizing<Vec<u8>>,
    sent: usize,
}

/// 去掉含换行的空白段、和末尾的空白（后面可能接着换行）之后的字节，以及每个字节原来的位置。
fn unfold(raw: &[u8]) -> (Zeroizing<Vec<u8>>, Vec<usize>) {
    let mut view = Zeroizing::new(Vec::with_capacity(raw.len()));
    let mut at = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let end = raw[i..]
            .iter()
            .position(|b| !b" \t\r\n".contains(b))
            .map_or(raw.len(), |n| i + n);
        let folded = end == raw.len() || raw[i..end].iter().any(|b| b"\r\n".contains(b));
        // 不是折行的空白留着；`end` 处是一个普通字节（到末尾时没有）。
        let from = if folded { end } else { i };
        for (k, b) in raw.iter().enumerate().take(end + 1).skip(from) {
            view.push(*b);
            at.push(k);
        }
        i = end + 1;
    }
    (view, at)
}

impl FoldMasker {
    /// `values` 与给 [`Patterns::build`] 的相同。
    pub fn new(patterns: Arc<Patterns>) -> Self {
        Self {
            patterns,
            raw: Zeroizing::new(Vec::new()),
            sent: 0,
        }
    }

    /// 能按折行找的那些模式：够长，自己不含换行。
    pub fn patterns(values: &[&[u8]]) -> std::io::Result<Arc<Patterns>> {
        Patterns::build_where(values, |p| {
            p.len() >= FOLD_MIN && !p.iter().any(|b| b"\r\n".contains(b))
        })
    }

    pub fn feed(&mut self, bytes: &[u8], out: &mut dyn FnMut(&[u8])) {
        self.raw.extend_from_slice(bytes);
        self.step(false, out);
    }

    pub fn finish(&mut self, out: &mut dyn FnMut(&[u8])) {
        self.step(true, out);
    }

    fn step(&mut self, eof: bool, out: &mut dyn FnMut(&[u8])) {
        let raw = Zeroizing::new(std::mem::take(&mut *self.raw));
        let sent = std::mem::take(&mut self.sent);
        // 放出原始的一段；已经放出过的不再放。
        let pass = |from: usize, to: usize, out: &mut dyn FnMut(&[u8])| {
            if to > from.max(sent) {
                out(&raw[from.max(sent)..to]);
            }
        };
        let (view, at) = unfold(&raw);
        let held = if eof { 0 } else { self.patterns.held(&view) };
        let cut = view.len() - held;
        let mut pos = 0;
        for (start, end) in self.patterns.find(&view, cut) {
            let (first, last) = (at[start], at[end - 1]);
            if last - first == end - 1 - start {
                continue;
            }
            pass(pos, first, out);
            pos = first;
            // 每一行里的那一段换掉，段与段之间的换行和缩进照原样。
            let mut k = start;
            while k < end {
                let from = at[k];
                while k + 1 < end && at[k + 1] == at[k] + 1 {
                    k += 1;
                }
                pass(pos, from, out);
                pos = at[k] + 1;
                if pos > sent {
                    out(REDACTED);
                }
                k += 1;
            }
        }
        if held == 0 {
            pass(pos, raw.len(), out);
            return;
        }
        let from = at[cut].max(pos);
        let line_ended = raw[at[view.len() - 1]..]
            .iter()
            .any(|b| b"\r\n".contains(b));
        let to = if line_ended && held < HOLD_MIN {
            raw.len()
        } else {
            from
        };
        pass(pos, to, out);
        self.raw.extend_from_slice(&raw[from..]);
        self.sent = to.max(sent) - from;
    }
}
