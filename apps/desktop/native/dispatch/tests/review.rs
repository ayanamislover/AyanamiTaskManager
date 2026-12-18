//! 评审派单的提示词与报告解析（ATM-T-1286）。提示词与 codex-peer 原型逐字一致；解析覆盖固定格式、几种旧写法、
//! 回顾行、代码块、链接与「——非阻塞」尾巴，以及结论与发现对不上时取更严的一边。

use atm_dispatch::review_prompt::{ReviewBrief, render};
use atm_dispatch::review_report::{Format, Submit, Verdict, analyze, parse_verdict};

/// codex-peer `buildPrompt` 的输出原文（第 1 轮 HIGH、第 3 轮 NORMAL 增量）。
const ROUND_1: &str = r#"你是独立评审方（peer review），审查「ATM-T-1291」第 1 轮。请用简体中文审查。

## 使用场景与风险等级（按此判阻塞）
- 场景：两台电脑之间同步加密密钥库
- 风险等级：HIGH。验证强度：主路径逐项核对；安全相关（凭据与密钥、权限与鉴权、输入校验、删除与迁移、可回退性）逐条核对并引用文件:行号；无法静态确认的写明证据缺口，不要推定为安全。
- **阻塞（P1）**：在上述场景下、对被审代码的最终状态可达，且会导致错误结果、数据丢失、无法回退或功能不可用。需要外部恶意破坏或极端并发时序才能触发的、纯属守卫或测试强度不足的、措辞与文档表述类的，判 P2/P3。
- **审查范围**：`git diff origin/main HEAD` 的全部改动。

## 本轮说明
密钥库上云最小实现。
先看 desk_vault.rs。

## 边界（必须遵守）
- 只读审查：不修改文件、不提交、不运行会写文件的命令（不跑构建或测试；可以读代码、git log/diff/grep）。
- 不要读取：**/runtime/local.token、**/daemon.json、**/sync/secrets*.json、**/initial-token.txt、**/tokens.json、.local/android/**、*.jks、keystore.properties，%LOCALAPPDATA%\AyanamiTaskManager* 下的任何东西，以及任何真实密钥或 keyring 文件。
- 先写一段「暂定总结论」再展开（中途被打断时，这一段就是保底结论）。

## 输出
完整报告作为最终回答（Markdown），格式固定：
1. 第一行只写「结论：APPROVED」或「结论：CHANGES_REQUESTED」。没有 P1 → APPROVED（非阻塞发现列为跟进）；有 P1 → CHANGES_REQUESTED。
2. 紧接着写「暂定总结论」一段。
3. 每个发现项的标题单独一行，固定写成 `**<ID> · P<n> · <类别>：<标题>**`，例如 `**R1-1 · P2 · correctness：……**`。ID 用 R1-<序号>；类别取一个词（correctness、regression、compat、security、test、docs 等）；标题一句话。依据（文件:行号）与修改方向写在标题下面。
4. 复核上一轮阻塞项、引用旧发现时，不要用第 3 条的标题格式，写成普通段落（如「上一轮 R1-1：已解决」），以免被当成本轮新发现。
5. 没有任何发现时写「无发现」。
"#;
const ROUND_3: &str = r#"你是独立评审方（peer review），审查「ATM-T-1291」第 3 轮。请用简体中文审查。

## 使用场景与风险等级（按此判阻塞）
- 场景：场景
- 风险等级：NORMAL。验证强度：主路径逐项核对；对声明场景下可达的异常路径（失败、重试、回退、兼容旧数据）做抽查。
- **阻塞（P1）**：在上述场景下、对被审代码的最终状态可达，且会导致错误结果、数据丢失、无法回退或功能不可用。需要外部恶意破坏或极端并发时序才能触发的、纯属守卫或测试强度不足的、措辞与文档表述类的，判 P2/P3。
- **增量复核**：只审 `git diff 903ac555 HEAD` 与上一轮的阻塞项（上一轮报告：`output/peer-vault-sync-r2.md`）；其他新发现除非满足 P1 定义，一律列为跟进。

## 本轮说明
R2-1 已修。

## 边界（必须遵守）
- 只读审查：不修改文件、不提交、不运行会写文件的命令（不跑构建或测试；可以读代码、git log/diff/grep）。
- 不要读取：**/runtime/local.token、**/daemon.json、**/sync/secrets*.json、**/initial-token.txt、**/tokens.json、.local/android/**、*.jks、keystore.properties，%LOCALAPPDATA%\AyanamiTaskManager* 下的任何东西，以及任何真实密钥或 keyring 文件。
- 先写一段「暂定总结论」再展开（中途被打断时，这一段就是保底结论）。

## 输出
完整报告作为最终回答（Markdown），格式固定：
1. 第一行只写「结论：APPROVED」或「结论：CHANGES_REQUESTED」。没有 P1 → APPROVED（非阻塞发现列为跟进）；有 P1 → CHANGES_REQUESTED。
2. 紧接着写「暂定总结论」一段。
3. 每个发现项的标题单独一行，固定写成 `**<ID> · P<n> · <类别>：<标题>**`，例如 `**R3-1 · P2 · correctness：……**`。ID 用 R3-<序号>；类别取一个词（correctness、regression、compat、security、test、docs 等）；标题一句话。依据（文件:行号）与修改方向写在标题下面。
4. 复核上一轮阻塞项、引用旧发现时，不要用第 3 条的标题格式，写成普通段落（如「上一轮 R1-1：已解决」），以免被当成本轮新发现。
5. 没有任何发现时写「无发现」。
"#;

#[test]
fn the_prompt_matches_the_codex_peer_prototype_word_for_word() {
    let first = render(&ReviewBrief {
        task: "ATM-T-1291",
        round: 1,
        scenario: "两台电脑之间同步加密密钥库",
        risk: "HIGH",
        base: Some("origin/main"),
        head: None,
        previous_report: None,
        focus: "  密钥库上云最小实现。\n先看 desk_vault.rs。  ",
        extra_forbidden: &[],
    });
    assert_eq!(first, ROUND_1);
    let third = render(&ReviewBrief {
        task: "ATM-T-1291",
        round: 3,
        scenario: "场景",
        risk: "NORMAL",
        base: Some("903ac555"),
        head: None,
        previous_report: Some("output/peer-vault-sync-r2.md"),
        focus: "R2-1 已修。",
        extra_forbidden: &[],
    });
    assert_eq!(third, ROUND_3);
}

#[test]
fn unknown_risk_reads_as_normal_and_project_paths_join_the_forbidden_list() {
    let extra = vec!["secrets/**".to_owned(), "*.jks".to_owned(), "  ".to_owned()];
    let p = render(&ReviewBrief {
        task: "ATM-T-1",
        round: 0,
        scenario: "s",
        risk: "weird",
        base: None,
        head: None,
        previous_report: None,
        focus: "",
        extra_forbidden: &extra,
    });
    assert!(p.contains("审查「ATM-T-1」第 1 轮"), "{p}");
    assert!(p.contains("风险等级：NORMAL。"), "{p}");
    assert!(p.contains("本轮改动（见「本轮说明」） 的全部改动"), "{p}");
    assert!(p.contains("## 本轮说明\n（无）\n"), "{p}");
    assert!(p.contains("keystore.properties、secrets/**，"), "{p}");
    assert_eq!(p.matches("*.jks").count(), 1, "{p}");
    // 第 2 轮没有上一轮报告路径时不写空括号。
    let p2 = render(&ReviewBrief {
        round: 2,
        ..ReviewBrief {
            task: "ATM-T-1",
            round: 0,
            scenario: "s",
            risk: "LOW",
            base: Some("abc"),
            head: None,
            previous_report: None,
            focus: "f",
            extra_forbidden: &[],
        }
    });
    assert!(
        p2.contains("只审 `git diff abc HEAD` 与上一轮的阻塞项；"),
        "{p2}"
    );
    assert!(!p2.contains("git show"), "{p2}");
}

#[test]
fn a_bound_candidate_is_reviewed_by_commit_not_by_the_working_tree() {
    let brief = ReviewBrief {
        task: "ATM-T-9",
        round: 1,
        scenario: "s",
        risk: "NORMAL",
        base: Some("1111111"),
        head: Some("2222222"),
        previous_report: None,
        focus: "f",
        extra_forbidden: &[],
    };
    let p = render(&brief);
    assert!(p.contains("`git diff 1111111 2222222` 的全部改动"), "{p}");
    assert!(p.contains("读代码用 `git show 2222222:<路径>`"), "{p}");
    let only_head = render(&ReviewBrief {
        base: None,
        ..brief
    });
    assert!(
        only_head.contains("`git show 2222222` 的全部改动"),
        "{only_head}"
    );
}

#[test]
fn the_verdict_is_read_from_the_first_non_empty_line_only() {
    assert_eq!(
        parse_verdict("\u{feff}\n\n结论：APPROVED\n"),
        Some(Verdict::Approved)
    );
    assert_eq!(
        parse_verdict("# **结论: CHANGES_REQUESTED**"),
        Some(Verdict::ChangesRequested)
    );
    assert_eq!(
        parse_verdict("结论：APPROVED_WITH_FOLLOWUPS"),
        Some(Verdict::Approved)
    );
    // 复核标准的报告模板：第一行只写结论词。
    assert_eq!(
        parse_verdict("CHANGES_REQUESTED ← 第一行只写结论"),
        Some(Verdict::ChangesRequested)
    );
    assert_eq!(parse_verdict("结论：`APPROVED`"), Some(Verdict::Approved));
    // 没有定论的首行不能当成通过（peer R1-3）。
    for undecided in [
        "结论：APPROVED / CHANGES_REQUESTED",
        "结论：APPROVED？尚未完成审查",
        "结论：APPROVED123",
        "APPROVED ← 第一行只写结论",
        "结论：CHANGES_REQUESTED1",
    ] {
        assert_eq!(parse_verdict(undecided), None, "{undecided}");
    }
    assert_eq!(parse_verdict("结论：APPROVEDX"), None);
    assert_eq!(parse_verdict("结论：APPROVED_"), None);
    assert_eq!(parse_verdict("暂定总结论\n结论：APPROVED"), None);
    assert_eq!(parse_verdict("   \n"), None);
}

#[test]
fn fixed_format_findings_win_over_legacy_ones() {
    let report = "结论：CHANGES_REQUESTED\n\n\
暂定总结论：……\n\n\
**R2-1 · P1 · correctness：列表跨轮丢进度**\n\
依据 desk_vault.rs:120\n\
- **R2-2 · P2 · test：[断言](a.rs#L3)太弱——非阻塞，列为跟进。**\n\
### **R2-3 · P3 · docs：**  文档没写上限。后半句\n\
**P1-9：旧写法不该算进来**\n\
```\n**R2-9 · P1 · correctness：代码块里的不算**\n```\n\
**R2-1 · P1 · correctness：重复的同一条**\n\
上一轮 R1-1：已解决\n";
    let a = analyze(report);
    assert_eq!(a.verdict, Some(Verdict::ChangesRequested));
    assert_eq!(a.format, Format::Fixed);
    let got: Vec<(String, u8, String)> = a
        .findings
        .iter()
        .map(|f| (f.id.clone(), f.severity, f.title.clone()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("R2-1".into(), 1, "列表跨轮丢进度".into()),
            ("R2-2".into(), 2, "断言太弱".into()),
            ("R2-3".into(), 3, "文档没写上限".into()),
        ]
    );
    assert_eq!(a.findings[1].category.as_deref(), Some("test"));
    assert_eq!(a.counts(), [1, 1, 1]);
    assert_eq!(a.submit, Some(Submit::ChangesRequested));
    assert!(a.warnings.is_empty(), "{:?}", a.warnings);
}

#[test]
fn legacy_findings_are_read_when_there_is_no_fixed_one() {
    let report = "结论：APPROVED\n\n\
1. **R10-P2-01：** 重试上限写死。后面的解释\n\
2) **P3-1：日志措辞**\n\
+ **P2：缺一条用例**\n\
* **R10-P2-02：已解决，见 r9**\n\
**X-P4-1：等级不存在**\n\
**R1-P2：**\n\
**not a finding**\n";
    let a = analyze(report);
    assert_eq!(a.format, Format::Legacy);
    let ids: Vec<&str> = a.findings.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["R10-P2-01", "P3-1", "P2", "R1-P2"]);
    assert_eq!(a.findings[0].title, "重试上限写死");
    assert_eq!(a.findings[3].title, "");
    assert!(a.findings.iter().all(|f| f.category.is_none()));
    assert_eq!(a.warnings.len(), 1, "{:?}", a.warnings);
    match a.submit {
        Some(Submit::ApprovedWithFollowups(f)) => {
            assert_eq!(f[0], "R10-P2-01 · P2：重试上限写死");
            assert_eq!(f.len(), 4);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_stricter_side_wins_when_the_first_line_and_the_findings_disagree() {
    let a = analyze("结论：APPROVED\n**R1-1 · P1 · security：令牌进日志**\n");
    assert_eq!(a.submit, Some(Submit::ChangesRequested));
    assert_eq!(a.warnings.len(), 1);
    let b = analyze("结论：CHANGES_REQUESTED\n无发现\n");
    assert_eq!(b.submit, Some(Submit::ChangesRequested));
    assert_eq!(b.warnings.len(), 1);
    let c = analyze("结论：APPROVED\n\n无发现\n");
    assert_eq!(c.submit, Some(Submit::Approved));
    assert!(c.warnings.is_empty());
    // 没有结论：不给建议，派单按失败处理。
    let d = analyze("暂定总结论：还没看完\n**R1-1 · P1 · correctness：x**\n");
    assert_eq!(d.verdict, None);
    assert_eq!(d.submit, None);
    assert_eq!(d.counts(), [1, 0, 0]);
}

#[test]
fn followups_are_capped_at_twenty_entries_of_four_hundred_chars() {
    let mut report = String::from("结论：APPROVED\n");
    for i in 1..=23 {
        report.push_str(&format!(
            "**R1-{i} · P2 · correctness：{}**\n",
            "长".repeat(500)
        ));
    }
    let a = analyze(&report);
    let Some(Submit::ApprovedWithFollowups(f)) = &a.submit else {
        panic!("{:?}", a.submit);
    };
    assert_eq!(f.len(), 20);
    assert!(f.iter().all(|s| s.chars().count() == 400));
    assert_eq!(
        a.submit.as_ref().unwrap().verdict(),
        "APPROVED_WITH_FOLLOWUPS"
    );
    assert!(
        a.warnings.iter().any(|w| w.contains("23 条")),
        "{:?}",
        a.warnings
    );
}

/// 对拍：`ATM_REVIEW_SAMPLES=<目录>` 时把目录里每份报告的解析结果按 codex-peer 的 JSON 写法打印出来，
/// 与原型的输出逐行比较。不设时什么都不做（样本是本机的评审报告，不进仓库）。
#[test]
fn print_parse_results_for_cross_checking() {
    let Ok(dir) = std::env::var("ATM_REVIEW_SAMPLES") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.starts_with("peer-") && n.ends_with(".md")
        })
        .collect();
    files.sort();
    let mut out = String::new();
    for f in files {
        let a = analyze(&std::fs::read_to_string(&f).unwrap());
        let c = a.counts();
        let v = match a.verdict {
            Some(Verdict::Approved) => "\"APPROVED\"",
            Some(Verdict::ChangesRequested) => "\"CHANGES_REQUESTED\"",
            None => "null",
        };
        let fmt = match a.format {
            Format::Fixed => "fixed",
            Format::Legacy => "legacy",
            Format::None => "none",
        };
        let s = match &a.submit {
            Some(s) => format!(",\"s\":\"{}\"", s.verdict()),
            None => String::new(),
        };
        let n = match &a.submit {
            Some(Submit::ApprovedWithFollowups(f)) => f.len(),
            _ => 0,
        };
        let ids: Vec<String> = a
            .findings
            .iter()
            .map(|x| format!("{}/P{}", x.id, x.severity))
            .collect();
        out.push_str(&format!(
            "{} {{\"v\":{v},\"fmt\":\"{fmt}\",\"c\":{{\"P1\":{},\"P2\":{},\"P3\":{}}}{s},\"n\":{n},\"ids\":\"{}\"}}\n",
            f.file_name().unwrap().to_string_lossy(),
            c[0], c[1], c[2],
            ids.join(",")
        ));
    }
    std::fs::write(std::env::var("ATM_REVIEW_SAMPLES_OUT").unwrap(), out).unwrap();
}

/// 跟进项按 UTF-16 码元截到 400（服务端的口径），emoji 不会让它超长，也不会被拆开（peer R1-15）。
#[test]
fn a_followup_is_clipped_in_utf16_units_like_the_service_counts() {
    let title = "😀".repeat(300);
    let report = format!("结论：APPROVED\n\n**R1-1 · P2 · test：{title}**\n");
    let a = analyze(&report);
    let Some(Submit::ApprovedWithFollowups(f)) = &a.submit else {
        panic!("{:?}", a.submit);
    };
    let units: usize = f[0].encode_utf16().count();
    assert!(
        units <= atm_dispatch::review_report::FOLLOWUP_CHARS,
        "{units}"
    );
    assert!(f[0].ends_with('😀'), "{}", f[0]);
}
