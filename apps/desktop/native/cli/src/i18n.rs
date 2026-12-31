//! atm.exe 自己给人看的文字（ADR-018 第 2、5 节）：帮助、用法与本地错误、`doctor` / `recover` 的说明。
//!
//! - 语言在 `run` 开头按 `ATM_LANG` → `N` 的偏好文件 → 系统显示语言解析一次（只读）。
//! - **`--json` 时整个进程固定用中文**：JSON 是给 Agent 与脚本解析的，字节不随语言变（字段名、错误码、
//!   `message` 都与 3.2 一致）。英文只出现在给人看的文本输出里。
//! - 经 Agent HTTP 转来的服务端 `message` 属于 Agent 路径，保持中文（3.3.0 的已知限制），CLI 同时打印错误码。
//! - 文末「固定中文」一节是写进 ATM 的数据（session 标题与结束摘要）和 JSON 里的固定值，不随语言变。

use atm_locale::{Lang, Text, current};

/// 两个系统叫法不同的地方：Windows 的写法与 macOS 的写法。
#[cfg(windows)]
macro_rules! os {
    ($windows:literal, $macos:literal) => {
        $windows
    };
}
#[cfg(not(windows))]
macro_rules! os {
    ($windows:literal, $macos:literal) => {
        $macos
    };
}

/// 用法里的一段：纯 ASCII 的（`atm status`）两种语言相同，其余中英成对。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Words {
    Same(&'static str),
    Pair(Text),
}

impl Words {
    pub fn get(self) -> &'static str {
        match self {
            Words::Same(text) => text,
            Words::Pair(text) => text.get(),
        }
    }
}

pub const HELP: Text = Text::new(
    concat!(
        "\
AyanamiTaskManager 命令行

用法：atm [--json] [--compact] <命令> [参数]

  status                                   服务状态
  doctor [--offline]                       健康检查；--offline 不连服务、只读文件
  recover --offline [--from <备份 id>] [--list]
                                           服务不在时从整库备份恢复（先",
        os!("在托盘", "从菜单栏"),
        "退出 ATM）
  project list | open <代码>
  project create <路径> --name <名称> [--code <短代码>] [--mode solo|auto|multi]
  quick add <标题> [--note <备注>]
  quick list [--status <状态>]
  quick promote <id> --project <代码> --version <版本>
  brief <项目>
  task list <项目> [--status <状态>] [--owner <agent>] [--ready] [--limit <数量>]
            [--view core|context|full]
  task show <任务键> [--view core|context|full]
  task create <项目> --file <计划.json>
  task patch <任务键> --version <版本> --operation <操作> [--reason <原因>] [--title <标题>]
  task assign <任务键> --to <电脑名|here> [--note <做到哪了>] [--session <会话>]
  progress <任务键> --summary <摘要> [--percent <0-100>] [--blocker <阻塞说明>] [--session <会话>]
  record <项目> --kind <类型> --summary <摘要> [--title <标题>] [--detail <详情>]
  events <项目> [--since <序列号>] [--limit <数量>]
  search <关键词> [--project <代码>]
  backup list [--limit <数量>]
  import <文件> --project <代码> --preview
  secret list [--project <代码>]           这个项目能取用的密钥名字
  secret run -e <名字> [-e <变量>=<名字>]… [--project <代码>] -- <命令> [参数…]
                                           带着密钥跑命令：值只进它的环境变量，输出里的值遮掉
  secret set <名字> [--from-file <文件> [--key <键>|--base64] | --from-env <变量>] [--replace]
            [--group <分组>] [--project <代码>]
                                           存一个密钥，不写来源时从标准输入读；--replace 换掉旧值
  secret group <分组> <名字>… [--project <代码>]
                                           把密钥移到一个分组；分组写 \"\" 是移出分组

只能由用户在 ATM 桌面端操作（本地拒绝，不发请求，退出码 3）：
  project archive / restore、backup create / restore、export、import（不带 --preview）

--json   输出单行 JSON（错误也是，形如 {\"error\":{\"code\":…}}）
--compact 省略空字段与列表字段

退出码：0 成功；1 服务回了错误；2 用法错误；3 只能由用户操作；4 服务不可用；
5 recover 时 ATM 或安装程序在跑。secret run 起了命令时是命令的退出码，没起成是 127。
发现服务：ATM_ENDPOINT + ATM_TOKEN（只允许 http://127.0.0.1），否则读 ATM3_DATA_DIR 或
",
        os!(
            "%LOCALAPPDATA%\\AyanamiTaskManager3 下的 runtime\\daemon.json。",
            "~/Library/Application Support/AyanamiTaskManager3 下的 runtime/daemon.json。"
        ),
        "\n"
    ),
    concat!(
        "\
AyanamiTaskManager command line

Usage: atm [--json] [--compact] <command> [arguments]

  status                                   Service status
  doctor [--offline]                       Health check; --offline reads files only, no service
  recover --offline [--from <backup-id>] [--list]
                                           Restore a full backup while the service is down
                                           (quit ATM from the ",
        os!("tray", "menu bar"),
        " first)
  project list | open <code>
  project create <path> --name <name> [--code <short-code>] [--mode solo|auto|multi]
  quick add <title> [--note <note>]
  quick list [--status <status>]
  quick promote <id> --project <code> --version <version>
  brief <project>
  task list <project> [--status <status>] [--owner <agent>] [--ready] [--limit <count>]
            [--view core|context|full]
  task show <task-key> [--view core|context|full]
  task create <project> --file <plan.json>
  task patch <task-key> --version <version> --operation <operation> [--reason <reason>] [--title <title>]
  task assign <task-key> --to <computer|here> [--note <where-it-stands>] [--session <session>]
  progress <task-key> --summary <summary> [--percent <0-100>] [--blocker <blocker>] [--session <session>]
  record <project> --kind <kind> --summary <summary> [--title <title>] [--detail <detail>]
  events <project> [--since <sequence>] [--limit <count>]
  search <query> [--project <code>]
  backup list [--limit <count>]
  import <file> --project <code> --preview
  secret list [--project <code>]           Names of the secrets this project can use
  secret run -e <name> [-e <variable>=<name>]... [--project <code>] -- <command> [args...]
                                           Run a command with secrets in its environment only;
                                           the values are masked in its output
  secret set <name> [--from-file <file> [--key <key>|--base64] | --from-env <variable>] [--replace]
            [--group <group>] [--project <code>]
                                           Save a secret, read from standard input if no source
                                           is given; --replace overwrites the old value
  secret group <group> <name>... [--project <code>]
                                           Move secrets to a group; \"\" takes them out of it

Only the user can do these, in the ATM desktop app (refused locally, no request sent, exit code 3):
  project archive / restore, backup create / restore, export, import (without --preview)

--json    Print one line of JSON (errors too, like {\"error\":{\"code\":...}}).
          JSON output is the same in every interface language.
--compact Leave out empty and list fields

Exit codes: 0 success; 1 the service returned an error; 2 usage error; 3 user only;
4 service unavailable; 5 ATM or the installer is running (recover). secret run returns
the command's own exit code, or 127 if it couldn't start.
Finding the service: ATM_ENDPOINT + ATM_TOKEN (http://127.0.0.1 only), otherwise
",
        os!(
            "runtime\\daemon.json under ATM3_DATA_DIR or %LOCALAPPDATA%\\AyanamiTaskManager3.",
            "runtime/daemon.json under ATM3_DATA_DIR or ~/Library/Application Support/AyanamiTaskManager3."
        ),
        "\n"
    ),
);

// ---------- 本地拒绝（只能由用户操作） ----------

/// `zh_entry` 是 `Capability::user_entry` 的中文入口（JSON 里原样给出）；英文按命令给出对应的入口，
/// 每一级都照抄英文界面上的叫法（项目页的按钮、「Data tools」对话框里的按钮）。
pub fn user_only(command: &str, zh_entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("该操作只能由用户在 ATM 桌面端操作：{zh_entry}"),
        Lang::En => {
            let entry = match command {
                "project archive" => "ATM window > project page > Archive project",
                "project restore" => "ATM window > project page > Restore project",
                "backup create" => "ATM window > project page > Data tools > Back up now",
                "backup restore" => "ATM window > project page > Data tools > Restore",
                "export" => "ATM window > project page > Data tools > Export project",
                "import" => "ATM window > project page > Data tools > Import project package",
                _ => "ATM desktop app",
            };
            format!("Only the user can do this, in the ATM desktop app: {entry}")
        }
    }
}

// ---------- 参数与用法 ----------

pub fn flag_takes_no_value(name: &str) -> String {
    match current() {
        Lang::ZhCn => format!("--{name} 不带值"),
        Lang::En => format!("--{name} doesn't take a value"),
    }
}

pub fn missing_value(name: &str) -> String {
    match current() {
        Lang::ZhCn => format!("--{name} 缺少值"),
        Lang::En => format!("--{name} needs a value"),
    }
}

pub fn given_twice(name: &str) -> String {
    match current() {
        Lang::ZhCn => format!("--{name} 给了不止一次"),
        Lang::En => format!("--{name} was given more than once"),
    }
}

pub fn unknown_option(name: &str) -> String {
    match current() {
        Lang::ZhCn => format!("不认识的选项 --{name}"),
        Lang::En => format!("Unknown option --{name}"),
    }
}

pub fn missing_argument(placeholder: &str) -> String {
    match current() {
        Lang::ZhCn => format!("缺少参数 {placeholder}"),
        Lang::En => format!("Missing argument {placeholder}"),
    }
}

pub fn extra_argument(argument: &str) -> String {
    match current() {
        Lang::ZhCn => format!("多余的参数 {argument}"),
        Lang::En => format!("Unexpected argument {argument}"),
    }
}

pub fn missing_required(name: &str) -> String {
    match current() {
        Lang::ZhCn => format!("缺少必填选项 --{name}"),
        Lang::En => format!("Missing required option --{name}"),
    }
}

pub fn usage_error(message: &str, usage: &str) -> String {
    match current() {
        Lang::ZhCn => format!("用法错误：{message}\n用法：{usage}\n完整说明：atm --help"),
        Lang::En => format!("Usage error: {message}\nUsage: {usage}\nFull help: atm --help"),
    }
}

pub const SECRET_RUN_NEEDS: Text = Text::new(
    "secret run 要写明至少一个 -e <名字>，并在 -- 之后写要跑的命令",
    "secret run needs at least one -e <name>, and the command after --",
);

pub const SECRET_GROUP_NEEDS: Text = Text::new(
    "secret group 要写明分组，和至少一个密钥的名字",
    "secret group needs a group and at least one secret name",
);

pub const SECRET_NAME_RULE: Text = Text::new(
    "secret set 要写明名字：英文字母、数字、下划线、点和连字符，至多 128 个",
    "secret set needs a name: letters, digits, underscores, dots and hyphens, 128 at most",
);
pub const SECRET_SET_UNEXPECTED: Text = Text::new(
    "secret set 有看不懂的参数。值不写在命令行里：用 --from-file、--from-env，或从标准输入给",
    "secret set got an argument it doesn't know. Don't put the value on the command line: use --from-file or --from-env, or pipe it in",
);
pub const SECRET_ONE_SOURCE: Text = Text::new(
    "值只能来自一处：--from-file <文件>（可加 --key <键> 或 --base64）、--from-env <变量>，或者用管道从标准输入给",
    "Give one source for the value: --from-file <file> (with --key <key> or --base64), --from-env <variable>, or pipe it in",
);
pub const SECRET_NOT_TEXT: Text = Text::new(
    "内容不是 UTF-8 文字：二进制文件加 --base64，存成 base64",
    "The content is not UTF-8 text: add --base64 to store a binary file as base64",
);
pub const SECRET_TOO_LARGE: Text = Text::new(
    "文件超过 1 MiB，不像是密钥",
    "The file is larger than 1 MiB, which doesn't look like a secret",
);
pub const SECRET_EMPTY: Text = Text::new(
    "值是空的，没有存",
    "The value is empty, so nothing was saved",
);

pub fn secret_no_variable(name: &str) -> String {
    match current() {
        Lang::ZhCn => format!("这个终端里没有环境变量 {name}，或者它不是文字"),
        Lang::En => format!("This terminal has no environment variable {name}, or it isn't text"),
    }
}

pub fn secret_no_key(key: &str) -> String {
    match current() {
        Lang::ZhCn => format!("文件里没有 {key}=… 这一行"),
        Lang::En => format!("The file has no {key}=... line"),
    }
}

pub fn secret_unclosed(key: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "{key} 的引号没有在这一行收尾，像是多行的值：把值单独放进一个文件，用 --from-file 存"
        ),
        Lang::En => format!(
            "The quote in {key} isn't closed on its line, so the value looks multi-line: put the value in its own file and use --from-file"
        ),
    }
}

pub fn secret_saved(name: &str, replaced: bool) -> String {
    match (current(), replaced) {
        (Lang::ZhCn, false) => format!("已存进密钥库：{name}"),
        (Lang::ZhCn, true) => format!("已换掉密钥库里的 {name}"),
        (Lang::En, false) => format!("Saved to the vault: {name}"),
        (Lang::En, true) => format!("Replaced {name} in the vault"),
    }
}

pub fn bad_variable(name: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "{name} 不能当环境变量名：用 -e <变量>=<名字> 另起一个（不能是 PATH 这类系统变量）"
        ),
        Lang::En => format!(
            "{name} can't be an environment variable name: choose one with -e <variable>=<name> (not a system variable such as PATH)"
        ),
    }
}

pub fn available_line(names: &str) -> String {
    match current() {
        Lang::ZhCn => format!("可用：{names}"),
        Lang::En => format!("Available: {names}"),
    }
}

pub fn output_lost(why: &str) -> String {
    match current() {
        Lang::ZhCn => format!("命令跑完了，但有输出没能写出去，内容不完整：{why}"),
        Lang::En => format!(
            "The command finished, but some of its output couldn't be written, so it's incomplete: {why}"
        ),
    }
}

pub fn command_failed(program: &str, why: &str) -> String {
    match current() {
        Lang::ZhCn => format!("没能启动 {program}：{why}"),
        Lang::En => format!("Couldn't start {program}: {why}"),
    }
}

pub fn needs_subcommand(group: &str) -> String {
    match current() {
        Lang::ZhCn => format!("{group} 后面要跟子命令"),
        Lang::En => format!("{group} needs a subcommand"),
    }
}

pub fn unknown_command(name: &str) -> String {
    match current() {
        Lang::ZhCn => format!("不认识的命令 {name}"),
        Lang::En => format!("Unknown command {name}"),
    }
}

pub fn not_an_integer(name: &str, value: &str) -> String {
    match current() {
        Lang::ZhCn => format!("--{name} 要写整数，收到 {value}"),
        Lang::En => format!("--{name} must be a whole number, got {value}"),
    }
}

pub const RECOVER_OFFLINE_ONLY: Text = Text::new(
    "recover 只有离线形式：atm recover --offline（服务在跑时会被拒绝）",
    "recover only has an offline form: atm recover --offline (refused while the service runs)",
);

pub fn invalid_path(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("路径无效：{error}"),
        Lang::En => format!("Invalid path: {error}"),
    }
}

pub fn mode_invalid(mode: &str) -> String {
    match current() {
        Lang::ZhCn => format!("--mode 只能是 solo、auto 或 multi，收到 {mode}"),
        Lang::En => format!("--mode must be solo, auto or multi, got {mode}"),
    }
}

pub const LIMIT_AT_LEAST_ONE: Text = Text::new("--limit 至少是 1", "--limit must be at least 1");

pub fn plan_unreadable(file: &str, error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("读不了计划文件 {file}：{error}"),
        Lang::En => format!("Can't read the plan file {file}: {error}"),
    }
}

pub fn plan_not_json(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("计划文件不是 JSON：{error}"),
        Lang::En => format!("The plan file isn't JSON: {error}"),
    }
}

pub const PLAN_SHAPE: Text = Text::new(
    "计划文件要写成 {\"items\": [...]}",
    "The plan file must look like {\"items\": [...]}",
);

pub fn file_unreadable(file: &str, error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("读不了 {file}：{error}"),
        Lang::En => format!("Can't read {file}: {error}"),
    }
}

pub fn invalid_task_key(key: &str) -> String {
    match current() {
        Lang::ZhCn => format!("无效任务键：{key}（应形如 ATM-T-0001）"),
        Lang::En => format!("Invalid task key: {key} (expected something like ATM-T-0001)"),
    }
}

/// 各命令的用法（错误提示里给出）。
pub mod usage {
    use super::Words::{self, Pair, Same};
    use atm_locale::Text;

    pub const STATUS: Words = Same("atm status");
    pub const DOCTOR: Words = Same("atm doctor [--offline]");
    pub const HELP: Words = Same("atm --help");
    pub const SECRET: Words = Pair(Text::new(
        "atm secret run -e <名字> [-e <变量>=<名字>] [--project <代码>] -- <命令> [参数]，atm secret set <名字> [--from-file <文件> [--key <键>|--base64] | --from-env <变量>] [--replace] [--group <分组>]，atm secret group <分组> <名字>…，或 atm secret list [--project <代码>]",
        "atm secret run -e <name> [-e <variable>=<name>] [--project <code>] -- <command> [args], atm secret set <name> [--from-file <file> [--key <key>|--base64] | --from-env <variable>] [--replace] [--group <group>], atm secret group <group> <name>..., or atm secret list [--project <code>]",
    ));
    pub const RECOVER: Words = Pair(Text::new(
        "atm recover --offline [--from <备份 id>] [--list]",
        "atm recover --offline [--from <backup-id>] [--list]",
    ));
    pub const PROJECT_LIST: Words = Same("atm project list");
    pub const PROJECT_OPEN: Words = Pair(Text::new(
        "atm project open <代码>",
        "atm project open <code>",
    ));
    pub const PROJECT_CREATE: Words = Pair(Text::new(
        "atm project create <路径> --name <名称> [--code <短代码>] [--mode solo|auto|multi]",
        "atm project create <path> --name <name> [--code <short-code>] [--mode solo|auto|multi]",
    ));
    pub const QUICK_ADD: Words = Pair(Text::new(
        "atm quick add <标题> [--note <备注>]",
        "atm quick add <title> [--note <note>]",
    ));
    pub const QUICK_LIST: Words = Pair(Text::new(
        "atm quick list [--status <状态>]",
        "atm quick list [--status <status>]",
    ));
    pub const QUICK_PROMOTE: Words = Pair(Text::new(
        "atm quick promote <id> --project <代码> --version <版本>",
        "atm quick promote <id> --project <code> --version <version>",
    ));
    pub const BRIEF: Words = Pair(Text::new("atm brief <项目>", "atm brief <project>"));
    pub const TASK_LIST: Words = Pair(Text::new(
        "atm task list <项目> [--status <状态>] [--owner <agent>] [--ready] [--limit <数量>] [--view core|context|full]",
        "atm task list <project> [--status <status>] [--owner <agent>] [--ready] [--limit <count>] [--view core|context|full]",
    ));
    pub const TASK_SHOW: Words = Pair(Text::new(
        "atm task show <任务键> [--view core|context|full]",
        "atm task show <task-key> [--view core|context|full]",
    ));
    pub const TASK_CREATE: Words = Pair(Text::new(
        "atm task create <项目> --file <计划.json>",
        "atm task create <project> --file <plan.json>",
    ));
    pub const TASK_PATCH: Words = Pair(Text::new(
        "atm task patch <任务键> --version <版本> --operation <操作> [--reason <原因>] [--title <标题>]",
        "atm task patch <task-key> --version <version> --operation <operation> [--reason <reason>] [--title <title>]",
    ));
    pub const TASK_ASSIGN: Words = Pair(Text::new(
        "atm task assign <任务键> --to <电脑名|here> [--note <做到哪了>] [--session <会话>]",
        "atm task assign <task-key> --to <computer|here> [--note <where-it-stands>] [--session <session>]",
    ));
    pub const PROGRESS: Words = Pair(Text::new(
        "atm progress <任务键> --summary <摘要> [--percent <0-100>] [--blocker <阻塞说明>] [--session <会话>]",
        "atm progress <task-key> --summary <summary> [--percent <0-100>] [--blocker <blocker>] [--session <session>]",
    ));
    pub const RECORD: Words = Pair(Text::new(
        "atm record <项目> --kind <类型> --summary <摘要> [--title <标题>] [--detail <详情>]",
        "atm record <project> --kind <kind> --summary <summary> [--title <title>] [--detail <detail>]",
    ));
    pub const EVENTS: Words = Pair(Text::new(
        "atm events <项目> [--since <序列号>] [--limit <数量>]",
        "atm events <project> [--since <sequence>] [--limit <count>]",
    ));
    pub const SEARCH: Words = Pair(Text::new(
        "atm search <关键词> [--project <代码>]",
        "atm search <query> [--project <code>]",
    ));
    pub const BACKUP_LIST: Words = Pair(Text::new(
        "atm backup list [--limit <数量>]",
        "atm backup list [--limit <count>]",
    ));
    pub const IMPORT: Words = Pair(Text::new(
        "atm import <文件> --project <代码> --preview",
        "atm import <file> --project <code> --preview",
    ));
    pub const GROUP_PROJECT: Words = Pair(Text::new(
        "atm project list | open <代码> | create <路径> --name <名称>",
        "atm project list | open <code> | create <path> --name <name>",
    ));
    pub const GROUP_QUICK: Words = Pair(Text::new(
        "atm quick add <标题> | list | promote <id> --project <代码> --version <版本>",
        "atm quick add <title> | list | promote <id> --project <code> --version <version>",
    ));
    pub const GROUP_TASK: Words = Pair(Text::new(
        "atm task list <项目> | show <任务键> | create <项目> --file <计划.json> | patch <任务键> … | assign <任务键> --to <电脑名>",
        "atm task list <project> | show <task-key> | create <project> --file <plan.json> | patch <task-key> ... | assign <task-key> --to <computer>",
    ));
    pub const GROUP_BACKUP: Words = Same("atm backup list");
}

/// 位置参数的占位名（「缺少参数 <代码>」）。
pub mod arg {
    use super::Words::{self, Pair, Same};
    use atm_locale::Text;

    pub const CODE: Words = Pair(Text::new("<代码>", "<code>"));
    pub const PATH: Words = Pair(Text::new("<路径>", "<path>"));
    pub const TITLE: Words = Pair(Text::new("<标题>", "<title>"));
    pub const ID: Words = Same("<id>");
    pub const PROJECT: Words = Pair(Text::new("<项目>", "<project>"));
    pub const TASK_KEY: Words = Pair(Text::new("<任务键>", "<task-key>"));
    pub const QUERY: Words = Pair(Text::new("<关键词>", "<query>"));
    pub const FILE: Words = Pair(Text::new("<文件>", "<file>"));
}

// ---------- 请求与应答 ----------

pub const NO_SESSION_ID: Text = Text::new(
    "开始 session 的回执里没有 session id",
    "The response to starting a session had no session id",
);

pub fn session_not_closed(session: &str) -> String {
    match current() {
        Lang::ZhCn => {
            format!("提示：写入已完成，但 session {session} 没有正常结束；它会按超时自动关闭。")
        }
        Lang::En => format!(
            "Note: the write went through, but session {session} didn't close properly; it closes itself when it times out."
        ),
    }
}

pub const UNSENT: Text = Text::new(
    "连不上 ATM 服务：请求没有送到",
    "Can't reach the ATM service: the request wasn't sent",
);

pub const RESPONSE_INCOMPLETE: Text = Text::new(
    "请求已送到但响应没收全：写操作是否提交未知，请先读回核对再决定是否重试",
    "The request was sent but the response was cut off: it's unknown whether a write went through. Read it back before deciding whether to retry",
);

/// 错误一行：「CODE：说明」。
pub fn code_line(code: &str, message: &str) -> String {
    match current() {
        Lang::ZhCn => format!("{code}：{message}"),
        Lang::En => format!("{code}: {message}"),
    }
}

pub const COMMITTED_YES: Text = Text::new("已提交：是", "Committed: yes");

pub fn committed_state(state: &str) -> String {
    match current() {
        Lang::ZhCn => format!("是否已提交：{state}（先读回核对，再决定是否重试）"),
        Lang::En => {
            format!("Committed: {state} (read it back before deciding whether to retry)")
        }
    }
}

pub fn problems_line(problems: &str) -> String {
    match current() {
        Lang::ZhCn => format!("问题：{problems}"),
        Lang::En => format!("Problems: {problems}"),
    }
}

pub fn next_line(text: &str) -> String {
    match current() {
        Lang::ZhCn => format!("下一步：{text}"),
        Lang::En => format!("Next: {text}"),
    }
}

// ---------- 文本输出 ----------

pub const HEADING_BACKUPS: Text = Text::new("3.0 整库备份", "3.0 full backups");
pub const HEADING_LEGACY_BACKUPS: Text = Text::new(
    "2.x 备份（这个版本不能恢复或导入）",
    "2.x backups (this version can't restore or import them)",
);

pub fn heading_line(heading: &str) -> String {
    match current() {
        Lang::ZhCn => format!("{heading}：\n"),
        Lang::En => format!("{heading}:\n"),
    }
}

pub const MORE_ROWS: Text = Text::new(
    "……还有更多，用 --json 查看完整结果\n",
    "... more not shown; use --json for the full result\n",
);

pub const NO_ROWS: Text = Text::new("没有记录。\n", "Nothing found.\n");

// ---------- 发现服务 ----------

pub const OVERRIDE_INCOMPLETE: Text = Text::new(
    "ATM_ENDPOINT 与 ATM_TOKEN 必须同时设置（或都不设置）",
    "Set both ATM_ENDPOINT and ATM_TOKEN, or neither",
);
pub const OVERRIDE_INVALID: Text = Text::new(
    "ATM_ENDPOINT 只能是 http://127.0.0.1:<端口>，ATM_TOKEN 不能为空或含控制字符",
    "ATM_ENDPOINT must be http://127.0.0.1:<port>, and ATM_TOKEN must be non-empty without control characters",
);
pub const NO_DATA_ROOT: Text = Text::new(
    os!(
        "找不到 ATM 数据目录：没有 LOCALAPPDATA；请设置 ATM3_DATA_DIR",
        "找不到 ATM 数据目录：没有 HOME；请设置 ATM3_DATA_DIR"
    ),
    os!(
        "Can't find the ATM data folder: LOCALAPPDATA isn't set. Set ATM3_DATA_DIR",
        "Can't find the ATM data folder: HOME isn't set. Set ATM3_DATA_DIR"
    ),
);
pub const DESCRIPTOR_INVALID: Text = Text::new(
    os!(
        "服务描述 runtime\\daemon.json 无效：请在托盘退出 ATM 后重新打开",
        "服务描述 runtime/daemon.json 无效：请从菜单栏退出 ATM 后重新打开"
    ),
    os!(
        "The service descriptor runtime\\daemon.json is invalid. Quit ATM from the tray and open it again",
        "The service descriptor runtime/daemon.json is invalid. Quit ATM from the menu bar and open it again"
    ),
);

/// `version` 是最后一个带 2.x 转换的版本。
pub fn legacy_data(version: &str, reason: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "这台电脑上只有 2.x 的数据（{reason}），这个版本不能转换它：请先安装 ATM {version} 打开一次完成转换，再升级。旧数据没有改动"
        ),
        Lang::En => format!(
            "This computer only has 2.x data ({reason}), which this version can't convert. Install ATM {version} and open it once to convert, then upgrade. The old data is untouched"
        ),
    }
}

pub fn database_damaged(reason: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "ATM 的数据库读不出（{reason}）：请从{}退出 ATM，运行 atm recover --offline 从备份恢复后再试",
            os!("托盘完全", "菜单栏")
        ),
        Lang::En => format!(
            "ATM's database can't be read ({reason}). Quit ATM from the {}, run atm recover --offline to restore a backup, then try again",
            os!("tray", "menu bar")
        ),
    }
}

pub const NOT_RUNNING_WOKE: Text = Text::new(
    "AyanamiTaskManager 服务未运行：已尝试在后台启动，45 秒内没有就绪；请打开 ATM 桌面端",
    "The AyanamiTaskManager service isn't running: a background start didn't get ready within 45 seconds. Open the ATM desktop app",
);
pub const NOT_RUNNING: Text = Text::new(
    "AyanamiTaskManager 服务未运行：请先启动 ATM 桌面端",
    "The AyanamiTaskManager service isn't running. Start the ATM desktop app first",
);

// ---------- doctor --offline ----------

pub const DOCTOR_NO_DATA_ROOT: Text = Text::new(
    "数据目录不存在：ATM 3 还没有在这台电脑上运行过",
    "The data folder doesn't exist: ATM 3 hasn't run on this computer yet",
);
pub const DOCTOR_MANIFEST_CORRUPT: Text = Text::new(
    "转换清单 conversion.json 损坏",
    "The conversion manifest conversion.json is corrupt",
);

pub fn doctor_conversion_unfinished(phase: &str) -> String {
    match current() {
        Lang::ZhCn => format!("数据转换没有完成（{phase}）"),
        Lang::En => format!("The data conversion didn't finish ({phase})"),
    }
}

pub fn doctor_damaged(reason: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "数据库读不出，等用户从备份恢复（{reason}）：退出 ATM 后运行 atm recover --offline"
        ),
        Lang::En => format!(
            "The database can't be read and needs restoring from a backup ({reason}). Quit ATM, then run atm recover --offline"
        ),
    }
}

pub const DOCTOR_DESCRIPTOR_INVALID: Text = Text::new(
    os!(
        "服务描述 runtime\\daemon.json 无效",
        "服务描述 runtime/daemon.json 无效"
    ),
    os!(
        "The service descriptor runtime\\daemon.json is invalid",
        "The service descriptor runtime/daemon.json is invalid"
    ),
);
pub const KEEPALIVE_NOT_INSTALLED: Text = Text::new(
    os!(
        "不是安装版（便携版或开发构建）：没有保活任务",
        "macOS 上由系统的登录项打开 ATM，这里不检查"
    ),
    os!(
        "Not an installed copy (portable or a development build): no keepalive task",
        "On macOS the system's login item opens ATM; it isn't checked here"
    ),
);
pub const KEEPALIVE_NOT_RECORDED: Text = Text::new(
    "setup 没有登记保活任务",
    "Setup didn't record a keepalive task",
);
pub const KEEPALIVE_NOT_REGISTERED: Text =
    Text::new("保活任务没有注册", "The keepalive task isn't registered");
pub const KEEPALIVE_TRIPPED: Text = Text::new(
    "熔断：30 分钟内异常退出 3 次，等用户自己启动一次",
    "Stopped: 3 unexpected exits within 30 minutes. Waiting for you to start it yourself",
);
pub const KEEPALIVE_USER_QUIT: Text = Text::new(
    os!("这次登录里用户从托盘退出过", "这次登录里用户退出过"),
    os!(
        "You quit from the tray during this sign-in",
        "You quit ATM during this sign-in"
    ),
);

const RESTORE_HINT: Text = Text::new(
    "。退出 ATM 后用 atm recover --offline --list 看有哪些备份可用",
    ". Quit ATM, then run atm recover --offline --list to see the usable backups",
);

pub fn doctor_quick_check_failed(result: &str) -> String {
    match current() {
        Lang::ZhCn => format!("整库完整性检查没有通过：{result}{}", RESTORE_HINT.get()),
        Lang::En => format!(
            "The database integrity check failed: {result}{}",
            RESTORE_HINT.get()
        ),
    }
}

pub fn doctor_database_unopenable(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("整库打不开：{error}{}", RESTORE_HINT.get()),
        Lang::En => format!(
            "The database can't be opened: {error}{}",
            RESTORE_HINT.get()
        ),
    }
}

// ---------- recover --offline ----------

pub const RECOVER_YES_TEST_ONLY: Text = Text::new(
    "--yes 只在测试模式（ATM_TEST_MODE=1）下有效：请在控制台输入备份 ID 确认",
    "--yes only works in test mode (ATM_TEST_MODE=1). Confirm by typing the backup ID in the console",
);

pub fn recover_no_data_root(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("找不到 ATM 数据目录：{error}"),
        Lang::En => format!("Can't find the ATM data folder: {error}"),
    }
}

pub const RECOVER_ATM_RUNNING: Text = Text::new(
    os!(
        "ATM 正在运行：请先在托盘退出 ATM，再运行 recover",
        "ATM 正在运行：请先从菜单栏退出 ATM，再运行 recover"
    ),
    os!(
        "ATM is running. Quit ATM from the tray first, then run recover",
        "ATM is running. Quit ATM from the menu bar first, then run recover"
    ),
);
pub const RECOVER_SERVICE_HOLDS: Text = Text::new(
    "ATM 的服务仍持有数据目录（可能挂住了）：请先在托盘退出 ATM 或结束它，再运行 recover",
    "ATM's service still holds the data folder (it may be stuck). Quit ATM from the tray or end it, then run recover",
);

pub fn recover_admission_failed(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("取不到数据目录的准入：{error}"),
        Lang::En => format!("Couldn't get exclusive access to the data folder: {error}"),
    }
}

pub fn recover_record_unreadable(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("上次恢复的记录读不出来：{error}"),
        Lang::En => format!("The record of the last restore can't be read: {error}"),
    }
}

pub fn recover_list_failed(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("列不出备份：{error}"),
        Lang::En => format!("Can't list the backups: {error}"),
    }
}

pub fn recover_unfinished(pending: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "上次恢复到备份 {pending} 还没做完：只能先续做同一份（atm recover --offline --from {pending}）"
        ),
        Lang::En => format!(
            "The last restore to backup {pending} isn't finished. Finish that one first (atm recover --offline --from {pending})"
        ),
    }
}

pub const RECOVER_NO_USABLE_BACKUP: Text = Text::new(
    "没有可用的整库备份（atm recover --offline --list 看原因）",
    "No usable full backup (atm recover --offline --list shows why)",
);

pub fn recover_no_such_backup(id: &str) -> String {
    match current() {
        Lang::ZhCn => format!("没有备份 {id}"),
        Lang::En => format!("There's no backup {id}"),
    }
}

pub fn recover_backup_unusable(id: &str, why: &str) -> String {
    match current() {
        Lang::ZhCn => format!("备份 {id} 不能用：{why}"),
        Lang::En => format!("Backup {id} can't be used: {why}"),
    }
}

pub fn recover_confirm_plan(id: &str, kind: &str, created: &str, root: &str) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    match current() {
        Lang::ZhCn => format!(
            "将把 ATM 数据恢复到整库备份 {id}（{kind}，{created}）。\n当前数据会整代移入 {root}{sep}quarantine{sep}，不会删除；备份点之后的写入不会保留，Agent 需要按 ATM_AGENT_GUIDE 重做。"
        ),
        Lang::En => format!(
            "ATM's data will be restored to full backup {id} ({kind}, {created}).\nThe current data moves to {root}{sep}quarantine{sep} as a whole and isn't deleted. Writes after the backup point aren't kept; agents need to redo them as ATM_AGENT_GUIDE describes."
        ),
    }
}

pub const RECOVER_PROMPT: Text =
    Text::new("请输入备份 ID 确认：", "Type the backup ID to confirm: ");
pub const RECOVER_NOT_CONFIRMED: Text =
    Text::new("没有确认，什么都没改", "Not confirmed. Nothing was changed");
pub const RECOVER_NEXT: Text = Text::new(
    "启动 ATM：第一次启动会记一条「数据库已恢复」并让所有游标失效",
    "Start ATM: the first start records that the database was restored and invalidates every cursor",
);

pub fn recover_numbering(gap: i64) -> String {
    match current() {
        Lang::ZhCn => {
            format!("原来的库读不出，不知道编号用到了哪里：之后的编号跳过 {gap} 个，不会和用过的重")
        }
        Lang::En => format!(
            "The old database couldn't be read, so the last numbers used are unknown: new numbers skip {gap} and never repeat one"
        ),
    }
}

pub fn recover_failed(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("恢复没有做完：{error}。再运行一次 atm recover --offline 会接着做"),
        Lang::En => format!(
            "The restore didn't finish: {error}. Run atm recover --offline again to continue"
        ),
    }
}

pub const RECOVER_INSTALL_BUSY: Text = Text::new(
    "正在安装或更新 ATM：等它结束后再运行 recover",
    "ATM is being installed or updated. Run recover once that's done",
);

// ---------- 固定中文（不随语言变） ----------
// 写进 ATM 的数据（session 标题与结束摘要会出现在 Agent 的 brief 与时间线里），以及 JSON 里的固定值。

/// `Capability::user_entry` 没有入口时 JSON 里 `user_entry` 的值。
pub const DESKTOP_APP_ZH: &str = "ATM 桌面端";
/// `task create` 开的 session 标题。
pub const SESSION_CREATE_PLAN: &str = "CLI 创建计划";
/// `task patch` 开的 session 标题前缀（后接任务键）。
pub const SESSION_PATCH_PREFIX: &str = "CLI 更新";
/// `task assign` 开的 session 标题前缀（后接任务键）。
pub const SESSION_ASSIGN_PREFIX: &str = "CLI 交接";
/// session 结束摘要：服务回了没有 message 的错误、没收到完整响应、标题为空。
pub const SESSION_FAILED: &str = "CLI 操作失败";
pub const SESSION_INCOMPLETE: &str = "CLI 操作没有收到完整的响应";
pub const SESSION_DEFAULT: &str = "CLI 操作";

#[cfg(test)]
mod tests {
    use super::*;
    use atm_locale::{has_cjk, scoped};

    /// 每个带参数的文字在两种语言下渲染一遍（有分支的给多组参数）；`literal_guard` 检查每个 `pub fn` 都在这里出现。
    fn samples() -> Vec<String> {
        let mut out = Vec::new();
        for lang in [Lang::ZhCn, Lang::En] {
            out.extend(scoped(lang, || {
                let mut texts = vec![
                    user_only("export", "ATM 窗口 → 项目数据 → 导出"),
                    flag_takes_no_value("ready"),
                    missing_value("version"),
                    given_twice("version"),
                    unknown_option("nope"),
                    missing_argument(arg::TASK_KEY.get()),
                    extra_argument("B"),
                    missing_required("operation"),
                    usage_error("x", usage::TASK_SHOW.get()),
                    needs_subcommand("task"),
                    unknown_command("task nope"),
                    bad_variable("PATH"),
                    available_line("A_KEY, B_KEY"),
                    secret_no_variable("A_KEY"),
                    secret_no_key("A_KEY"),
                    secret_unclosed("A_KEY"),
                    secret_saved("A_KEY", false),
                    secret_saved("A_KEY", true),
                    output_lost("os error 112"),
                    command_failed("nope", "os error 2"),
                    not_an_integer("limit", "x"),
                    invalid_path("os error 123"),
                    mode_invalid("SOMETIMES"),
                    plan_unreadable("plan.json", "os error 2"),
                    plan_not_json("expected value"),
                    file_unreadable("plan.md", "os error 2"),
                    invalid_task_key("ATM"),
                    session_not_closed("s1"),
                    code_line("NOT_FOUND", "x"),
                    committed_state("unknown"),
                    problems_line("[]"),
                    next_line("x"),
                    heading_line(HEADING_BACKUPS.get()),
                    legacy_data("3.5.0", "NOT_CONVERTED"),
                    database_damaged("PUBLISHED_UNREADABLE"),
                    doctor_conversion_unfinished("IMPORT"),
                    doctor_damaged("PUBLISHED_UNREADABLE"),
                    doctor_quick_check_failed("\"*** page 2\""),
                    doctor_database_unopenable("locked"),
                    recover_no_data_root("ATM_DATA_DIRECTORY_UNAVAILABLE"),
                    recover_admission_failed("Io"),
                    recover_record_unreadable("io"),
                    recover_list_failed("io"),
                    recover_unfinished("b1"),
                    recover_no_such_backup("b1"),
                    recover_backup_unusable("b1", "torn"),
                    recover_confirm_plan("b1", "manual", "2026-12-09", r"C:\N"),
                    recover_failed("io"),
                    recover_numbering(1000),
                    HELP.get().to_owned(),
                ];
                // 占位名与用法也要两种语言（纯 ASCII 的两边相同，不计）。
                for words in [usage::TASK_PATCH, usage::GROUP_TASK, arg::CODE] {
                    texts.push(words.get().to_owned());
                }
                texts
            }));
        }
        out
    }

    #[test]
    fn every_text_renders_in_both_languages() {
        let rendered = samples();
        let (zh, en) = rendered.split_at(rendered.len() / 2);
        for text in zh {
            assert!(!text.trim().is_empty());
            assert!(has_cjk(text.as_bytes()), "{text}");
        }
        for text in en {
            assert!(!text.trim().is_empty());
            assert!(!has_cjk(text.as_bytes()), "{text}");
        }
    }

    #[test]
    fn ascii_usages_read_the_same_in_both_languages() {
        for words in [usage::STATUS, usage::DOCTOR, arg::ID] {
            assert_eq!(
                scoped(Lang::ZhCn, || words.get()),
                scoped(Lang::En, || words.get())
            );
        }
    }
}
