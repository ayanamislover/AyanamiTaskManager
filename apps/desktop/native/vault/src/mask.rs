//! 遮罩（规格 §6.8）：运行输出进输出环之前的三段处理。
//!
//! 1. **匹配**（跨行界）：对字节流做最左最长替换，每个匹配换成 `[REDACTED]`；结果与「整个流一次读完再替换」相同，
//!    不按行界、也不按管道每次读到的分段切。流式做法（§6.8 的 `d`）：待定区末尾最长的、同时是某个模式**真前缀**的
//!    后缀扣住（它还可能长成一个匹配，或把一个已找到的匹配延长）；它之前开始的匹配不可能再变长、也不可能被更靠左的
//!    匹配取代，定案放出。所以最多扣住「最长模式长度 − 1」个字节，通常远少于此；EOF 时全部定案。
//! 2. **行长保护**（替换之后）：LF、CR 都是行界（单独的 CR 也算，CRLF 是两个行界）。一行超过 `LINE_MAX` → 放出
//!    `[输出行超限，已隐藏]` 加行界，丢掉到下一个行界为止的内容；EOF 时剩余部分照同样规则放出（不加行界）。
//! 3. **解码**：按 UTF-8 解码，非法序列换 U+FFFD。
//!
//! 扣住的字节只在这里的内存里（会清零），不进任何缓冲、日志或诊断。
//! 不承诺（ADR-020 不承诺 1）：值被拆在 stdout 与 stderr 两条流里、被程序改写时不遮。

use aho_corasick::{AhoCorasick, MatchKind};
use std::sync::Arc;
use zeroize::Zeroizing;

use crate::enc::enc;
use crate::limits::{LINE_MAX, MASK_MIN};

pub const REDACTED: &[u8] = b"[REDACTED]";
pub const LINE_HIDDEN: &[u8] = "[输出行超限，已隐藏]".as_bytes();

/// 键长：长模式只把开头这么多字节放进自动机，命中后再逐字节核对整条模式。
pub const KEY_LEN: usize = 32;

/// 一次运行注入的全部值的模式集合 `M`（§6.8）。stdout 与 stderr 共用。
///
/// 匹配语义是最左最长（与「整个流一次读完、用最左最长的 Aho–Corasick 自动机替换」逐字节相同，用例以它为参照）。
/// 实现上自动机只装每条模式的前 [`KEY_LEN`] 字节（短模式整条），找出全部（可重叠的）键命中，再按起点从左到右、
/// 在同一起点取核对通过的最长模式。原因是内存：值到 `FILE_MAX` 时，连同编码片段模式总量约 32 MiB，整条装进
/// 自动机实测约 440 MiB；只装键时自动机只有几十 KiB，内存主要是模式本身（会清零）。
pub struct Patterns {
    keys: Option<AhoCorasick>,
    /// 键 → 以它开头的模式（`sorted` 的下标）。
    by_key: Vec<Vec<usize>>,
    longest: usize,
    /// 按字节序排好、去重的模式（核对用；算 `d` 用：一个串是不是某个模式的真前缀）。离开作用域清零。
    sorted: Vec<Zeroizing<Vec<u8>>>,
}

/// §6.8 的模式集合 `M`：每个值的原文；长度 ≥ `MASK_MIN` 的值的编码片段中长度 ≥ `MASK_MIN` 的；按 CR、LF 切开后
/// 长度 ≥ `MASK_MIN` 的行。按字节序排好、去重。
pub fn pattern_set(values: &[&[u8]]) -> Vec<Zeroizing<Vec<u8>>> {
    let mut set: Vec<Zeroizing<Vec<u8>>> = Vec::new();
    for v in values {
        if !v.is_empty() {
            set.push(Zeroizing::new(v.to_vec()));
        }
        if v.len() >= MASK_MIN {
            for piece in enc(v) {
                let piece = Zeroizing::new(piece);
                if piece.len() >= MASK_MIN {
                    set.push(Zeroizing::new(piece.to_vec()));
                }
            }
        }
        for line in v.split(|&b| b == b'\n' || b == b'\r') {
            if line.len() >= MASK_MIN {
                set.push(Zeroizing::new(line.to_vec()));
            }
        }
    }
    sorted_set(set)
}

fn sorted_set(mut set: Vec<Zeroizing<Vec<u8>>>) -> Vec<Zeroizing<Vec<u8>>> {
    set.sort_unstable_by(|a, b| a.as_slice().cmp(b.as_slice()));
    set.dedup_by(|a, b| a.as_slice() == b.as_slice());
    set
}

/// 折行后的一段至少这么长才遮：再短就会误伤普通输出。
pub const PIECE_MIN: usize = 16;
/// 只给这个长度以内的模式加片段：前缀与后缀的总字节数随长度的平方增长。
const PIECE_OF_MAX: usize = 1024;

/// 一条模式被折行切开后会剩下的样子：够长的前缀、够长的后缀，和落在中间的每一段 [`PIECE_MIN`] 字节。
fn pieces(pattern: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let n = pattern.len();
    if !(PIECE_MIN + 8..=PIECE_OF_MAX).contains(&n) || pattern.iter().any(|b| b"\r\n".contains(b)) {
        return Vec::new();
    }
    (PIECE_MIN..n)
        .map(|end| 0..end)
        .chain((1..=n - PIECE_MIN).map(|start| start..n))
        .chain((1..n - PIECE_MIN).map(|start| start..start + PIECE_MIN))
        .map(|range| Zeroizing::new(pattern[range].to_vec()))
        .collect()
}

impl Patterns {
    /// `values`：运行注入的全部值（env 与 file 的字节）。
    pub fn build(values: &[&[u8]]) -> std::io::Result<Arc<Self>> {
        Self::with_key_len(values, KEY_LEN)
    }

    /// 同 [`Patterns::build`]，被折行切开的值也遮：Windows PowerShell 5.1 的报错、`base64`、`Format-List` 会按终端
    /// 宽度在值中间插进换行和缩进，整条的模式就对不上了。每一行里剩下的不会超过 `PIECE_MIN - 1` 个字节。
    pub fn build_wrapped(values: &[&[u8]]) -> std::io::Result<Arc<Self>> {
        let mut set = pattern_set(values);
        let more: Vec<_> = set.iter().flat_map(|p| pieces(p)).collect();
        set.extend(more);
        Self::from_set(sorted_set(set), KEY_LEN)
    }

    /// 同 [`Patterns::build`]，键长可换（用例用很短的键，把「键命中、整条核对不过」的路径压满）。
    #[doc(hidden)]
    pub fn with_key_len(values: &[&[u8]], key_len: usize) -> std::io::Result<Arc<Self>> {
        Self::from_set(pattern_set(values), key_len)
    }

    /// `sorted` 已经排好、去重。
    fn from_set(sorted: Vec<Zeroizing<Vec<u8>>>, key_len: usize) -> std::io::Result<Arc<Self>> {
        let longest = sorted.iter().map(|p| p.len()).max().unwrap_or(0);
        let key_len = key_len.max(1);
        // 排好序的模式里，开头相同的键相邻：相邻比较就能去重。
        let mut keys: Vec<&[u8]> = Vec::new();
        let mut by_key: Vec<Vec<usize>> = Vec::new();
        for (i, p) in sorted.iter().enumerate() {
            let key = &p[..p.len().min(key_len)];
            if keys.last() == Some(&key) {
                by_key.last_mut().expect("a key per group").push(i);
            } else {
                keys.push(key);
                by_key.push(vec![i]);
            }
        }
        let ac = if keys.is_empty() {
            None
        } else {
            Some(
                AhoCorasick::builder()
                    .match_kind(MatchKind::Standard)
                    .build(&keys)
                    .map_err(std::io::Error::other)?,
            )
        };
        drop(keys);
        Ok(Arc::new(Self {
            keys: ac,
            by_key,
            longest,
            sorted,
        }))
    }

    /// `s` 是某个模式的真前缀（还能再长）。比 `s` 大的串里，以 `s` 开头的排在最前面。
    fn extends(&self, s: &[u8]) -> bool {
        let i = self.sorted.partition_point(|p| p.as_slice() <= s);
        self.sorted.get(i).is_some_and(|p| p.starts_with(s))
    }

    /// §6.8 的 `d`：`bytes` 末尾最长的、同时是某个模式真前缀的后缀长度。
    fn held(&self, bytes: &[u8]) -> usize {
        let window = bytes.len().min(self.longest.saturating_sub(1));
        (1..=window)
            .rev()
            .find(|&k| self.extends(&bytes[bytes.len() - k..]))
            .unwrap_or(0)
    }

    /// `bytes` 里起点在 `[from, cut)` 的、不重叠的最左最长匹配（起点、终点）。调用方保证起点在 `cut` 之前的匹配
    /// 都完整地在 `bytes` 里（`cut` 之后是扣住的后缀）。
    fn matches(&self, ac: &AhoCorasick, bytes: &[u8], cut: usize) -> Vec<(usize, usize)> {
        let mut hits: Vec<(usize, usize)> = ac
            .find_overlapping_iter(bytes)
            .filter(|m| m.start() < cut)
            .flat_map(|m| {
                self.by_key[m.pattern().as_usize()]
                    .iter()
                    .filter_map(move |&i| {
                        let p = &self.sorted[i];
                        let end = m.start() + p.len();
                        (bytes.get(m.start()..end) == Some(p.as_slice()))
                            .then_some((m.start(), end))
                    })
            })
            .collect();
        // 同一起点取最长：按起点升序、终点降序排，每个起点只看第一条。
        hits.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut out = Vec::new();
        let mut pos = 0;
        for (start, end) in hits {
            if start >= pos {
                out.push((start, end));
                pos = end;
            }
        }
        out
    }

    /// 模式里最长的长度。
    pub fn longest(&self) -> usize {
        self.longest
    }

    /// 自动机与模式表占的堆内存（字节；量测用）。
    pub fn memory_usage(&self) -> usize {
        self.keys.as_ref().map_or(0, AhoCorasick::memory_usage)
            + self.sorted.iter().map(|p| p.capacity()).sum::<usize>()
    }
}

/// 只做第 1 段（替换）的遮罩器：其余字节原样放出，不按行切、不解码（`inject`）。
pub struct ByteMasker {
    patterns: Arc<Patterns>,
    pending: Zeroizing<Vec<u8>>,
}

impl ByteMasker {
    pub fn new(patterns: Arc<Patterns>) -> Self {
        Self {
            patterns,
            pending: Zeroizing::new(Vec::new()),
        }
    }

    pub fn feed(&mut self, bytes: &[u8], out: &mut dyn FnMut(&[u8])) {
        self.pending.extend_from_slice(bytes);
        replace(&self.patterns, &mut self.pending, false, out);
    }

    pub fn finish(&mut self, out: &mut dyn FnMut(&[u8])) {
        replace(&self.patterns, &mut self.pending, true, out);
    }
}

/// 第 1 段：把 `pending` 里能定案的部分替换后放出，还可能长成匹配的尾巴留着。
fn replace(
    patterns: &Patterns,
    pending: &mut Zeroizing<Vec<u8>>,
    eof: bool,
    out: &mut dyn FnMut(&[u8]),
) {
    let Some(ac) = patterns.keys.as_ref() else {
        let all = Zeroizing::new(std::mem::take(&mut **pending));
        if !all.is_empty() {
            out(&all);
        }
        return;
    };
    let hold = if eof { 0 } else { patterns.held(pending) };
    let cut = pending.len() - hold;
    if cut == 0 {
        return;
    }
    let taken = Zeroizing::new(std::mem::take(&mut **pending));
    let mut pos = 0;
    for (start, end) in patterns.matches(ac, &taken, cut) {
        out(&taken[pos..start]);
        out(REDACTED);
        pos = end;
    }
    if pos < cut {
        out(&taken[pos..cut]);
        pos = cut;
    }
    pending.extend_from_slice(&taken[pos..]);
}

/// 一条输出流的遮罩器（stdout、stderr 各一个）。
pub struct Masker {
    patterns: Arc<Patterns>,
    /// 第 1 段待定的字节（起点总是批处理扫描的一个重新开始点）。
    pending: Zeroizing<Vec<u8>>,
    /// 第 2 段当前行（替换之后）。
    line: Zeroizing<Vec<u8>>,
    over: bool,
    /// 第 3 段没解完的 UTF-8 尾巴（至多 3 字节）。
    utf8: Vec<u8>,
}

impl Masker {
    pub fn new(patterns: Arc<Patterns>) -> Self {
        Self {
            patterns,
            pending: Zeroizing::new(Vec::new()),
            line: Zeroizing::new(Vec::new()),
            over: false,
            utf8: Vec::new(),
        }
    }

    /// 读到的一段原始输出；放出的文本交给 `out`。
    pub fn feed(&mut self, bytes: &[u8], out: &mut dyn FnMut(&str)) {
        self.pending.extend_from_slice(bytes);
        self.stage1(false, out);
    }

    /// EOF（或主进程退出后的宽限期结束）：全部定案放出。
    pub fn finish(&mut self, out: &mut dyn FnMut(&str)) {
        self.stage1(true, out);
        if self.over {
            self.decode(LINE_HIDDEN, out);
        } else if !self.line.is_empty() {
            let line = std::mem::take(&mut *self.line);
            self.decode(&line, out);
            let _ = Zeroizing::new(line);
        }
        self.over = false;
        if !self.utf8.is_empty() {
            let tail = std::mem::take(&mut self.utf8);
            out(&String::from_utf8_lossy(&tail));
        }
    }

    fn stage1(&mut self, eof: bool, out: &mut dyn FnMut(&str)) {
        let patterns = self.patterns.clone();
        let mut pending = std::mem::take(&mut self.pending);
        replace(&patterns, &mut pending, eof, &mut |bytes| {
            self.stage2(bytes, out)
        });
        self.pending = pending;
    }

    fn stage2(&mut self, bytes: &[u8], out: &mut dyn FnMut(&str)) {
        let mut rest = bytes;
        while !rest.is_empty() {
            match rest.iter().position(|&b| b == b'\n' || b == b'\r') {
                Some(i) => {
                    self.take_line_bytes(&rest[..i]);
                    if self.over {
                        self.decode(LINE_HIDDEN, out);
                    } else {
                        let line = std::mem::take(&mut *self.line);
                        self.decode(&line, out);
                        let _ = Zeroizing::new(line);
                    }
                    self.over = false;
                    self.decode(&rest[i..=i], out);
                    rest = &rest[i + 1..];
                }
                None => {
                    self.take_line_bytes(rest);
                    rest = &[];
                }
            }
        }
    }

    fn take_line_bytes(&mut self, bytes: &[u8]) {
        if self.over {
            return;
        }
        self.line.extend_from_slice(bytes);
        if self.line.len() > LINE_MAX {
            self.over = true;
            let line = std::mem::take(&mut *self.line);
            let _ = Zeroizing::new(line);
        }
    }

    fn decode(&mut self, bytes: &[u8], out: &mut dyn FnMut(&str)) {
        let mut data = std::mem::take(&mut self.utf8);
        data.extend_from_slice(bytes);
        let mut rest = data.as_slice();
        let mut text = String::new();
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    text.push_str(s);
                    break;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    // SAFETY 等价：前 good 字节已验证。
                    text.push_str(std::str::from_utf8(&rest[..good]).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            text.push('\u{fffd}');
                            rest = &rest[good + n..];
                        }
                        None => {
                            self.utf8 = rest[good..].to_vec();
                            break;
                        }
                    }
                }
            }
        }
        if !text.is_empty() {
            out(&text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(p: Arc<Patterns>, chunks: &[&[u8]]) -> String {
        let mut m = Masker::new(p);
        let mut out = String::new();
        for c in chunks {
            m.feed(c, &mut |s| out.push_str(s));
        }
        m.finish(&mut |s| out.push_str(s));
        out
    }

    fn run(values: &[&[u8]], chunks: &[&[u8]]) -> String {
        run_with(Patterns::build(values).unwrap(), chunks)
    }

    /// 参照：整个流一次读完，用整条模式建的最左最长自动机替换，再过第 2、3 段（空模式的遮罩器只做这两段）。
    fn oracle(values: &[&[u8]], input: &[u8]) -> String {
        let set = pattern_set(values);
        let replaced = if set.is_empty() {
            input.to_vec()
        } else {
            AhoCorasick::builder()
                .match_kind(MatchKind::LeftmostLongest)
                .build(set.iter().map(|p| p.as_slice()))
                .unwrap()
                .replace_all_bytes(input, &vec![REDACTED; set.len()])
        };
        run(&[], &[&replaced])
    }

    fn every_split(values: &[&[u8]], input: &[u8], expected: &str) {
        assert_eq!(oracle(values, input), expected, "oracle");
        for key_len in [KEY_LEN, 1, 2, 3] {
            let p = || Patterns::with_key_len(values, key_len).unwrap();
            assert_eq!(run_with(p(), &[input]), expected, "whole, key {key_len}");
            for i in 0..=input.len() {
                assert_eq!(
                    run_with(p(), &[&input[..i], &input[i..]]),
                    expected,
                    "split at {i}, key {key_len}"
                );
            }
            let bytes: Vec<&[u8]> = input.chunks(1).collect();
            assert_eq!(
                run_with(p(), &bytes),
                expected,
                "byte by byte, key {key_len}"
            );
        }
    }

    #[test]
    fn values_split_across_reads_overlapping_and_adjacent() {
        every_split(&[b"hunter2"], b"pw=hunter2!\n", "pw=[REDACTED]!\n");
        // 两个值重叠：最左最长。
        every_split(&[b"abcdef", b"defghi"], b"xabcdefghiy", "x[REDACTED]ghiy");
        // 相邻。
        every_split(
            &[b"abcdef", b"ghijkl"],
            b"abcdefghijkl",
            "[REDACTED][REDACTED]",
        );
        // 值后面紧跟一个与它共享前缀的较长输出。
        every_split(
            &[b"secret", b"secretXYZlong"],
            b"secretXYZ",
            "[REDACTED]XYZ",
        );
        every_split(
            &[b"secret", b"secretXYZlong"],
            b"secretXYZlong!",
            "[REDACTED]!",
        );
        // EOF 正好停在某个模式的前缀上。
        every_split(&[b"secret-value"], b"tail secret-val", "tail secret-val");
    }

    #[test]
    fn multi_line_crlf_and_lone_cr_values() {
        // 各行都短于 MASK_MIN 的多行值：整体输出被遮。
        every_split(&[b"ab\ncd\nef"], b"[ab\ncd\nef]", "[[REDACTED]]");
        every_split(
            &[b"line-one\r\nline-two"],
            b">line-one\r\nline-two<",
            ">[REDACTED]<",
        );
        every_split(
            &[b"only\rcarriage"],
            b"x only\rcarriage y",
            "x [REDACTED] y",
        );
        // 多行值的长行单独出现也遮。
        every_split(
            &[b"first-line\nsecond-line"],
            b"second-line\n",
            "[REDACTED]\n",
        );
    }

    #[test]
    fn encodings_and_short_values() {
        let v = "sk-t€st/+?é".as_bytes();
        let out = run(
            &[v],
            &[b"b64=c2stdOKCrHN0Lys_w6= hex=736B2D74E282AC73742F2B3FC3A9"],
        );
        assert_eq!(out, "b64=[REDACTED]= hex=[REDACTED]");
        // 短于 MASK_MIN 的值只遮原文。
        assert_eq!(
            run(&[b"abc"], &[b"abc YWJj 616263"]),
            "[REDACTED] YWJj 616263"
        );
    }

    #[test]
    fn long_lines_are_hidden_after_replacement() {
        let mut long = vec![b'x'; LINE_MAX + 1];
        long.extend_from_slice(b"secret!");
        long.extend_from_slice(b"\nnext\r\n");
        let out = run(&[b"secret!"], &[&long]);
        assert_eq!(out, "[输出行超限，已隐藏]\nnext\r\n");
        // 替换之后正好 LINE_MAX：不隐藏。
        let mut exact = vec![b'y'; LINE_MAX - REDACTED.len()];
        exact.extend_from_slice(b"secret!");
        let out = run(&[b"secret!"], &[&exact]);
        assert_eq!(out.len(), LINE_MAX);
        // EOF 时超长的剩余部分同样隐藏（不加行界）。
        let out = run(&[], &[&vec![b'z'; LINE_MAX + 5]]);
        assert_eq!(out, "[输出行超限，已隐藏]");
    }

    #[test]
    fn invalid_utf8_becomes_replacement_and_split_chars_survive() {
        assert_eq!(run(&[], &[b"a\xffb"]), "a\u{fffd}b");
        let s = "中文".as_bytes();
        assert_eq!(run(&[], &[&s[..1], &s[1..4], &s[4..]]), "中文");
        assert_eq!(run(&[], &[&s[..2]]), "\u{fffd}");
    }

    /// 只扣住还可能长成匹配的后缀：与任何模式都不沾边的输出立即放出，不等 EOF。
    #[test]
    fn only_a_possible_prefix_is_held_back() {
        let p = Patterns::build(&[b"secret-value-that-is-long"]).unwrap();
        let mut m = Masker::new(p);
        let mut out = String::new();
        // 第 2 段按整行放出（要先知道这一行会不会超过 LINE_MAX）；第 1 段只扣住末尾的 "sec"。
        m.feed(b"build ok\nsec", &mut |s| out.push_str(s));
        assert_eq!(out, "build ok\n");
        m.feed(b"ond\n", &mut |s| out.push_str(s));
        assert_eq!(out, "build ok\nsecond\n");
    }

    proptest::proptest! {
        /// 任意切分、任意键长都与参照（一次读完、整条模式的最左最长替换）相同。小字母表逼出重叠、相邻、共享前缀
        /// 与 EOF 停在前缀上。
        #[test]
        fn any_split_equals_the_whole(
            values in proptest::collection::vec(proptest::collection::vec(proptest::sample::select(b"ab\n".to_vec()), 1..9), 1..4),
            input in proptest::collection::vec(proptest::sample::select(b"ab\nc".to_vec()), 0..60),
            cuts in proptest::collection::vec(0usize..60, 0..6),
            key_len in 1usize..5,
        ) {
            let refs: Vec<&[u8]> = values.iter().map(Vec::as_slice).collect();
            let expected = oracle(&refs, &input);
            let mut cuts: Vec<usize> = cuts.into_iter().filter(|&c| c <= input.len()).collect();
            cuts.sort_unstable();
            let mut chunks: Vec<&[u8]> = Vec::new();
            let mut at = 0;
            for c in cuts {
                chunks.push(&input[at..c]);
                at = c;
            }
            chunks.push(&input[at..]);
            proptest::prop_assert_eq!(run_with(Patterns::with_key_len(&refs, key_len).unwrap(), &chunks), expected);
        }
    }

    /// 值到 `FILE_MAX`：模式总量约 16 倍于值，自动机只装键，内存留在预算里；值的 hex 整段出现时照样遮住。
    #[test]
    fn a_file_max_value_stays_within_a_memory_budget() {
        let mut x: u32 = 0x2545_f491;
        let v: Vec<u8> = (0..crate::limits::FILE_MAX)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let p = Patterns::build(&[&v]).unwrap();
        assert!(
            p.memory_usage() < 32 * crate::limits::FILE_MAX,
            "{} bytes",
            p.memory_usage()
        );
        let hex: Vec<u8> = v
            .iter()
            .flat_map(|b| format!("{b:02x}").into_bytes())
            .collect();
        let mut input = b"x=".to_vec();
        input.extend_from_slice(&hex);
        input.extend_from_slice(b"\n");
        assert_eq!(
            run_with(p, &[&input[..100_000], &input[100_000..]]),
            "x=[REDACTED]\n"
        );
    }

    /// 已知不遮的情形（不承诺 1）写成「预期不遮」，防止文档夸大。
    #[test]
    fn known_misses_are_documented() {
        // 被程序改写（逐字插入别的字符）。
        assert_eq!(run(&[b"hunter2"], &[b"h-u-n-t-e-r-2"]), "h-u-n-t-e-r-2");
    }
}
