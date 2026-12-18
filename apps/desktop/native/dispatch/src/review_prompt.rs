//! 评审派单的提示词（ATM-T-1286；原型是 codex-peer skill 的 `buildPrompt`）：按轮次、场景、风险、基线与
//! 上一轮报告拼一份给外部评审方的提示。第 1 轮审全量，第 2 轮起只审增量与上一轮的阻塞项。
//!
//! 输出格式与 [`crate::review_report`] 的解析规则是一对：改一边要同时改另一边。

/// 评审方一律不许读的路径（凭据、令牌、签名密钥）。项目可以再加，不能减。
pub const FORBIDDEN_READS: [&str; 8] = [
    "**/runtime/local.token",
    "**/daemon.json",
    "**/sync/secrets*.json",
    "**/initial-token.txt",
    "**/tokens.json",
    ".local/android/**",
    "*.jks",
    "keystore.properties",
];

/// 拼提示用到的一轮复核的事实。
#[derive(Debug, Clone)]
pub struct ReviewBrief<'a> {
    /// 被审任务的 key。
    pub task: &'a str,
    /// 第几轮（从 1 起）。
    pub round: u32,
    /// 使用场景（review_request 的 `scenario`）。
    pub scenario: &'a str,
    /// `LOW` / `NORMAL` / `HIGH`；其他值按 `NORMAL` 处理。
    pub risk: &'a str,
    /// diff 基线（提交或分支）；没有时按「本轮说明」界定范围。
    pub base: Option<&'a str>,
    /// 候选提交（`git.head`）。给了就审 `git diff <base> <head>`，并提醒工作区不一定检出在它上面；
    /// 不给时是 `git diff <base> HEAD`（codex-peer 原型的写法）。
    pub head: Option<&'a str>,
    /// 上一轮报告的路径（第 2 轮起）。
    pub previous_report: Option<&'a str>,
    /// 本轮说明：发起方写的重点、改了什么、上一轮各项怎么处理的。
    pub focus: &'a str,
    /// 项目额外禁读的路径。
    pub extra_forbidden: &'a [String],
}

fn risk_text(risk: &str) -> (&'static str, &'static str) {
    match risk {
        "LOW" => (
            "LOW",
            "验证强度：只核对主路径是否正确；边角路径、防御性加固与覆盖不足一律列为跟进。",
        ),
        "HIGH" => (
            "HIGH",
            "验证强度：主路径逐项核对；安全相关（凭据与密钥、权限与鉴权、输入校验、删除与迁移、可回退性）逐条核对并引用文件:行号；无法静态确认的写明证据缺口，不要推定为安全。",
        ),
        _ => (
            "NORMAL",
            "验证强度：主路径逐项核对；对声明场景下可达的异常路径（失败、重试、回退、兼容旧数据）做抽查。",
        ),
    }
}

/// 拼提示。结尾带换行。
pub fn render(b: &ReviewBrief<'_>) -> String {
    let round = b.round.max(1);
    let (risk, strength) = risk_text(b.risk);
    let mut out = Vec::<String>::new();
    out.push(format!(
        "你是独立评审方（peer review），审查「{}」第 {round} 轮。请用简体中文审查。",
        b.task
    ));
    out.push(String::new());
    out.push("## 使用场景与风险等级（按此判阻塞）".into());
    out.push(format!("- 场景：{}", b.scenario.trim()));
    out.push(format!("- 风险等级：{risk}。{strength}"));
    out.push(
        "- **阻塞（P1）**：在上述场景下、对被审代码的最终状态可达，且会导致错误结果、数据丢失、无法回退或功能不可用。\
         需要外部恶意破坏或极端并发时序才能触发的、纯属守卫或测试强度不足的、措辞与文档表述类的，判 P2/P3。"
            .into(),
    );
    let diff = match (b.base, b.head) {
        (Some(base), head) => format!("`git diff {base} {}`", head.unwrap_or("HEAD")),
        (None, Some(head)) => format!("`git show {head}`"),
        (None, None) => "本轮改动（见「本轮说明」）".to_owned(),
    };
    if round <= 1 {
        out.push(format!("- **审查范围**：{diff} 的全部改动。"));
    } else {
        let previous = match b.previous_report {
            Some(p) => format!("（上一轮报告：`{p}`）"),
            None => String::new(),
        };
        out.push(format!(
            "- **增量复核**：只审 {diff} 与上一轮的阻塞项{previous}；其他新发现除非满足 P1 定义，一律列为跟进。"
        ));
    }
    out.push(String::new());
    out.push("## 本轮说明".into());
    let focus = b.focus.trim();
    out.push(if focus.is_empty() { "（无）" } else { focus }.to_owned());
    out.push(String::new());
    out.push("## 边界（必须遵守）".into());
    out.push(
        "- 只读审查：不修改文件、不提交、不运行会写文件的命令（不跑构建或测试；可以读代码、git log/diff/grep）。"
            .into(),
    );
    let mut forbidden: Vec<&str> = FORBIDDEN_READS.to_vec();
    for extra in b.extra_forbidden {
        let extra = extra.trim();
        if !extra.is_empty() && !forbidden.contains(&extra) {
            forbidden.push(extra);
        }
    }
    out.push(format!(
        "- 不要读取：{}，%LOCALAPPDATA%\\AyanamiTaskManager* 下的任何东西，以及任何真实密钥或 keyring 文件。",
        forbidden.join("、")
    ));
    if let Some(head) = b.head {
        out.push(format!(
            "- 候选版本是提交 `{head}`：工作区不一定检出在它上面，读代码用 `git show {head}:<路径>`，不要按工作区里的文件下结论。"
        ));
    }
    out.push("- 先写一段「暂定总结论」再展开（中途被打断时，这一段就是保底结论）。".into());
    out.push(String::new());
    out.push("## 输出".into());
    out.push("完整报告作为最终回答（Markdown），格式固定：".into());
    out.push(
        "1. 第一行只写「结论：APPROVED」或「结论：CHANGES_REQUESTED」。没有 P1 → APPROVED（非阻塞发现列为跟进）；有 P1 → CHANGES_REQUESTED。"
            .into(),
    );
    out.push("2. 紧接着写「暂定总结论」一段。".into());
    out.push(format!(
        "3. 每个发现项的标题单独一行，固定写成 `**<ID> · P<n> · <类别>：<标题>**`，例如 `**R{round}-1 · P2 · correctness：……**`。\
         ID 用 R{round}-<序号>；类别取一个词（correctness、regression、compat、security、test、docs 等）；标题一句话。依据（文件:行号）与修改方向写在标题下面。"
    ));
    out.push(
        "4. 复核上一轮阻塞项、引用旧发现时，不要用第 3 条的标题格式，写成普通段落（如「上一轮 R1-1：已解决」），以免被当成本轮新发现。"
            .into(),
    );
    out.push("5. 没有任何发现时写「无发现」。".into());
    let mut text = out.join("\n");
    text.push('\n');
    text
}
