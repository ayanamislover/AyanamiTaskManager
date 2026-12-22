//! `atm secret run` 的输出遮罩：命令打印出来的值换成 `[REDACTED]`，其余字节原样放出，不按行切、不解码。
//!
//! 值有两种样子，都找**整条**，不拿片段去碰运气（保存的网址和日志里别的网址会有相同的开头）：
//!
//! - **原样**：逐字节相同。
//! - **折了行**（ATM-T-1323）：Windows PowerShell 5.1 的报错、`base64`、`Format-List` 按终端宽度在长值中间插进换行
//!   和缩进，折行处原有的空格可能还在、也可能没了。两边都去掉空白再比，而且中间真的有换行才算；换掉的是每一行里的
//!   那一段，换行和缩进照原样放出。
//!
//! 两种在同一份缓冲里一起找，被任何一条命中的字节都遮掉（重叠的并成一段）：分成两道先后做，前一道会把后一道要找的
//! 值拆散。还可能长成一条的尾巴先扣住。一行刚好以值的开头结尾、对上不到 [`HOLD_MIN`] 个字节时照常放出，免得普通
//! 命令的最后一行出不来；放出的那几个字节仍记着，后面接上了，余下的照样遮掉。

use std::sync::Arc;

use zeroize::Zeroizing;

use crate::mask::{Patterns, REDACTED};

/// 去掉空白后至少这么长的值才按折行找：太短的，两行普通文字接起来就可能碰巧一样。
const FOLD_MIN: usize = 12;
/// 换行之前至少对上这么多字节，才把这一行扣住等下一行。
pub const HOLD_MIN: usize = 8;
/// 折行处的空白不会比这更长：更长的当成别的内容，扣住的字节因此有上限。
const GAP_MAX: usize = 1024;

/// 一次运行注入的全部值。stdout 与 stderr 共用。
pub struct Values {
    exact: Arc<Patterns>,
    folded: Arc<Patterns>,
}

impl Values {
    pub fn new(values: &[&[u8]]) -> std::io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            exact: Patterns::build(values)?,
            folded: Patterns::build_unspaced(values, FOLD_MIN)?,
        }))
    }
}

pub struct FoldMasker {
    values: Arc<Values>,
    /// 还没定案的原始字节；开头的 `sent` 个已经放出（或已经换成 `[REDACTED]`），留着只为了和后面的接起来比。
    raw: Zeroizing<Vec<u8>>,
    sent: usize,
}

fn blank(b: u8) -> bool {
    b" \t\r\n".contains(&b)
}

fn breaks(bytes: &[u8]) -> bool {
    bytes.iter().any(|b| b"\r\n".contains(b))
}

/// 去掉空白之后的字节，以及每个字节原来的位置。太长的空白留一个换行占位：模式里没有空白，接不过去。
fn unspaced(raw: &[u8]) -> (Zeroizing<Vec<u8>>, Vec<usize>) {
    let mut view = Zeroizing::new(Vec::with_capacity(raw.len()));
    let mut at = Vec::with_capacity(raw.len());
    let mut gap = 0;
    for (i, b) in raw.iter().enumerate() {
        gap = if blank(*b) { gap + 1 } else { 0 };
        if gap == 0 || gap == GAP_MAX + 1 {
            view.push(if gap == 0 { *b } else { b'\n' });
            at.push(i);
        }
    }
    (view, at)
}

impl FoldMasker {
    pub fn new(values: Arc<Values>) -> Self {
        Self {
            values,
            raw: Zeroizing::new(Vec::new()),
            sent: 0,
        }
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
        let (view, at) = unspaced(&raw);
        let Values { exact, folded } = &*self.values;

        // 从 `cut` 起的字节还可能长成一条值；起点在它之前的命中不会再变。
        let exact_cut = raw.len() - if eof { 0 } else { exact.held(&raw) };
        let held = if eof { 0 } else { folded.held(&view) };
        let fold_cut = at.get(view.len() - held).copied().unwrap_or(raw.len());
        let cut = exact_cut.min(fold_cut);

        // 要换掉的段。
        let mut hidden = exact.hits(&raw, cut);
        for (start, end) in folded.hits(&view, view.len() - held) {
            let at = &at[start..end];
            if at[0] >= cut || !breaks(&raw[at[0]..at[at.len() - 1]]) {
                continue;
            }
            let mut from = at[0];
            for pair in at.windows(2) {
                if breaks(&raw[pair[0]..pair[1]]) {
                    hidden.push((from, pair[0] + 1));
                    from = pair[1];
                }
            }
            hidden.push((from, at[at.len() - 1] + 1));
        }
        hidden.sort_unstable();

        // 这一轮放到哪里为止。
        let mut until = hidden.iter().map(|h| h.1).fold(cut, usize::max);
        if fold_cut < exact_cut
            && held < HOLD_MIN
            && breaks(&raw[at[view.len() - 1]..])
            && exact.hits(&raw, exact_cut).iter().all(|h| h.0 < cut)
        {
            until = until.max(exact_cut);
        }

        let mut pos = sent;
        let mut hidden = hidden.into_iter().peekable();
        while let Some((start, mut end)) = hidden.next() {
            while let Some((_, more)) = hidden.next_if(|h| h.0 < end) {
                end = end.max(more);
            }
            if end <= pos {
                continue;
            }
            if start > pos {
                out(&raw[pos..start]);
            }
            out(REDACTED);
            pos = end;
        }
        if until > pos {
            out(&raw[pos..until]);
            pos = until;
        }
        self.raw.extend_from_slice(&raw[cut..]);
        self.sent = pos - cut;
    }
}
