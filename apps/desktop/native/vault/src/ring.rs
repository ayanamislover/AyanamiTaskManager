//! 运行的输出环形缓冲（规格 §6.7「输出缓冲」）：存遮罩并解码之后的 UTF-8 文本；每次写入推进全局字节偏移；满了从
//! 头部按整个 UTF-8 字符淘汰，所以「环起点」总在字符边界上。

use std::collections::VecDeque;

/// 一次读取的结果（§6.7 的表）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub text: String,
    /// 本次实际交付的末尾（不是当前末尾）。
    pub next: u64,
    /// `max(0, 环起点 − since)`。
    pub dropped: u64,
    /// 还有没交付的（`next` 小于当前末尾）。
    pub truncated: bool,
}

/// `since` 大于当前末尾。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SinceAhead;

pub struct Ring {
    buf: VecDeque<u8>,
    cap: usize,
    end: u64,
}

fn is_continuation(b: u8) -> bool {
    b & 0xc0 == 0x80
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: VecDeque::new(),
            cap,
            end: 0,
        }
    }

    /// 当前末尾（写入过的全部字节数）。
    pub fn end(&self) -> u64 {
        self.end
    }

    /// 环起点。
    pub fn start(&self) -> u64 {
        self.end - self.buf.len() as u64
    }

    pub fn push(&mut self, text: &str) {
        self.buf.extend(text.as_bytes());
        self.end += text.len() as u64;
        // 从头部按整个字符淘汰。
        while self.buf.len() > self.cap {
            self.buf.pop_front();
            while self.buf.front().is_some_and(|&b| is_continuation(b)) {
                self.buf.pop_front();
            }
        }
    }

    /// 读 `[since, …)`，至多 `limit` 字节（`None` 不限）。
    pub fn read(&self, since: u64, limit: Option<usize>) -> Result<Chunk, SinceAhead> {
        if since > self.end {
            return Err(SinceAhead);
        }
        let start = self.start();
        let at = |offset: u64| self.buf[(offset - start) as usize];
        let mut from = since.max(start);
        while from < self.end && is_continuation(at(from)) {
            from += 1;
        }
        let mut end = limit.map_or(self.end, |l| self.end.min(from + l as u64));
        while end > from && end < self.end && is_continuation(at(end)) {
            end -= 1;
        }
        let bytes: Vec<u8> = self
            .buf
            .range((from - start) as usize..(end - start) as usize)
            .copied()
            .collect();
        Ok(Chunk {
            text: String::from_utf8(bytes).unwrap_or_default(),
            next: end,
            dropped: start.saturating_sub(since),
            truncated: end < self.end,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_eviction_and_boundaries() {
        let mut r = Ring::new(8);
        r.push("ab");
        assert_eq!(r.read(0, None).unwrap().text, "ab");
        r.push("中文x"); // 2 + 3 + 3 + 1 = 9 > 8：淘汰 "a"
        assert_eq!((r.start(), r.end()), (1, 9));
        let c = r.read(0, None).unwrap();
        assert_eq!(
            (c.text.as_str(), c.next, c.dropped, c.truncated),
            ("b中文x", 9, 1, false)
        );
        r.push("é"); // 11 字节：淘汰 "b" 与整个「中」
        assert_eq!(r.start(), 5);
        // since 落在字符中间：取下一个字符边界。
        assert_eq!(r.read(6, None).unwrap().text, "x\u{e9}");
        // 上限截在字符中间：退回边界。
        let c = r.read(5, Some(4)).unwrap();
        assert_eq!((c.text.as_str(), c.next, c.truncated), ("文x", 9, true));
        let c = r.read(5, Some(2)).unwrap();
        assert_eq!((c.text.as_str(), c.next), ("", 5));
        assert_eq!(r.read(12, None), Err(SinceAhead));
        assert_eq!(r.read(11, None).unwrap().text, "");
    }
}
