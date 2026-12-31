# ADR-018：界面中英双语，Agent 侧文字保持中文

> 文中的 2.x → 3.0 转换、数据源冲突页已于 ATM-D-806 移除；语言提示的资格不再看 `source_root`，策略表现在是 107 项（去掉了不再产生的 `ATOMIC_BEGIN_REQUIRES_EXISTING_PROJECT`）。

状态：Accepted（2026-12-08，ATM-T-1232；随 3.3.0 发布）。经四轮独立复核（r4 APPROVED），r1～r4 评审意见与用户拍板已并入，逐条回应见文末「评审回应」。本 ADR 修订 [ADR-008](./ADR-008-chinese-fixed-ui.md) 的「中文 UI」部分：英文枚举、固定领域字段、集中映射、不裸露内部状态这几条照旧，只是「集中映射」从一份中文表变成中英两份目录。

## 背景

3.2 的用户可见文字全部是硬编码的简体中文：桌面界面（`packages/ui/src` 55 个文件、约 1180 行、860～930 条不重复文案，外加 `apps/desktop/src/renderer.tsx` 的窗口按钮）、原生部分（宿主托盘与对话框、`atm-setup`、根启动器、`atm.exe` CLI，约 200 条）、服务产生的错误提示（`service` / `domain` 里约 290 处 `DomainError`，一半是 `format!` 拼出来的），以及服务端生成、界面直接显示的少量说明文字（导入预览的警告、同步状态、数据源与坏库页的原因，见第 4 节清单）。

3.3.0 做完整英文化。范围外：手机端；所有给 Agent 看的文字（MCP 工具说明、错误信封里的 `message` 与 `fix.why`、brief 里拼出的文字、`ATM_AGENT_GUIDE`、Skills、`docs/`）。**Agent 经 MCP / Agent HTTP 拿到的内容不变**。现有的保护只覆盖了一部分：`http/tests/tools.rs` 逐字节比对的是 `tools/list` 快照，另两条检查输出 schema 与各 profile 的字节预算；运行时的错误信封、brief 与成功结果没有逐字节快照。本 ADR 因此另加等价测试（第 3 节第 6 条）。

调研时确认的几件事实，决定了下面的取舍：

- **界面的错误文字就是服务端的 `message`。** `ErrorState`、`MutationErrorAlert`、各处 `notify` 都直接显示 `error.message`。例外是 `presentation.tsx` 的 `agentIntegrationErrorMessage`：它在 message 里找码子串，换成界面自己写的、带修复步骤的中文。
- **同一个 `DomainError` 同时流向 Agent 和界面。** 界面的写入走与 MCP 工具同一个处理器（`ui-bridge/src/handlers.rs` 的 `tool()`），失败时得到工具信封，经 `envelope_reply` 转成 2.0 信封，逐项问题放在 **`details.issues`**；其余服务错误经 `domain_reply` 转换，`invalid_argument` 的逐项问题留在 **`details.problems`**。两条路径的形状不同。User 主体只在 `ui-bridge` 构造（P-003），所以 `ui-bridge` 是「这是给人看的」唯一可靠的判定点。
- **3.x 新增的错误码到界面时被抹成了 `INVALID_RESPONSE`。** `packages/client/src/http.ts` 用 `isAtmErrorCode` 对照 2.x 的 `ERROR_POLICIES`（108 个码，`domain/tests/errors.rs` 断言了这个数），而 Rust 目录有 126 个：`STORE_BUSY`、`DATABASE_DAMAGED`、`CLAIM_NOT_OWNED`、`WORK_ITEM_TERMINAL`、`SERVICE_UNAVAILABLE`、`TARGET_CHANGED`、`SCOPE_RESTORED`、`OPERATION_UNDONE_BY_RESTORE` 等 18 个码在客户端都变成了 `INVALID_RESPONSE`；`ui-bridge` 自己的 `DISPATCH_UNAVAILABLE`、`SYNC_UNAVAILABLE` 也一样。客户端只取 `code / message / details / retryable / request_id`，再加的字段会被丢掉。今天没人发现，是因为界面只看 message；一旦按码渲染，这就是缺陷。
- **语言必须在没有数据库时也拿得到。** 数据库读不出（`damaged-database`）、数据源冲突（`data-source-choice`）时界面照样要渲染，托盘照样要有菜单；`atm-setup` 与根启动器根本不连服务；CLI 只带 Agent 凭证。
- **WebView2 的 `navigator.language` 不能当用户的选择。** wry 0.55 建环境时固定用 `GetUserDefaultUILanguage()` 设 `CoreWebView2EnvironmentOptions.Language`，所以生产里它只反映 Windows 显示语言，反映不了应用内的切换；在 vite dev server + Playwright 里它是浏览器的 locale（Playwright 默认 `en-US`）。
- **CI 与发布验证跑在 GitHub 的 `windows-latest` 上**（`ci.yml`、`windows-release-validation.yml` 的 `pnpm release --full`；`publish-verified-release.yml` 是不跑界面的 Ubuntu job）。仓库没有固定、也没有检查 runner 的显示语言，按预期是英文，所以任何「跟随系统」的默认值在那里都会变成英文。现有大量测试用中文定位和断言：`packages/ui/test` 约 300 处、`apps/desktop/e2e` 约 350 处、`scripts/` 下驱动真实界面或按名字找文件的发布脚本（第 6 节逐个列出）、CLI / jobs 的 Rust 测试。测试必须显式固定语言。
- **中文状态叫法今天有三份映射。** `protocol/src/work-item.ts`（对外导出，桌面 `presentation.tsx` 与手机端在用）、`ui/src/task-progress.ts`（桌面进度徽章）、`protocol/src/work-item-operations.ts`（第三份，没有从包入口导出、也没有任何引用）。三者在 BACKLOG、READY、CLAIMED、IN_PROGRESS、BLOCKED、VERIFYING 上各不相同。

## 决策

### 1. 界面文案目录：自写，不引入依赖（用户已确认）

**不引入 i18n 库。** 目录就是 TypeScript 对象，带参数的条目是函数；复数、日期、数字、相对时间全部用 WebView2 自带的 `Intl`。运行时代码约 150 行。

| 方案                    | 体积（min+gz） | 缺 key / 拼错 / 参数类型                            | 额外构建                     | 结论                               |
| ----------------------- | -------------- | --------------------------------------------------- | ---------------------------- | ---------------------------------- |
| i18next + react-i18next | 约 20 KB       | 要做模块增强，900 多个 key 的模板字面量类型拖慢 tsc | 无                           | 多出的是用不到的后端、检测、懒加载 |
| react-intl（FormatJS）  | 约 30 KB       | 字符串 id，参数不进类型                             | 抽取工具链                   | ICU 对两种语言是过度设计           |
| Lingui / Paraglide      | 小             | 好                                                  | Babel/SWC 宏或 vite 编译插件 | 换来的东西自写也有                 |
| 自写（采用）            | 0              | `tsc` 直接检查：缺 key、多 key、参数个数与类型      | 无                           | 采用                               |

形状：

```ts
// packages/ui/src/i18n/zh-CN/projects.ts —— 中文是基准，类型从它推出来
export const projects = {
  title: "项目",
  trashToggle: (count: number) => `垃圾箱（${count}）`,
  importedAs: (code: string) => `已导入为新项目 ${code}`,
};

// packages/ui/src/i18n/en/projects.ts
import type { Messages } from "../types.js";
import type { projects as zh } from "../zh-CN/projects.js";
export const projects: Messages<typeof zh> = {
  title: "Projects",
  trashToggle: (count) => `Trash (${count})`,
  importedAs: (code) => `Imported as new project ${code}`,
};

// 组件里
const t = useT();
<h1>{t.projects.title}</h1>;
```

- **类型化的 key**：`Messages<T>` 把字符串条目映射成 `string`、函数条目保留参数、对象递归。函数条目的返回值按中文条目声明的类型分两类（T-1233 评审 r1 P2-03 细化，见文末「实施记录」）：中文声明返回 `string` 的是**纯文字条目**，两边都返回 `string`，调用处可以放进 `aria-label`、`title` 这类只收字符串的位置；其余（中文声明或推断为 `ReactNode`、元素）是**富文本条目**，两边各自可以返回字符串或 React 节点，调用处拿到 `ReactNode`。非函数的叶子只能是字符串。`en` 对象字面量少一个 key、多一个 key、参数不对都是编译错误；调用处是属性访问，拼错也是编译错误。没有字符串 key，就没有运行时查找与「key 不存在」的分支。
- **插值**：函数参数。需要富文本（例如句中嵌一个按钮名或 `<code>`）的条目返回 `ReactNode`，这类文件用 `.tsx`。英文要富文本而中文只是纯文字时，把中文条目的返回类型显式标成 `ReactNode`（`(cmd: string): ReactNode => …`），这个条目就成为富文本条目；不要为此把所有函数条目都放宽，否则所有 `aria-label={t.x(…)}` 都会类型报错。
- **复数**：英文条目里用 `plural(n, { one: "# task", other: "# tasks" })`（`Intl.PluralRules("en")`）；中文条目直接写模板字符串，不调 `plural`。
- **日期、数字、相对时间**：现有的 `formatTime`（`Intl.DateTimeFormat("zh-CN")`）、`mcp-bridge-panel` 的 `toLocaleString("zh-CN")`、`project-statistics-panel` 的 `toLocaleString()`、`reconciliation.ts` 与 `mobile-sync-support.ts` 两处手写的「刚刚 / N 分钟前」一起收进 `i18n/format.ts`，由 `useFormat()` 按当前语言取：中文 `zh-CN`；英文 `en-US`，统一 24 小时制（`hourCycle: "h23"`），月份用缩写（`Dec 8, 14:05`）。相对时间用 `Intl.RelativeTimeFormat(locale, { numeric: "auto" })`，「刚刚 / just now」仍是目录条目。`formatDuration` 的 `3h 12m` 本来就与语言无关，不动。
- **组织**：`packages/ui/src/i18n/` 下 `index.ts`（Provider、`useT`、`useFormat`、`useLanguage`）、`types.ts`、`format.ts`、`errors.ts`（第 3 节），以及 `zh-CN/<命名空间>.ts` 与 `en/<命名空间>.ts` 一一对应，各有一个 `index.ts` 汇总；语言本名与不翻译的专名（`ATM`、`MCP`、`Claude Code` 等）放在 `i18n/fixed.ts`。命名空间按功能区，与 `features/` 对齐：`common`、`status`、`shell`、`overview`、`projects`、`project`、`tasks`、`records`、`timeline`、`reconcile`、`knowledge`、`agents`、`settings`、`data`（备份、导入导出、数据源、库损坏）、`mobileSync`、`dispatch`、`errors`。
- **架构层次**：`i18n/` 是 `packages/ui` 的最底层能力，与 `contracts.ts` 同级。`architecture-policy.ts` 的 `uiSeamViolation` 现在只允许 `components/`、`hooks/`、`shell/`、`presentation.tsx` 依赖列明的低层模块，没有 `i18n/`，照 ADR 直接导入 `useT` 会报 `UI_SEAM_VIOLATION`。T-1233 把 `packages/ui/src/i18n/` 加进 `sharedLowLevelTargets`，也加进 `presentation.tsx` 的允许目标；同时给 `i18n/` 自己立规则：只能依赖 `i18n/` 内部、`react`（类型与 context），以及 `contracts.ts` 的类型导入，**不得**依赖功能页面、`shell`、`components`、`hooks`、`@ayanami-task/client`、`@tanstack/react-query`。错误渲染需要的错误形状在 `i18n/errors.ts` 里按结构定义（`{ code, message, reason?, details? }`），不导入客户端的类。这条规则配阳性对照：从 `i18n/` 导入一个功能页面、导入 `@ayanami-task/client` 必须变红。
- **600 行预算**：`source-size-budget.test.ts` 扫的是 `apps/*/src` 与 `packages/*/src` 下全部 `.ts/.tsx`，目录文件同样受限。按上面的切法，最大的命名空间（`tasks`，约 150 条）也在 250 行以内；超了就再按子区拆（`tasks/drawer.ts`），**不进 `architecture-exceptions.json`**。不用 JSON 目录绕开预算：JSON 表达不了参数类型。
- **命名规范**：命名空间与 key 用 camelCase，按「这段文字在界面上的角色」起名而不是复述内容（`emptyTitle`、`confirmTrash.message`、`actions.restore`、`notify.restored`），这样改措辞不用改 key；只给读屏的文字以 `Aria` 结尾；枚举的叫法用枚举值本身做 key 并写成 `Record<枚举, string>`（`t.status.workItem.BLOCKED`），新增枚举值时两种语言都会编译失败。跨功能区的通用词（确定、取消、重试、暂无、不可用）只放 `common`；拿不准是否通用的先放自己的命名空间，收尾时再合并。
- **非组件代码**：`presentation.tsx`、`reconcile-actions.ts` 这类纯函数显式接收 `t`（或 `Catalog`）参数，不用全局可变的「当前目录」——全局变量切换语言时不会触发重渲染。
- **状态里存描述，不存译好的字符串。** 组件状态里长期保存的展示文字，切换语言后不会更新：`settings.tsx` 把 memory profile 的错误转成字符串存进状态，`mobile-sync-pairing.tsx` 存已生成的错误句子。迁移时改成保存原始错误对象（或 `{ key, args }` 描述），在渲染时经 `t` / `errorText` 出文字。已经弹出的确认/输入对话框（`atm-dialogs.tsx` 保存调用时的标题与按钮名）是唯一的例外：对话框是模态的，打开期间用户点不到设置页的语言选择，而语言只能从那里切换（托盘没有语言项），所以不会出现「对话框开着时换了语言」。已经显示的 toast 同样保持原语言。
- **默认值**：React context 的默认值是中文目录。生产的根把 Provider 放在 `renderer.tsx` 的最外层，包住 `DesktopWindowChrome`、`AyanamiTaskManager`、`DesktopWindowEdges` 三个兄弟节点（窗口按钮现在是应用组件的兄弟，不在 `AyanamiTaskManager` 里面）。有测试断言窗口按钮的 `aria-label` / `title` 随语言变。没包 Provider 的单元测试自动是中文。
- **随语言变的逻辑**：个别逻辑本身绑着中文，例如 `sidebarProjectHint` 对长 ASCII 名称提示「建议改用简洁中文名称」——英文界面下长 ASCII 名称是常态，这条提示在英文下不出现。改文案时遇到这类就改逻辑，不硬翻。
- **数据不翻译**：项目名、任务标题、记录正文、Agent 写的进度都是用户/Agent 的数据，原样显示。服务端在数据里写下的默认值（例如 `work/create.rs` 自动建的里程碑标题「执行」）也是数据，不随语言变。服务端生成、但不是数据的说明文字按第 4 节处理。
- **中文状态叫法统一**（用户已拍板，以协议层为准，「认领」改「领取」，与工具说明和 Agent Guide 一致）。下表的中文是桌面中文目录的唯一来源；`protocol/src/work-item.ts` 的 `WORK_ITEM_STATUS_LABELS` 同步改成同一套（手机端在用它，`已认领` → `已领取` 对手机是顺带的一致化）；`work-item-operations.ts` 里**只删第 48～59 行那份重复的 `WORK_ITEM_STATUS_LABELS` 常量**（没有从包入口导出、没有任何引用），文件里的操作定义 `WorkItemOperations`、类型与函数原样保留——包入口、`inputs/task-patch.ts` 的操作集合、桌面 `task-actions.ts` 都依赖它们。

  同一模块里每个操作还带着中文按钮名 `ui.label` / `ui.labelByStatus`（领取、开始、释放过期领取、设为就绪、阻塞、等待 Agent、等待用户、提交验收、退回等 13 处）。它们的唯一使用者是桌面的 `task-actions.ts`，手机端不用。迁移后 `task-actions.ts` 只用操作定义里的语义字段（`visibleFrom`、`requiresStaleClaim`），按钮文字按操作标识从目录取：`t.tasks.operations[operation]`，写成 `Record<WorkItemOperation, string>`；按状态变化的叫法放在 `t.tasks.operationsByStatus`。`protocol` 里的中文 `ui.label` 留给 2.x 实现，不动。

  桌面不再引用 `protocol` 的任何中文叫法：有一条守卫扫 `packages/ui/src`，禁止导入 `*_LABELS`，也禁止读取 `.ui.label` / `.labelByStatus`。由 T-1233 一次做完，各并行批次开始前就定稿。

  | 状态          | 中文（统一后） | 现在的出入                                                                                                   | English          |
  | ------------- | -------------- | ------------------------------------------------------------------------------------------------------------ | ---------------- |
  | BACKLOG       | 待整理         | `task-progress.ts`：待规划                                                                                   | Backlog          |
  | READY         | 可开始         | `task-progress.ts`：待开始                                                                                   | Ready            |
  | CLAIMED       | 已领取         | `work-item.ts`：已认领                                                                                       | Claimed          |
  | IN_PROGRESS   | 进行中         | `task-progress.ts`：执行中                                                                                   | In progress      |
  | BLOCKED       | 受阻           | `work-item-operations.ts`：已阻塞（删除）                                                                    | Blocked          |
  | WAITING_USER  | 等待用户       | 一致                                                                                                         | Waiting on you   |
  | WAITING_AGENT | 等待其他 Agent | `work-item-operations.ts`：等待 Agent（删除）；进度徽章的「等待 Agent」是 `waitingOn` 的叫法，不是状态，保留 | Waiting on agent |
  | VERIFYING     | 待验收         | `task-progress.ts`、`work-item-operations.ts`：验收中                                                        | In review        |
  | DONE          | 已完成         | 一致                                                                                                         | Done             |
  | CANCELLED     | 已取消         | 一致                                                                                                         | Cancelled        |

  受影响的现有中文文案：`packages/protocol/src/work-item.ts`（CLAIMED）；`packages/protocol/src/work-item-operations.ts`（只删第 48～59 行的重复常量，其余保留）；`packages/ui/src/task-actions.ts`（按钮文字改从目录取，见上）；`packages/ui/src/task-progress.ts` 的 `phaseLabels`（四处）；`packages/ui/src/features/project-progress-strip.tsx:29` 口径说明里的「验收中」；`packages/ui/src/routes/app-router.tsx:118` 活动任务页说明里的「验收中」；`packages/ui/src/features/project-task-views.tsx:227` 看板的「待开始」列——它把 BACKLOG 与 READY 合成一列，不是状态名，改叫「未开始」，免得与「可开始」混淆；`apps/mobile/src/data/snapshot.ts:113` 注释里的「已认领」。

  受影响的测试：`packages/ui/test/task-progress.test.ts`（第 24、47、58、60、62 行的「验收中」「执行中」）；`packages/ui/test/project-progress-strip.test.ts`（第 46、52 行）；`apps/desktop/e2e/desktop.spec.ts:2419`（看板列「待开始」→「未开始」）。已经使用目标叫法的断言（`desktop.spec.ts` 15 行、`overview-feature.test.ts` 8 行、`project-switch-loading.test.ts` 9 行、`project-progress-strip.test.ts` 5 行、`mobile-sync-panels.test.ts` 1 行、`reconcile.spec.ts` 1 行）在改动后重跑确认，预期不用改。`packages/ui/test/task-actions.test.ts`（13 处中文按钮名，用例名是「projects status-specific labels … from the registry」）改为断言标签来自目录：中文结果与今天逐条相同，再加一组英文。手机端补一条回归用例 `apps/mobile/test/labels.test.ts`：`CLAIMED` 显示「已领取」，其余九个状态与统一表一致。

### 2. 语言设置：宿主持有，存在 3.x 根下的偏好文件里

**取值**（用户已拍板为三项）：偏好 `"system" | "zh-CN" | "en"`，生效语言 `"zh-CN" | "en"`。

**存放**：`N\preferences.json` 里的 `language` 字段（`N` = `%LOCALAPPDATA%\AyanamiTaskManager3`，测试用 `ATM3_DATA_DIR` 换掉；安装版与便携版共用），临时文件 + rename 原子写（沿用宿主 `health::write_atomically` 的写法）。不放 `N\runtime\`（那里是 `daemon.json`、`host.json` 这类随进程生灭的文件），也不放安装根的 `state\`（便携版换目录就丢）。不进 core 的 `settings` 表，理由：

- 库读不出、数据源冲突、服务还没起来时都要用它，`atm-setup`、根启动器、CLI 也要用它——这些都拿不到数据库或没有 User 能力；
- 它与「登录自启动」（宿主本地）、主题（界面本地）同属外壳偏好，不是项目事实；放进库会被整库备份的恢复回滚；
- 不用注册表：现有的自启动与安装登记写在 `HKCU`，同一 Windows 用户的所有进程共享，开发机上的测试与烟测会读到用户自己的选择，结果不确定；文件在 `ATM3_DATA_DIR` 里，沙箱天然隔离。

**与数据的关系**：整库备份与恢复（在线、离线 `atm recover`）只动 `N\data`，不备份也不恢复偏好；把整个 `N` 搬走会带上偏好；只迁移数据库（项目包导入导出、2.x 转换）不带偏好；卸载与数据一样保留它。

**解析**（新 crate `atm-locale` 的 `resolve(n: &Path) -> Resolved`，宿主、`atm-setup`、根启动器、CLI、`jobs` 共用）。**只读 `N` 下的偏好文件与系统语言，不看 2.x 根 `L`，也不看数据库**——它的结果与有没有旧数据无关，测试只隔离 `N` 就够了：

1. 环境变量 `ATM_LANG`（`zh-CN` / `en`，其他值忽略并记日志）：给测试与 CI 钉语言，也给想临时换语言的用户；
2. 偏好文件里的显式选择 `zh-CN` / `en`；
3. 偏好是 `system`、没有文件、或文件读不懂（记日志，**不覆盖**，等用户下次在设置里选择时再重写）：取 Windows 显示语言——`GetUserPreferredUILanguages(MUI_LANGUAGE_NAME)` 的第一项，失败时退回 `GetUserDefaultUILanguage()`。主语言是 `zh` 的用中文（含 zh-TW / zh-HK / zh-MO，用户已拍板繁体系统显示简体中文），其余用英文；两个 API 都失败时用英文。不用 `GetUserDefaultLocaleName`：那是区域格式，不是显示语言。

`Resolved` 带上来源（`Env` / `Preference` / `System`），宿主据此告诉界面当前语言是不是被 `ATM_LANG` 强制的。系统语言的读取经一个可注入的函数，单元测试覆盖 `zh-CN`、`zh-TW`、`zh-Hans-SG`、`en-US`、`ja-JP`、两个 API 都失败几种输入。每个进程在启动时解析一次；宿主在用户切换时更新进程内的值（`atm-locale` 的线程安全全局状态，通知观察器在后台线程也读它）。

**升级的老用户**（用户已拍板：不区分新老用户，没有偏好文件时一律跟随系统）。影响面：显示语言是英文、但一直在用中文界面的用户，升级到 3.3.0 后第一次打开会看到英文。更新安装器先于宿主运行，同样是英文。建议用一个不打扰的提示把他们带回去：

- **「是不是老用户」在任何发布动作之前记下。** 宿主拿到的 `Booted` / `Started::Serving` 不带来源；服务起来之后再看库在不在也不行，因为新装此时也已经有库了。r2 版本让 runtime 在本次启动循环里得出来源，但这还不够：`fresh_install` 先持久化库与发布状态，然后才 `continue` 到开放入口；如果在这两步之间中断，下次启动直接走 `Published`，就会被当成老用户。

  所以资格不靠本次循环里做了什么，而是靠「这台机器第一次运行 3.3、在动任何数据之前」看到的样子：
  - **第一步，首次运行、启动 runtime 之前。** 宿主发现没有偏好文件时，**在启动 runtime 之前**先只读地看一次 `N`，立即原子写下 `{"language": "system", "languageNotice": "undecided", "hadData": <bool>}`：
    - `hadData` 为真，满足任一即可（ATM-T-1378 起启动不再隔离、不再有封存意图，清单对不上时照常服务原来的库；下面的 `Quarantine` 与封存意图是当时的行为。r4 P2-01：只看清单会漏认「清单缺失但发布物仍在」的老用户——启动判定对这种情况走 `Quarantine` 后重新建库，`source_root` 仍为空，第二步就判不出来）：
      - 转换清单 `read_manifest` 是 `Present`（任何阶段）或 `Corrupt`；
      - 发布物存在：`N\data` 非空，与启动判定的 `publication_exists` 同一口径；
      - 封存意图文件存在（`ResumeSeal` 的依据）；
      - 以上任何一项**读不出**（`read_dir` 或读文件报 `NotFound` 以外的错误）。未知一律按「有过数据」处理，不静默折成新装；`publication_exists` 现在把读错误当成「不存在」，这里不能直接复用它的布尔结果，要另写一个区分三态的版本。
    - 只有清单 `Missing`、发布物目录不存在或为空、没有封存意图，三者都确定时，`hadData` 才为假。
    - 这一步先于 `FreshInstall`、转换与 `FinishPublishing` 的一切副作用。中断在它之前，下次看到的仍是同一个干净的 `N`；中断在它之后，`hadData` 已经落盘，后面无论在发布的哪一步中断、恢复时走 `Restart`、`FinishPublishing` 还是直接 `Published`，都不会改变它。
  - **第二步，第一次进入 `Serving` 时。** `languageNotice` 还是 `undecided` 的话，定成 `pending` 或 `none` 并写回：
    - `pending` 的条件：生效语言来自系统（不是 `ATM_LANG`）且是英文，并且 `hadData` 为真，或者当前清单的 `source_root` 不为空。`source_root` 不为空说明数据是从 2.x 转换来的，只有转换会写它；`FreshInstall` 写的是 `None`。
    - 这里不单凭 `source_root` 为空就判新装：用了很久的 3.x 新装用户也是空的，他们靠 `hadData` 认出来。
    - 其余（新装、中文系统、`ATM_LANG` 钉住）都是 `none`。
    - 坏库、数据源冲突不进 `Serving`，`undecided` 保持到恢复或选定之后第一次真正服务时再定；`hadData` 在第一步已经固定，不受这期间的隔离、重转影响。
  - 这样不需要给 runtime 加 `BootOrigin` 接口，r2 版本的那套做法撤回；`FinishPublishing` 也就不需要单独归类。

- **横幅的可见状态与持久记录分开。** 持久记录只表示「用户处理过没有」，**只在用户操作时改**：
  - 点「切换为简体中文」：先 `setLanguage("zh-CN")`，再调桥方法 `ackLanguageNotice()` 记成 `done`；
  - 点关闭：只调 `ackLanguageNotice()`。
  - 挂载、显示都不写记录。横幅是否可见只是界面的内存状态：`pending` 时显示，用户操作后隐藏。
  - 关窗会销毁整个 WebView，所以没处理过的横幅在关窗再开后照样出现，直到用户处理为止。后台启动（登录自启、`--background`）、启动失败、窗口显示前退出，都不改记录，下次开窗照样提示。
- **形式**：不走现有的 toast（`notice-lifecycle.ts` 的 2800 ms 定时器），是外壳顶部的一条横幅，没有自动消失的计时，不弹模态框。中英两行并列，中文那一行取自中文目录，所以不需要守卫豁免：「The interface now follows your Windows display language. / 界面语言现在跟随 Windows 显示语言。」带一个按钮「切换为简体中文」和关闭。
- **用例**：
  - 新装英文系统不提示，包括三个中断点：第一步写盘前中断、发布未完成时中断（`PUBLISHING`、尚未改名）、发布完成但尚未进入 `Serving` 时中断。
    - **每个中断用例都按顺序断言三件事**：先断言恢复后真的进入了 `Serving`；再断言数据来源仍是新装（清单 `source_root` 为空，偏好文件里的 `hadData` 为假）；最后才断言没有横幅、记录为 `none`。启动失败时自然没有横幅，不能算通过。
    - **前置缺陷（r4 P2-02）**：「发布未完成」这一点现在恢复不了。`fresh_install` 先写 `PUBLISHING` 清单、再把 staging 改名发布；中断在两者之间时，启动判定是 `Startup::Restart`，runtime 把它与首次转换合并处理，丢弃尝试后调用 `cv::run` 做 2.x 转换。转换要求 2.x 的 `registry/registry.sqlite`，纯新装没有，恢复失败。这是既有的恢复缺陷，不是本 ADR 引入的。修复要求：`Restart` 时清单的 `source_root` 为空，就丢弃尝试后走 `FreshInstall`，不进转换；有自己的回归用例（不依赖语言功能）。修复与这条用例的验收归 T-1235（见第 7 节）；修好之前，这条用例不得以「跳过」或「未提示」记为通过。
  - 已有 3.x 发布物、清单缺失或损坏、没有偏好文件的英文系统：`hadData` 为真；启动走 `Quarantine`、隔离后重新建库，第一次进入 `Serving` 时资格为 `pending`，横幅出现。
  - 新装第一次在后台启动、之后再开窗，不提示。
  - 已有 3.x 数据的英文系统：提示，处理之前每次开窗都在；处理后重启不再出现。
  - 2.x 转换来的，包括转换中断后恢复的：提示。
  - 横幅挂载后不改记录；关窗再开仍在；点关闭后横幅消失、记录为 `done`。
  - 按钮保存语言并记录。
  - `ATM_LANG=en` 时不提示；中文系统不提示；偏好文件损坏时不覆盖，也不提示。

**界面读写**：

- 宿主建 WebView 时把 `{ preference, resolved, source }` 写进注入脚本（`bridge::INIT_SCRIPT` 从常量改成按语言生成），`window.ayanamiDesktop.language` 在首帧之前就有，不会先闪一屏错的语言；渲染器启动时设置 `document.documentElement.lang`，每次切换再更新一次（`index.html` 里写死的 `zh-CN` 只是兜底）。
- 新增宿主本地方法 `setLanguage(preference)`（`bridge.rs` 的 `Local`，参数只认三个值）：写文件、更新进程内的当前语言、重建托盘菜单与提示、返回新的 `{ preference, resolved, source }`。界面收到后切换 Provider 的状态，整棵树重渲染，即刻生效，不重载页面。
- **`ATM_LANG` 存在时**：设置照样保存偏好，但生效语言不变——环境变量优先级最高，返回的 `source` 仍是 `Env`。语言选择旁放一个 info 图标，tooltip 说明当前被 `ATM_LANG` 固定，不加常驻说明文字。
- 设置页「维护与 Windows」一节，自启动旁边加一行语言选择（自绘 `AtmSelect`，与该节已有控件同一套外壳）：跟随系统 / 简体中文 / English。语言名用各自的本名，不翻译。
- 没有宿主桥的浏览器模式（vite dev server、e2e、README 截图）：`?lang=` → `localStorage["atm.language"]` → `navigator.language`。只有这条路径读 `navigator.language`。

**宿主**：托盘（`tray.rs` 的菜单本来就按快照重建，切换时多一次重建）、宿主对话框、Toast 通知（`jobs/src/notify.rs`）、更新提示都在用到时读 `atm_locale::current()`。

**atm-setup / 根启动器**：启动时 `resolve(v3_root)`，只读，不写偏好文件。

**CLI**：自己的输出（帮助、用法错误、`doctor` / `recover` 的说明）按 `resolve` 的结果；`--json` 的字段名与错误码不变。经 Agent HTTP 转来的服务端 `message` 属于 Agent 路径，保持中文——作为 3.3.0 的已知限制接受（用户已拍板），CLI 同时打印错误码。

**开始菜单「ATM 修复」快捷方式**（用户已拍板：新安装按安装时语言命名，已有安装不改名）：

- `setup/src/env.rs` 的 `REPAIR_SHORTCUT_NAME` 改成两个候选：`ATM 修复.lnk` 与 `ATM Repair.lnk`。`Env::repair_shortcut()` 先看开始菜单目录里已有哪一个，有就沿用（升级、修复、回滚都不改名）；都没有时按安装器的生效语言选。
- **不另存名字，以开始菜单里实际存在的文件为准。** `install.json` 是事务日志（`Transaction`，每次安装新建一笔、整体保存），不是长期配置，所以不往里存永久字段。
  - 开始菜单目录的定位从 `setup/src/env.rs` 挪到 `atm-install-state`：`%APPDATA%\Microsoft\Windows\Start Menu\Programs\ayanami`，演练沙箱经 `ATM_SETUP_SANDBOX`。安装器、根启动器、宿主、`jobs` 共用这一份。
  - `atm_install_state::repair_entry()` 每次现查：恰好有一个候选文件就用它；两个都在（只会出现在被打断的事务或手工复制之后）就用与当前语言相符的那个，下一次安装或修复会删掉另一个；都不在（便携版、被用户删掉）就用当前语言的默认名。
  - 返回的是文件名（含 `.lnk`）；提示里显示开始菜单项的名字，即去掉扩展名：「ATM 修复」或「ATM Repair」。
  - 根启动器在**读不了安装记录**时恰好要显示修复入口：这条路径只查文件，不依赖记录，照样能给出真实存在的名字。
  - 根启动器、宿主、`jobs/src/update.rs` 里「请运行开始菜单里的「…」」这类提示都调它。这样英文界面配中文名快捷方式时，提示指向的仍是真实存在的那一个。
- **事务内固定选择。** 安装器在 LOCK 时调一次 `repair_entry()` 决定这笔事务用的名字，记进**这笔事务**的 `Transaction`（可选字段 `repairShortcut`，`#[serde(default)]`，旧日志读出来是 `None`）。同一事务的续做、`--recover`、撤销都用它，不会中途换名；`None` 时按上面的规则现查。下一笔事务重新决定，并因「沿用已有文件」的规则得到同一个名字。
- **所有写快捷方式的入口都走同一个选择。** 快捷方式只在 `setup/src/register.rs` 的 `register::commit` 里写，它有三个调用方：事务提交（`txn.rs`）、提交登记失败后的补做（`commit_pending` 的重试）、以及不开事务的 `--repair`（`maintain.rs`）。`register::commit` 改为接收名字参数，三个调用方都从同一个函数取：`chosen_repair_name(txn: Option<&Transaction>)`——有事务且记了名字就用它，否则现查 `repair_entry()`。`--repair` 因此同样「已有文件优先」，不会把用户的中文名改掉。
- 用例：中文名快捷方式 + 英文环境的升级不改名、不多出第二个；中文名快捷方式 + 英文环境 + 安装记录缺字段 / 损坏，根启动器的提示仍是「ATM 修复」；两个候选同时存在时按语言取一个，下一次修复后只剩一个；事务中途失败、`--recover` 后名字不变；回滚恢复到事务前的那一个。
- 事务快照（`snapshot.rs` 的 `shortcut_paths`）与卸载都覆盖两个候选路径，回滚与卸载不会漏掉另一个名字。
- `scripts/product-install-sites.ts` 的 `REPAIR_SHORTCUT_NAME`（「卸载后还剩什么」的查找依据，与 `env.rs` 有用例核对）改成同一对候选，否则卸载后残留的 `ATM Repair.lnk` 会被漏查；`apps/desktop/test/product-install-sites.test.ts` 的核对随之改成比对两个名字。
- `scripts/install-drill.ts:837` 固定读 `ATM 修复.lnk`：改为按演练的 `ATM_LANG` 期待对应名字，并加一个升级场景：已有中文名的快捷方式，英文环境升级后仍是中文名，且不多出第二个。`scripts/distribution-installed.ts` 的「开始菜单有应用与「ATM 修复」」检查同样按候选查。
- 读快捷方式一律走现有的 `Shell.Application` 路径：中文名的 `.lnk` 在英文系统上经 `WScript.Shell` 读回是空的（`scripts/windows-text.ts` 记录的 W8 事故）。

### 3. 核心错误提示：界面按错误码渲染，服务端 message 保持中文

比较过两种做法：

|                | A：`ui-bridge` 按语言渲染 message                       | B：界面按 `code` + `details` 自己渲染（采用）                                            |
| -------------- | ------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| Agent 内容不变 | 要保证只在 User 路径换文字，靠纪律                      | 服务端 message 一个字不动；再加等价测试兜底                                              |
| 英文写在哪     | Rust 里另起一份目录，与界面目录两套术语                 | 与其余界面文案同一份目录、同一张术语表、同一条 key 守卫                                  |
| 改动面         | 约 290 个构造点都要给出英文（一半是 `format!`）         | 按码写约 60 条，通用码的少数构造点补一个子码                                             |
| 中文界面       | 要么重写一遍中文，要么回退原文                          | 原样显示服务端 message，零回归                                                           |
| 精确度         | 每处都能写到最具体                                      | 通用码（`INVALID_ARGUMENT`、`VALIDATION_ERROR`、`NOT_FOUND`）只到「哪个字段 / 哪类对象」 |
| 以后加错误     | 每个新错误都要两种语言，负担落在给 Agent 写的服务代码上 | 新码不写英文就走兜底文字，守卫提醒补齐                                                   |

在 290 处里，`session.rs`、`review.rs`、`rebind.rs`、`http` 下的约 80 处只有 Agent 碰得到（User 没有 session，也不提交复核）；剩下的大多是参数与 schema 校验，界面的表单在提交前已经挡住。界面真正可能显示的是约 60 个码：版本冲突、找不到、生命周期冲突、非法状态转换、依赖环、完成门槛、备份与导入的各种失败、库忙、库损坏等，而它们大多一码一义。

**决定采用 B**。错误契约在 T-1233 里定稿，T-1236 往里填内容：

1. **领域错误的策略契约不动；显示用的码另起一套。** `packages/errors` 的 `ERROR_POLICIES`、`AtmErrorCode`、`isAtmErrorCode`、`errorPolicy` 与 `AtmError` 构造器保持原样：它们是 2.x TS 实现（`application`、`mcp`、`agent-dispatch`、`domain` 等包，3.x 用它们生成夹具与跨实现对照）的策略表，`AtmError` 构造时按码取默认的 `httpStatus` / `retryable`。如果只把识别集合扩大到界面专有码，识别通过、策略却查不到——评审在内存里扩大判断后构造一个不带 `retryable` 的 `SYNC_UNAVAILABLE`，得到的是 `TypeError: Cannot read properties of undefined (reading 'retryable')`，原错误被二次异常盖掉。`domain/tests/errors.rs` 的「TS 恰为 108 个、每个都在 Rust 目录里」也照旧。
   - 界面要显示的码是一个**独立的字符串联合** `DisplayErrorCode`，定义在 `packages/ui/src/i18n/error-codes.ts`：Rust `ErrorCode::ALL` 的 126 个，加上界面专有码。界面专有码包括：宿主桥的 `SERVICE_BUSY`、`SOURCE_CONFLICT`、`SOURCE_CHOICE_RUNNING`、`SOURCE_NOT_IN_CONFLICT`；`ui-bridge` 的 `DISPATCH_UNAVAILABLE`、`SYNC_UNAVAILABLE`；Agent 集成码（`KIMI_CODE_CONFIG_INVALID_JSON` 等）；更新状态码（`CHECK_FAILED`…`UPDATE_INSTALLED`，即 `jobs/src/update.rs` 里 `action_for` 现有的键，在 T-1233 冻结）。它只用于取文字，没有策略，也不参与任何构造器。
   - 守卫：`domain/tests/errors.rs` 新增一条，像现有用例读 `packages/errors` 那样解析 `error-codes.ts`，断言 Rust 目录里的每个码都在 `DisplayErrorCode` 里。
2. **客户端贯通。** `AyanamiClientError` 增加两个字段：`rawCode: string`（服务端信封里原样的码，认不认识都保留）与 `reason: string | null`；`requestJson` 读 `error.reason`。`code` 的取法不变：认识的是 `AtmErrorCode`，不认识的照旧落成 `INVALID_RESPONSE`，构造时走 `INVALID_RESPONSE` 的策略，不会查不到默认值。`errorText` 一律按 `rawCode` 取文字。`ui-bridge` 的 `error_reply` 总是写出布尔的 `retryable`，所以界面专有码经客户端时也不依赖默认策略。宿主桥直接拒绝的调用（`__atmBridge` 抛出带 `code` 的 `Error`）不经 `requestJson`，`errorText` 把那个 `code` 当作 `rawCode`。
   - 客户端用例：界面专有码、不带 `retryable` 的应答能正常构造，`code` 为 `INVALID_RESPONSE`、`rawCode` 为原码；完全未知的码保留 `rawCode`；认识的 3.x 领域码（如 `STORE_BUSY`）同样保留 `rawCode`，按它取到英文。
3. **逐项问题归一。** `i18n/errors.ts` 的 `issuesOf(details)` 统一读 `details.issues`（工具信封路径）、`details.problems`（`domain_reply` 路径）与 `details.field`（`VALIDATION_ERROR`）。`ui-bridge` 的两种形状保持不变，因为 2.0 形状是兼容契约（06 T-COMPAT）。
4. **`errorText(error)`**：所有显示错误的地方都经过它（`ErrorState`、`MutationErrorAlert`、`notify`、`agentIntegrationErrorMessage`、`problemText`）。
   - **界面专有码**（第 1 条的清单）中英两种语言都取目录。今天 `agentIntegrationErrors` 里那几句带修复步骤的中文原样搬进中文目录，有兼容测试锁住它们。
   - **领域码**：中文返回 `error.message`，与今天相同；英文取 `t.errors.code[code]?.(details, reason)`，没有就是兜底的 `t.errors.fallback(code)`（「Something went wrong (CODE).」一类，带上码便于排障）。`INVALID_ARGUMENT` / `VALIDATION_ERROR` 用 `issuesOf` 说出是哪个字段。
5. **通用码的子码只给界面。** `DomainError` 加一个 `reason: Option<&'static str>`；`Envelope` 里同名字段 `#[serde(skip)]`，MCP 的 `tool_result` 拼 `content[].text` 时只用 code、message、fix、problems，也不碰它。只有 `ui-bridge` 的 `domain_reply` / `envelope_reply` 把它写成 2.0 信封里新增的 `error.reason`。只在界面确实会遇到的通用码构造点补子码，估计 30～40 处。
6. **Agent 内容不变的测试**（`http/tests` 新增）：取一组有代表性的错误（带与不带 `reason`、带逐项问题的 `INVALID_ARGUMENT`、`committed` 为真、带 `fix.call` 的），分别经 Agent HTTP 的应答体、MCP `tools/call` 的 `content[].text` 与 `structuredContent` 序列化，断言带 `reason` 与不带 `reason` 的两份**完整字节相等**。正向测试：同一批错误经 `ui-bridge` 的两条 reply 路径，`error.reason` 都在。变异验证：把 `reason` 错写进 `details`，等价测试必须变红。Agent HTTP 一侧目前直接序列化信封（`reply()` 用的也是同一份 serde 序列化，`reason` 为 `#[serde(skip)]`）；改为经实际 `reply()` 比较响应体、状态与相关头，并在实际响应路径注入泄漏验红，列为 T-1236 开始填充子码时的验收项（见文末「实施记录」的后续事项）。
7. **端到端用例**：Rust 测试把 `ui-bridge` 两条路径的真实应答（含一个未知码）写成向量文件（沿用仓库里 `tests/data/*-vectors.json` 的做法，`ATM_*_BLESS=1` 重写），TS 测试读向量，经 `requestJson` → `errorText` 在中英两种语言下核对输出。
8. **成功应答与持久化文本里的说明**见第 4 节。

代价（用户已拍板作为 3.3.0 的已知限制接受）：英文界面在通用码上没有中文那么具体；同一提示的中英内容不完全对等。英文的兜底仍然给出码与字段，排障需要的信息不缺。

### 4. 服务端生成、界面直接显示的文字

这些文字不在 JSX 里，迁走中文字面量也不会被翻译，也不都是用户数据。T-1233 交付下面的清单作为测试夹具的依据，T-1236 按「翻译方式」一栏改造；实施中新发现的条目补进清单。

| 显示位置                                                                                                     | 生产者                                                                                                                                     | 结构化标识                                                                                                                                                                                                   | 翻译方式                                                                                                            |
| ------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------- |
| 导入预览的「注意：…」（`project-data-modal.tsx:338`）                                                        | `service/src/work/import.rs` 的 `plan.warnings`（第 185、237 行等）                                                                        | 服务内部生成结构化警告 `{ code, line? }`，**只由 `ui-bridge` 写进界面应答**的 `warningCodes`；`plan_view` 与 Agent HTTP（`rest.rs` 路由 25，CLI `import --preview` 走它）的应答形状不变，`warnings` 仍是中文 | 界面按 `code` 取文字，没有 `warningCodes` 时显示原文                                                                |
| 手机同步状态的失败原因、配对失败（`mobile-sync-support.ts:63` 的 `problemText`、`mobile-sync-pairing.tsx`）  | `sync` 的状态（字符串或 `{code, message}`）、宿主桥错误                                                                                    | `code`（`problemText` 现在把对象抽成 `message`、配对错误提前丢了码，改为保留整个错误）                                                                                                                       | `errorText`；只有字符串、没有码的按诊断文本处理                                                                     |
| 数据源冲突页（`data-source-choice`）                                                                         | 宿主 `app.rs` 的 `data_source()`：`cause`、`reason`、`error`                                                                               | `cause` 已经是码（`conflict_cause`）；`error` 是宿主桥错误                                                                                                                                                   | `cause` 与 `error` 按码；`reason` 是诊断文本                                                                        |
| 坏库恢复页（`damaged-database`）                                                                             | `app.rs` 的 `damaged_backups()`：`reason`、`backupsError`、每份备份的 `status` 与 `problem`（`store/src/recover.rs` 的自由文本）           | `status`（`USABLE` / `UNUSABLE`）是码                                                                                                                                                                        | `status` 按码；`reason`、`backupsError`、`problem` 是诊断文本                                                       |
| 更新状态（设置页、托盘、Toast）                                                                              | `jobs/src/update.rs` 的 `code` + `action_for(code)`                                                                                        | `code`                                                                                                                                                                                                       | 界面按 `code`；原生侧的文字归 T-1235 的 `i18n.rs`                                                                   |
| 派单记录的结束原因（`dispatch-panel.tsx:290` 的 `run.error`）                                                | `dispatch/src/dispatcher.rs` 写进历史的自由文本；同一个 `error` 也进手机快照（`sync/src/snapshot.rs` 按字段挑选，只取 `error`）            | 派单记录新增可选字段 `errorCode`；手机快照照旧逐字段挑选，不带它；派单的界面路由只有 User 能调                                                                                                               | 界面按码，旧记录显示原文                                                                                            |
| 工程统计的不可用说明                                                                                         | `service/src/read/metrics.rs` 的 `message`（例如「项目没有源码目录」）                                                                     | 同一应答里的状态字段                                                                                                                                                                                         | 界面按状态取文字                                                                                                    |
| 时间线事件正文（`timeline-events.ts` 的 `presentTimelineEvent`；全局时间线、总览「最近变化」、项目页时间线） | `service/src/read/present.rs` 拼成的中文 `title` / `detail`，嵌着任务标题、Agent 写的进度说明与「已被恢复撤销」标注（实施中发现，第 3 批） | `present.rs` 的 `facts()`：只挂在界面路由（`ui_events`、总览 `feed_rows`），含 `title`、`summary`、`from`/`to`、`relations`、`undone` 等                                                                     | 中文照旧显示 `detail`；英文由 `timeline.sentence` 按事件类型拼句，用户数据原样包在 `data-user-content` 里（T-1240） |

**界面专用元数据只在界面边界加上。** 本 ADR 为翻译新增的结构化字段，都不进共享的服务输出，只在界面一侧挂上：

| 新增字段               | 挂在哪里                                                    | 不进哪里                                                                                                                                         |
| ---------------------- | ----------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| `error.reason`         | `ui-bridge` 的 `domain_reply` / `envelope_reply`            | Agent 信封（`#[serde(skip)]`）                                                                                                                   |
| `warningCodes`         | `ui-bridge` 路由 25 的处理器，与它现在补字段的方式相同      | `plan_view` 本身；Agent HTTP 路由 25（`Disp::Au`，两边共用 `preview_import`）                                                                    |
| 派单记录的 `errorCode` | 派单历史与派单状态的界面路由                                | 手机快照（逐字段挑选）；Agent HTTP（派单状态路由是 `Disp::U`，Agent 侧 404）                                                                     |
| 时间线事件的 `facts`   | `ui-bridge` 的项目事件路由（`ui_events`）与总览 `feed_rows` | Agent HTTP 项目事件页与 MCP `atm_delta`（共用 `delta::events`，`facts` 只作平行字段、不序列化；`http/tests/timeline_equivalence.rs` 逐字节钉住） |

做法：服务内部给共享入口一个返回结构化附加信息的变体，例如 `preview_import_detailed` 返回 `(Value, Vec<ImportWarning>)`；原来的 `preview_import` 包一层、丢掉附加信息，Agent HTTP 继续调原来那个，签名与输出都不变。

测试（`http/tests` 与 `ui-bridge/tests`）：

- **导入预览**：取带警告（首个标题前有任务、未识别到标题两种）与不带警告的真实内容，断言 Agent HTTP 应答体与改动前的向量逐字节相同，`ui-bridge` 应答里 `warningCodes` 与 `warnings` 一一对应。
- **派单**：断言手机快照的派单字段集合不变。
- **新增字段的总规则**：以后再给翻译加元数据，只要它会经过 Agent HTTP 或 MCP 成功结果（`content[].text` 与 `structuredContent`），就要配同样的等价测试。导入预览与派单都不是 MCP 工具（当前 `tools/list` 只有 13 个 `atm_*`），不涉及 MCP 成功结果。

**诊断文本的展示政策**：I/O 错误、路径、存储层给出的原因这类原样转述的诊断，在界面上放进一个标了翻译后标题的「详情」区（等宽字体，元素带 `data-diagnostic`），**不翻译**。英文界面里这块可能出现中文，属于预期；「英文渲染不漏中文」的检查跳过 `data-diagnostic` 元素。主句（发生了什么、该做什么）一律来自目录。

### 5. 守卫

**TS：生产代码不得有中文字面量**（`packages/ui/test/i18n-literal-guard.test.ts`）

- 扫描面：`packages/ui/src/**/*.{ts,tsx}` 与 `apps/desktop/src/renderer.tsx`。断言扫描面不少于 60 个文件，且包含几个点名的文件（`features/settings.tsx`、`shell/sidebar.tsx`、`renderer.tsx` 等），防止扫描根被改错或移除后永远是绿的。
- 用 TypeScript 编译器 API 遍历 AST，只看 `StringLiteral`、`NoSubstitutionTemplateLiteral`、模板字符串的头与每一段、`JsxText`、JSX 属性的字符串值。注释不是 AST 节点，天然豁免，不靠正则去猜什么是注释。
- 字符集：`/[\p{Script=Han}\u3000-\u303F\uFF01-\uFF5E]/u`（汉字、全角标点「，（）：」等）。必须带 `u` 标志：本次调研里 grep 的 `\x{4e00}` 在本机 locale 下就静默失效过一次。
- 豁免只有三类，都按路径写死：`i18n/zh-CN/**`；`i18n/fixed.ts`（语言本名与专名）；迁移期的待办清单（见下）。**`i18n/en/**`不豁免**：英文目录里混进中文译文要报红。测试文件不在`src` 下，不用豁免。

**TS：可见位置不得有裸字面量**（同一个测试文件，抓「中文界面漏英文」）

- 「可见位置」：`JsxText`；JSX 属性 `aria-label`、`title`、`placeholder`、`alt`、`label`、`description`、`text`、`message`、`confirmLabel`、`cancelLabel`；对象字面量里同名的属性；`notify(…)`、`dialogs.confirm/prompt(…)` 的参数；`packages/ui/src` 里 `new Error(…)` 的参数。
- 这些位置上出现任何含字母或汉字的字符串字面量都报红；值必须来自 `t.*`、`i18n/fixed.ts`，或是非字面量表达式。
- 适用范围与中文检查不同：这条检查**不扫目录文件**——`i18n/zh-CN/**`、`i18n/en/**` 与 `i18n/fixed.ts` 整体豁免。目录本来就是「可见位置上的字面量」所在的地方，英文目录的 `title: "Projects"` 恰好命中「对象属性 `title` + 含字母的字面量」，不豁免的话合法目录会让必跑守卫失败。目录的正确性由中文检查（扫英文目录）与目录一致检查（key 树、非空、样例输出不含中文）负责。目录也**不**借用待迁移清单来豁免，否则它们永远退不出清单。
- 机器标识（CSS 类名、`data-*`、路由、`key`、`role`、`type` 等）不在「可见位置」里，不受影响。确需原样显示的专名一律进 `fixed.ts`，不在守卫里逐条豁免。
- `<button>Settings</button>` 这类写法因此在中文和英文两条检查里都会被抓到。

**迁移期的棘轮**：守卫随基础设施一起上线，带一份 `i18n-pending.json`（尚未迁移的文件，一行一个、排序）。规则：

- 清单里的文件可以有中文、可以有裸字面量；
- 条目必须存在、不重复、保持排序；
- 清单里的文件已经干净时也报红，逼着删掉条目；
- 清单只能缩小，分两层：
  - **离线规则**（任何环境都跑）：T-1233 把初始清单的 SHA-256 写进测试，当前清单必须是初始清单的子集，新文件进不来。
  - **相对基线的集合差**：这一层才能抓住「已迁出的文件连同新违规一起加回」——加回的文件仍在初始集合里，离线规则拦不住。测试用 `git show <基线>:packages/ui/test/i18n-pending.json` 读基线清单，要求当前清单是它的子集。基线这样取：
    - `pull_request` 事件取 PR 的目标分支（`GITHUB_BASE_REF`，CI 里先 `git fetch --depth=1 origin $GITHUB_BASE_REF`）；
    - `push` 事件取 `HEAD^1`（`ci.yml` 的 checkout 改成 `fetch-depth: 2`）；
    - 本地取 `origin/main`。
    - 本地取不到基线时，这一条明确标为 skipped 并打印原因；CI 上（`CI=true`）取不到基线直接报红，不允许静默通过。
  - 基线文件在目标分支上还不存在时（T-1233 本身那个 PR），以初始清单为基线。

界面文案那一步完成时清单必须为空，视觉验收那一步把棘轮机制本身删掉。

**阳性对照**（按全局规则，实现时逐条把根因写回去确认用例真的变红）：

- 一个已迁移的真实文件里，分别把一处 `t.x.y` 换回 `"设置"`、JSX 文本、`aria-label="关闭"`、模板字符串第二段里的中文、`<button>Settings</button>`、`{ label: "Restore" }`，每种都必须报出这个文件；
- `// 中文注释`、`/** 中文 JSDoc */`、`className="atm-x"` 不报；
- 成对对照（两条检查的范围）：英文目录里的 `title: "Projects"` 通过；同样的 `{ title: "Projects" }` 写在组件文件里报红；英文目录里写进一条中文译文 `title: "项目"` 报红（中文检查）；中文目录里的 `title: "项目"` 通过；
- 棘轮清单里放一个不存在的路径、重复路径、一个已迁移的文件、一个初始清单外的文件，各自报红；
- 「文件 A 在初始清单里 → 迁出并从基线清单删除 → 给 A 加回硬编码文案并把 A 加回当前清单」：以一个不含 A 的基线清单为输入，集合差检查必须报红，而离线规则对同一输入不报。两者都写进用例，证明这一层不是摆设；
- 把扫描根改成空目录，报红。

**TS：中英目录一致**（`packages/ui/test/i18n-catalog.test.ts`）

- 主要靠类型：`en` 的每个命名空间都标注为 `Messages<typeof zh>`。
- 每个命名空间配一份样例表 `samples`，类型是 `SamplesOf<typeof zh.ns>`：每个函数条目必须给出至少一组参数，缺了 `tsc` 报错。带分支的条目（复数、`reason` 分派、有无可选参数）要给出覆盖每个分支的多组参数，例如复数给 `1` 和 `2`；这一点靠评审，测试检查的是「每个函数至少一组」。
- 运行时比较（防 `as any` 与类型断言）：两边 key 树完全相同；对应条目同为字符串或同为函数；英文条目（函数用样例表里的每组参数各调一次）非空、不含中文字符集；中文条目非空。
- 界面专有码与 Rust 目录里界面可达的码，每个在 `t.errors.code` 里都有英文条目（漏了就走兜底，但守卫要求补齐）；界面专有码另要求有中文条目。
- `packages/ui/src` 不得导入 `protocol` 的 `*_LABELS`，不得读取操作定义的 `.ui.label` / `.labelByStatus`；`t.tasks.operations` 覆盖 `WorkItemOperation` 的全部取值（类型保证）。

**TS：英文渲染不漏中文**（视觉验收前的最后一道）：主要页面在 `en` 下用 ASCII 夹具渲染，断言输出的文字、`aria-label`、`title`、`placeholder` 里没有中文字符。语言本名与 `data-diagnostic` 元素除外，第 2 节的升级提示有意中英并列，也不计。它兜住静态守卫看不到的运行时拼接，比如漏改的服务端 message。夹具必须包含第 4 节清单里的异常状态：导入警告、同步失败、数据源冲突、坏库恢复页（带一份不可用的备份）、派单失败、更新失败。

**Rust**

- 目录：新 crate `atm-locale` 提供 `Lang`、`current()`、`set_current()`、`resolve()`、测试用的线程局部 `scoped(lang, || ..)`，以及 `pub struct Text { zh: &'static str, en: &'static str }` 与 `const fn Text::new(zh, en)`。`Text::new` 在常量求值里检查：两边非空，`en` 不含 CJK 的 UTF-8 编码，`zh` 不只是 ASCII（防止两个参数写反）。违反就是编译错误，所以 `pub const TRAY_OPEN: Text = Text::new("", "Open")` 编译不过。各 crate 的文字集中在自己的 `src/i18n.rs` 里。
- 带参数的文字写成 `i18n.rs` 里的 `pub fn`，内部 `match current()` 给出两种语言。每个 `i18n.rs` 带一个测试用的 `samples()`，在 `scoped(ZhCn)` 与 `scoped(En)` 下各渲染一遍所有函数（有分支的给多组参数），断言英文非空且不含中文、中文非空；另有一条源码扫描断言 `i18n.rs` 里的每个 `pub fn` 都在 `samples()` 里出现。
- 中文字面量守卫（`atm-locale/tests/literal_guard.rs`）：扫 `host`、`launcher`、`setup`、`cli` 的 `src/**`，以及 `jobs/src/notify.rs`、`jobs/src/update.rs`；跳过 `i18n.rs`、`//` 与 `/* */`（含嵌套）注释、文档注释、`#[cfg(test)]` 模块；正确处理原始字符串 `r#"…"#` 与字符字面量。
  - 阳性对照：往真实文件里放回一个中文字面量、一个含中文的原始字符串，都必须变红；中文注释与测试模块里的中文不报；扫描根被移除时报红。
- **刻意不扫** `domain`、`service`、`store`、`http`、`ui-bridge`、`mcp-shim`、`dispatch`、`sync`：它们的中文是 Agent 路径的内容，或是界面按码渲染时的中文原文。守卫里把这份排除清单连同理由写明，并断言它们确实被排除，免得以后有人「顺手修掉」而改动了 Agent 拿到的内容。Agent 侧由既有的 `tools/list` 快照、字节预算与第 3 节第 6 条的等价测试把关。

### 6. 现有测试与发布验证链：钉住中文，另跑英文

不把断言改成 key：断言 key 只能证明调用了哪条目录，证明不了用户看到的文字，几百处改动的收益抵不上成本。做法是**所有既有测试与发布验证默认跑中文**（除了第 1 节状态统一涉及的那几处断言），英文另加专门的用例；另有一组**不设 `ATM_LANG`** 的用例，确认覆盖变量没有掩盖解析本身的缺陷。

- **单元测试**（`renderToStaticMarkup` 等 34 个文件）：context 默认中文，零改动。约 10 处读源码断言中文的用例（`expect(source).toContain("…")`）改为断言目录条目或渲染结果。每个迁移批次给自己的功能区加至少一条 `en` 渲染用例。
- **e2e**（vite dev server + 浏览器，没有宿主桥）：`playwright.config.ts` 的 `use` 加 `locale: "zh-CN"`，现有 spec 除第 1 节列出的一处外不动；新增 `english.spec.ts`，用 `test.use({ locale: "en-US" })` 走主要导航与一个写入流程。
- **驱动真实宿主或安装器的脚本**按启动入口处理，不按脚本名。原则：**每个拉起 `AyanamiTaskManager.exe`、`atm-setup.exe`、`atm.exe` 的环境构造都显式写入 `ATM_LANG`**，值来自脚本参数，默认 `zh-CN`；从不继承父进程的值——开发机上用户可能自己设了它。
  - 共享宿主环境：`scripts/smoke-host.ts` 的 `smokeHostEnvironment`，`budget-measure.ts`、`power-loss-drill.ts` 等经它启动。
  - 各自构造环境的入口：`install-drill.ts`（`sandbox.env`）、`distribution-installed.ts` / `distribution-smoke.ts` / `distribution-common.ts`、`packaged-smoke.ts`、`window-smoke.ts`、`login-startup-smoke.ts`、`lifecycle-smoke.ts`、`source-choice-smoke.ts`、`default-history-smoke.ts`、`release-and-install.ts`、`agent-integration-native.ts`、`bridge-security-smoke.ts`、`mcp-bridge-*.ts`、`native-screens.ts`、`packaged-blur-benchmark.ts`。
  - T-1233 用一条测试扫 `scripts/*.ts` 里的 `spawn` / `spawnSync` / `execFile`：目标是这三个程序时，环境必须经过一个公共的 `withLanguage(env, lang)`，漏了就红。
- **按界面文字定位的脚本**不能只改 `ATM_LANG`：`native-screens.ts:247` 的导航、`power-loss-drill.ts:919` / `943` 的坏库页标题与说明、`budget-measure.ts:777` 用 `aria-label="活动项目"` 判定首批数据可交互（语言不符会让预算测量超时或测错）、`source-choice-smoke.ts`、`window-smoke.ts`、`default-history-smoke.ts`、`packaged-blur-benchmark.ts` 里的定位。
  - 这些脚本改为从目录取文字：脚本按自己的语言导入 `packages/ui/src/i18n/{zh-CN,en}` 的对象，例如 `catalog.shell.activeProjectsAria`。同一段导航代码两种语言都能跑。
  - `native-screens` 加 `--lang en` 一轮出英文截图，供视觉验收。
- **安装器与快捷方式**：见第 2 节，`install-drill` 与 `distribution-installed` 的快捷方式检查按语言期待对应名字，并加升级不改名的场景。
- **不设 `ATM_LANG` 的用例**：
  - `atm-locale` 的单元测试注入系统语言，覆盖解析的各分支；
  - 偏好文件覆盖空根、合法偏好、损坏的偏好、只覆盖 `N` 而真实 `L` 存在（结果不受 `L` 影响）几种情况；
  - 一条集成测试在不设 `ATM_LANG` 时拉起 `atm.exe --help`，断言输出语言与测试进程里直接调用 `atm_locale::system_language()` 的结果一致——与机器语言无关，任何 runner 上都成立。
- **Rust**：单元测试里用 `atm_locale::scoped(Lang::ZhCn, ..)`，不用进程级的 `set_current`（同一进程里的测试并发跑，全局切换会互相干扰）。CLI 的集成测试（`cli/tests/support` 已经设 `ATM3_DATA_DIR`）同样显式传 `ATM_LANG=zh-CN`，另加几条英文输出的用例。`ui-bridge` 测试里的中文是服务端原文，不受影响。
- **切换行为**：
  - 同一页上已有错误（memory profile 读失败）时切换语言，错误文字跟着变；
  - 切换后关窗再从托盘打开，保持新语言；
  - 窗口按钮的 `aria-label` / `title` 与 `document.documentElement.lang` 随切换更新；
  - `ATM_LANG` 存在时切换只改偏好、不改生效语言，info 提示可见。

### 7. 工作拆分

依赖顺序：T-1233 → T-1234 / T-1235 / T-1236 并行 → T-1237。T-1233 先把所有共用的接口与文件交付完，并行阶段只剩按文件划分的独占工作。

| 任务                    | 内容                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | 规模估计                                                       |
| ----------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| ATM-T-1233 基础设施     | ① `i18n/` 核心：Provider、`useT`、`useFormat`、`Messages`、`SamplesOf`、`plural`、`format.ts`、`fixed.ts`。② 错误契约：`errors.ts` 的 `errorText` / `issuesOf` / 结构化错误类型、`error-codes.ts` 的 `DisplayErrorCode`（含冻结的更新状态码）与 Rust 侧覆盖守卫、客户端 `rawCode` / `reason` 贯通（`ERROR_POLICIES` 不动），`errors` 命名空间只放兜底条目。③ 架构规则调整与阳性对照。④ 中文状态叫法统一及其测试迁移；`common`、`status` 命名空间。⑤ 共享文件的迁移：`presentation.tsx`、`async-state.tsx`、`atm-dialogs.tsx`、`atm-select.tsx`、`use-notice` 的 notify 接口。⑥ 全部命名空间的空文件与汇总 `index.ts`。⑦ `atm-locale` crate；宿主 `setLanguage`、注入脚本、托盘重建；设置页语言选择；升级提示（启动 runtime 前写下的 `hadData` 与 `languageNotice`，`hadData` 按第 2 节的三态口径判定；首次服务时定资格；桥方法 `ackLanguageNotice`；外壳横幅；第 2 节列出的中断与隔离用例按其规定的断言顺序验收）；浏览器模式的语言来源。⑧ 发布脚本的 `withLanguage` 与扫描测试；Playwright 钉中文；`ci.yml` 的 `fetch-depth: 2` 与目标分支拉取（棘轮基线，验收时要在 CI 上实际解析出基线）。⑨ TS 两条字面量守卫（带棘轮）、目录一致守卫、Rust 守卫骨架。⑩ ADR-008 状态与 ADR 索引更新 | 约 2200 行（一半是测试），1 个 agent，2 天                     |
| ATM-T-1234 界面文案     | 其余约 750 条文案迁入目录并写英文；在本批的功能文件里接入 `errorText`（显示错误的调用点就在这些文件里）；每批删掉自己在棘轮清单里的行，加 `en` 渲染用例                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | 每批 150～250 条、600～900 行 diff；见下方并行方案             |
| ATM-T-1235 原生部分     | 新装中断恢复的前置修复：`Restart` 且清单 `source_root` 为空时走 `FreshInstall`（runtime / store，附回归用例），并由 T-1235 验收「发布未完成」这一个中断用例（T-1233 交付通知逻辑与其余用例，T-1235 依赖 T-1233，不形成循环）；托盘、宿主对话框与 Toast、更新提示的原生文字（`jobs`）、根启动器、`atm-setup` 的提示与对话框、修复快捷方式的双名（`atm-install-state` 的开始菜单定位与 `repair_entry()`、事务内的 `repairShortcut`）、CLI 帮助与本地错误                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | 约 200 条、1000 行，1 个 agent（或 CLI 单独拆一个），1～1.5 天 |
| ATM-T-1236 核心错误提示 | 只动错误数据与目录，不碰功能文件：`errors` 命名空间的约 60 个码与界面专有码；`DomainError.reason` 与 `ui-bridge` 透传、30～40 处子码；第 4 节清单里的 `warningCodes`（`preview_import_detailed` 与 `ui-bridge` 侧挂载）、派单 `errorCode`；Agent 内容等价测试（错误信封与导入预览成功应答；Agent HTTP 一侧经实际 `reply()`，见「实施记录」）与端到端向量                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | 1000～1400 行，1 个 agent，1～1.5 天                           |
| ATM-T-1237 视觉验收     | 中英 × 明暗 × 主要页面截图与逐页检查（英文普遍长 30%～60%：侧栏、标签页、按钮、徽章、表头最容易溢出）；托盘、安装器、对话框在英文下的截图；`english.spec.ts` 与英文渲染不漏中文的用例；删棘轮；`common` 去重；README / README.en.md 里「界面只有中文」的说明、发布说明                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | 1 天，修 CSS 的量看截图                                        |

**T-1234 按文件独占分成五批**，每批独占列出的源文件、对应的命名空间文件和这些功能的测试文件：

1. 外壳与总览：`shell/*`、`routes/*`、`app.tsx`、`overview.tsx`、`overview-inbox.tsx`、`projects.tsx`、`command-palette.tsx`、`quick.tsx`、`cursor-collection.ts`、`renderer.tsx` 的窗口按钮（约 200 条；命名空间 `shell`、`overview`、`projects`）；
2. 任务：`task-drawer.tsx`、`project-task-views.tsx`、`project-task-controls.tsx`、`create-task-modal.tsx`、`create-record-modal.tsx`、`task-progress.ts`（叫法已在 T-1233 统一，这里只迁目录）、`task-actions.ts`（约 200 条；`tasks`、`records`）；
3. 项目页：`project.tsx`、`project-summary.tsx`、`project-progress-strip.tsx`、`project-diagnostics.tsx`、`project-statistics-panel.tsx`、`project-update-modal.tsx`、`timeline.tsx`、`timeline-events.ts`、`project-reconcile.tsx`、`reconcile-actions.ts`、`reconciliation.ts`（约 190 条；`project`、`timeline`、`reconcile`）；
4. 知识库与 Agent：`knowledge*.tsx`、`knowledge-support.ts`、`agents.tsx`、`agent-sessions.ts`、`agent-integration-card.tsx`、`mcp-bridge-panel.tsx`（约 190 条；`knowledge`、`agents`）；
5. 设置、同步、派单与数据工具：`settings.tsx`、`settings-panels.tsx`、`mobile-sync-*.ts(x)`、`dispatch-panel.tsx`、`task-dispatch.tsx`、`plain-preview.ts`、`project-data-modal.tsx`、`data-source-choice.tsx`、`damaged-database.tsx`、`deleted-backup-recovery.tsx`、`knowledge-backup-panel.tsx`（约 330 条；`settings`、`mobileSync`、`dispatch`、`data`）。
   - `mobile-sync-support.ts` 同时承载同步与派单的文字，`dispatch-panel.tsx` 与 `task-dispatch.tsx` 都依赖它，所以这三者必须在同一批。
   - 要再拆就按「`settings*` + `knowledge-backup-panel`」与「其余」切，而不是按同步 / 派单的名义切。

**冲突面与唯一负责人**：

- 汇总 `index.ts`、`common`、`status`、`errors` 的接口，以及 `presentation.tsx`、`async-state.tsx`、`atm-dialogs.tsx`、`atm-select.tsx`、notify 接口：都归 T-1233，并行阶段不改。各批需要新的通用词先放自己的命名空间，T-1237 再合并。
- `errors` 命名空间的内容归 T-1236。功能文件里把 `error.message` 换成 `errorText(error)` 的接入归对应的 T-1234 批次，因为那些文件只由该批修改。T-1236 只依赖 T-1233 定稿的 `errorText` 签名。
- 更新状态：码集合在 T-1233 冻结；原生文字归 T-1235（`jobs/src/update.rs`）；界面文字归 T-1234 第 5 批（设置页）；T-1236 不碰。
- 跨区测试：`apps/desktop/e2e/desktop.spec.ts` 里状态叫法的修改归 T-1233，之后钉中文不再改；`english.spec.ts` 归 T-1237；发布脚本的语言改造归 T-1233，第 6 节那几个按文字定位的脚本改为从目录取文字也归 T-1233。
- 棘轮清单一行一个文件，各批只删自己的行，合并冲突是平凡的。
- 英文措辞的一致性靠下面的术语表，T-1237 统一过一遍。

### 8. 术语表

与 README.en.md 已有的叫法保持一致；枚举值本身（`READY`、`DONE`）在 API 与 Agent 侧不变。用户已拍板的项标「定」。

| 中文                                                  | 英文                                                                             | 说明                                                                 |
| ----------------------------------------------------- | -------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| 绫波任务管理器 / ATM                                  | AyanamiTaskManager / ATM                                                         | 定。句中也写 `AyanamiTaskManager`，不拆成三个词                      |
| 受管项目                                              | managed project                                                                  |                                                                      |
| 工作项 / 任务                                         | work item / task                                                                 | 统称 work item；类型 `TASK` 叫 task                                  |
| 目标                                                  | objective                                                                        |                                                                      |
| 里程碑                                                | milestone                                                                        |                                                                      |
| 大型事项（EPIC）                                      | Epic                                                                             | 定                                                                   |
| 子任务 / 缺陷 / 研究 / 评审                           | subtask / bug / research / review task                                           | `WORK_ITEM_TYPE`；`REVIEW` 类型写 review task，与状态 In review 区分 |
| 待整理（BACKLOG）                                     | Backlog                                                                          | 状态叫法见第 1 节表格                                                |
| 可开始（READY）                                       | Ready                                                                            |                                                                      |
| 已领取（CLAIMED）                                     | Claimed                                                                          | 动作「领取」= claim，「释放」= release                               |
| 进行中（IN_PROGRESS）                                 | In progress                                                                      |                                                                      |
| 受阻（BLOCKED） / 阻塞                                | Blocked / blocker                                                                |                                                                      |
| 等待用户（WAITING_USER）                              | Waiting on you                                                                   | 定                                                                   |
| 等待其他 Agent（WAITING_AGENT）                       | Waiting on agent                                                                 |                                                                      |
| 待验收（VERIFYING）                                   | In review                                                                        | 定。用户侧的「验收」动作写 accept / acceptance                       |
| 已完成 / 已取消                                       | Done / Cancelled                                                                 |                                                                      |
| 看板列「未开始」（BACKLOG + READY）                   | Not started                                                                      |                                                                      |
| 优先级：低 / 普通 / 高 / 紧急                         | Low / Normal / High / Critical                                                   |                                                                      |
| 健康度：进展正常 / 存在风险 / 偏离计划 / 尚未判断     | Health: On track / At risk / Off track / Not assessed                            |                                                                      |
| 进度 / 进度来源                                       | progress / progress source                                                       |                                                                      |
| 检查项 / 必证 / 证据                                  | checklist item / evidence required / evidence                                    |                                                                      |
| 记录                                                  | record                                                                           | README：long-lived records                                           |
| 决策 / 约束 / 事实 / 风险 / 参考 / 经验 / 验证 / 豁免 | Decision / Constraint / Fact / Risk / Reference / Lesson / Verification / Waiver | `RECORD_KINDS`                                                       |
| 交接                                                  | handoff                                                                          |                                                                      |
| 简报                                                  | brief                                                                            |                                                                      |
| 会话 / Agent 会话                                     | session / agent session                                                          |                                                                      |
| 主 Agent / 子 Agent / 审阅者 / 观察者                 | Primary agent / Subagent / Reviewer / Observer                                   |                                                                      |
| 单 Agent / 自动判断 / 多 Agent                        | Solo / Auto / Multi-agent                                                        | 协作模式                                                             |
| 独立复核                                              | independent review                                                               |                                                                      |
| 知识库 / 知识条目                                     | knowledge base / entry                                                           | README：shared knowledge                                             |
| 对账 / 需对账                                         | Reconcile / needs reconciling                                                    | 定                                                                   |
| 临时任务 / 晋升                                       | quick task / promote                                                             |                                                                      |
| 垃圾箱                                                | Trash                                                                            |                                                                      |
| 归档 / 恢复                                           | archive / restore                                                                |                                                                      |
| 备份 / 整库备份 / 恢复                                | backup / full backup / restore                                                   |                                                                      |
| 导入 / 导出 / 项目包                                  | import / export / project package                                                | `.aytproj`                                                           |
| 数据来源                                              | data source                                                                      |                                                                      |
| 总览 / 收件箱                                         | Overview / inbox                                                                 | README："waiting on you" 列表                                        |
| 时间线 / 事件                                         | timeline / events                                                                |                                                                      |
| 视图（保存的筛选）                                    | saved view                                                                       |                                                                      |
| 前置 / 依赖                                           | depends on / dependency                                                          |                                                                      |
| Agent 接入 / 全局规则                                 | Agent integration / global rules                                                 | README：Agent integration                                            |
| 手机同步 / 配对 / 中继                                | phone sync / pairing / relay                                                     |                                                                      |
| 派单 / 交给 Claude / 自动开工                         | Dispatch / Hand to Claude / auto-start                                           | 定（派单 = Dispatch）                                                |
| 系统通知：全部 / 仅严重事件 / 不通知                  | Notifications: All / Critical only / Off                                         |                                                                      |
| 完全退出                                              | Quit                                                                             | 托盘                                                                 |
| ATM 修复（开始菜单）                                  | ATM Repair                                                                       | 定：新安装按语言命名，已有安装不改名                                 |
| 语言：跟随系统 / 简体中文 / English                   | Language: System / 简体中文 / English                                            | 语言名用本名                                                         |

## 已拍板

1. 不引入 i18n 依赖，自写。
2. 语言选项三项：跟随系统 / 简体中文 / English。
3. 没有偏好文件时一律跟随系统，不区分新老用户；升级提示是建议（第 2 节）。
4. 繁体中文系统显示简体中文。
5. 中文状态叫法统一为 待整理 / 可开始 / 已领取 / 进行中 / 待验收（另有 受阻 / 等待用户 / 等待其他 Agent / 已完成 / 已取消 不变）。
6. 英文术语：Waiting on you、In review、Reconcile、Dispatch、Epic，产品名写 AyanamiTaskManager。
7. 修复快捷方式：新安装按安装时语言命名，已有安装不改名。
8. 3.3.0 的已知限制：英文模式下 CLI 转述的服务端错误仍是中文；英文错误提示在通用码上不如中文具体。

## 与既有 ADR 的关系

- **ADR-008**：「Renderer 必须通过集中映射显示，不得裸露内部状态」不变，集中映射变成中英两份目录；「中文 UI」改为「中文为基准语言的双语 UI」。
- **ADR-006（紧凑 MCP）**：工具说明、错误信封、`fix` 与字节预算一概不动；本 ADR 新增的 `DomainError.reason` 不进 Agent 信封，有等价测试证明。
- **ADR-016（原生宿主）**：语言偏好与自启动一样归宿主管，新增的桥方法 `setLanguage` 只接受可信入口文档、参数白名单校验。

## 后果

- 新增 `packages/ui/src/i18n/`、原生 crate `atm-locale`、各原生 crate 的 `src/i18n.rs`；`N\preferences.json` 成为宿主的第一份偏好文件，卸载与数据一样保留它。
- 只增字段：2.0 形状的界面错误信封多一个可选的 `error.reason`；导入预览的界面应答多 `warningCodes`；派单记录多 `errorCode`；安装事务日志多一个事务内有效的 `repairShortcut`；偏好文件多 `languageNotice`。都只在界面或安装器一侧可见，Agent 的输出不变。
- `packages/ui` 的架构规则多一层 `i18n/`；`protocol` 的状态叫法改成统一后的一套，第三份映射删除。
- 新功能的每一句界面文字都要同时写中英两条；守卫保证不会只写一边、也不会把裸字面量放进可见位置。
- Agent 侧文字、`docs/`、手机端保持中文。README.en.md 里「界面只有简体中文」的说明在 3.3.0 发布时更新。

## 依赖理由

不新增第三方依赖。界面用 WebView2 自带的 `Intl`（`PluralRules`、`DateTimeFormat`、`RelativeTimeFormat`、`NumberFormat`）；原生侧取系统语言只需给已有的 `windows-sys` 打开 `Win32_Globalization` feature。

## 评审回应（Codex peer r1，CHANGES_REQUESTED）

每条都回到代码核实过；下面的「核实」说明与报告的出入。

- **F-01（P1）错误字段没有贯通、问题字段路径写错**：成立，已改。核实：`http.ts:74` 只取五个字段；`ui-bridge/src/lib.rs` 的 `envelope_reply` 把 `problems` 放进 `details.issues`，`domain_reply` 保留 `details.problems`。`ui-bridge` 自己的码在客户端同样落成 `INVALID_RESPONSE`。修改：
  - 第 3 节第 1～3 条：码集合与 `UI_ONLY_ERROR_CODES`、客户端 `rawCode` / `reason`、`issuesOf` 归一。
  - 第 3 节第 7 条：用两条 reply 路径的真实应答（含未知码）做向量，在 TS 里经 `requestJson` → `errorText` 中英核对。
  - 第 7 节：错误契约整体移到 T-1233 定稿。
- **F-02（P1）服务端生成的可见文字**：成立，已改。核实了 `work/import.rs` 第 185、237 行的 `warnings`、`mobile-sync-support.ts:63` 的 `problemText`、`app.rs` `data_source()` 与 `damaged_backups()` 的字段。另外发现 `cause` 已经是码（`conflict_cause`），而备份的 `problem` 来自 `store/src/recover.rs` 的自由文本。修改：
  - 新增第 4 节「显示位置 → 生产者 → 结构化标识 → 翻译方式」清单，并写明诊断文本的展示政策；
  - 第 5 节英文渲染检查的夹具必须包含这些异常状态。
- **F-03（P1）测试迁移没有覆盖完整发布验证链**：成立，已改。核实了 `install-drill.ts:837`、`power-loss-drill.ts:919/943`、`budget-measure.ts:777`、`native-screens.ts:247`、`smoke-host.ts` 的 `smokeHostEnvironment`，以及 `windows-release-validation.yml` 的 `pnpm release --full`。另外发现 `product-install-sites.ts` 与 `distribution-installed.ts` 也依赖修复快捷方式的名字。修改（第 6 节、第 2 节快捷方式部分）：
  - 按启动入口列出全部环境构造，统一经 `withLanguage` 显式写入、不继承，并用扫描测试守住；
  - 按文字定位的脚本改为从目录取文字；
  - 加不设 `ATM_LANG` 的解析与集成用例。
- **F-04（P1）`i18n/` 违反 UI 依赖守卫**：成立，已改。核实了 `architecture-policy.ts` 的 `uiSeamViolation`：`presentation.tsx` 只允许依赖 `contracts.ts`。修改（第 1 节「架构层次」）：
  - 把 `i18n/` 定为最底层，精确列出允许与禁止的依赖方向；
  - 错误形状按结构定义，不导入客户端；
  - 配阳性对照。不关闭任何架构检查。
- **F-05（P1）统一中文状态与「断言不改」冲突**：成立，已改。核实：`desktop.spec.ts:2419` 的「待开始」其实是看板把 BACKLOG 与 READY 合成的**列名**，不是状态名；第 2514 行的「可开始」是筛选项。第三份映射 `work-item-operations.ts:48` 没有从包入口导出、也没有引用，是死代码。修改：
  - 按用户拍板的叫法给出统一表、受影响文案与测试清单（第 1 节）；
  - 看板列改叫「未开始」；
  - 统一由 T-1233 在并行前完成；
  - 加守卫禁止桌面引用 `protocol` 的 `*_LABELS`；
  - 第 6 节写明「钉中文」不包括这几处。
- **F-06（P2）Agent 字节不变的论证过强**：成立，已改。核实：`http/tests/tools.rs` 逐字节比对的只是 `tools/list`，另两条是 schema 与 profile 大小；`mcp.rs` 的 `tool_result` 拼文本时只用 code、message、fix、problems。修改：
  - 背景与第 5 节收窄了对现有快照的描述；
  - 第 3 节第 6 条加带 / 不带 `reason` 的完整输出等价测试，覆盖 Agent HTTP、MCP `content[].text` 与 `structuredContent`；
  - 加 `ui-bridge` 正向透传测试，以及「`reason` 错放进 `details`」的变异验证。
- **F-07（P2）升级判定与隔离契约不完整**：成立；用户拍板后问题的前提变了，已改。用户决定不区分新老用户，`resolve` 因此**不再探测 `L` 或数据库**，`conversion.rs` 的 `legacy_present()` 那类判定不需要了，只隔离 `N` 也就够了。修改（第 2 节）：
  - 写明 `resolve` 只读哪些输入、每个进程何时解析、损坏偏好的处理（不覆盖）；
  - 写明整库恢复、搬整个 `N`、只迁移数据库三种情况下偏好的去留；
  - 第 6 节补空根、合法偏好、损坏偏好、真实 `L` 存在时只覆盖 `N` 的用例。
  - 升级提示的「打开的是旧库」由宿主在打开数据库时直接得知，不靠目录探测。
- **F-08（P2）已保存的字符串不随切换更新**：成立，已改。核实了 `settings.tsx:80`、`mobile-sync-pairing.tsx:58`、`atm-dialogs.tsx:96`、`renderer.tsx` 里窗口按钮与应用组件是兄弟节点。修改（第 1 节）：
  - 状态里存描述不存字符串；
  - 写明已打开的对话框为什么是例外：模态框挡住了唯一的切换入口；
  - Provider 放在 `renderer.tsx` 最外层；
  - `ATM_LANG` 存在时偏好与生效语言的关系；
  - 第 6 节补齐四个切换场景的测试。
- **F-09（P2）守卫兑现不了「每句都有中英两条」**：成立，已改（第 5 节）：
  - 新增「可见位置不得有裸字面量」检查，专名集中到 `fixed.ts`；
  - `Text::new` 在常量求值里拒绝空英文、含中文的英文与写反的参数；
  - 参数化函数用 `samples()` 在两种语言下逐一渲染，并有源码扫描保证每个函数都被收录；
  - TS 目录用类型强制的 `SamplesOf` 样例表，带分支的条目给多组参数；
  - 棘轮加上存在、不重复、只能缩小（锁初始清单哈希）三条；
  - 阳性对照补齐英文硬编码、空译文、模板非首段、原始字符串、非法棘轮项与扫描根被移除。
  - 不改的部分：「带分支的条目覆盖了每个分支」只能靠评审，没有可靠的静态手段，已在文中写明。
- **F-10（P2）并行冲突面不止三处**：成立，已改（第 7 节）：
  - T-1233 交付错误渲染接口、目录类型、架构规则、公共控件与 notify 接口；
  - T-1236 只动错误数据与目录，功能文件里的接入由对应 UI 批次完成；
  - 更新状态的码集合先冻结，原生文字与界面文字各有唯一负责人；
  - `mobile-sync-support.ts`、`dispatch-panel.tsx`、`task-dispatch.tsx` 必须同批；
  - 五批改为逐文件列出；
  - 跨区测试与共享辅助文件各指定唯一负责人。
- **F-11（P2）基线事实**：成立，已改。重新统计为 TS 108、Rust 126、差 18。之前的 107 / 125 是统计脚本的正则漏掉了一行，差集本身不受影响。修改：
  - 注册表改为准确的「`HKCU`，同一 Windows 用户的进程共享」；
  - CI 改为「`windows-latest`、仓库未固定显示语言、按预期是英文、另有不跑界面的 Ubuntu job」；
  - `errorText` 的中文行为写明例外：界面专有码（含 Agent 接入的修复步骤）在中文下也取目录，并有兼容测试。

## 评审回应（Codex peer r2，CHANGES_REQUESTED）

逐条回到代码核实；全部成立。

- **P1-01 界面专有码与现有错误类的策略契约不匹配**：成立，已改（第 3 节第 1、2 条）。核实了 `packages/errors/src/index.ts`：`AtmErrorCode = keyof typeof ERROR_POLICIES`，`errorPolicy` 直接按码索引，`AtmError` 构造时用 `errorPolicy(code)` 补 `httpStatus` / `retryable` 的默认值。扩大识别集合确实会让构造器读到 `undefined`。采用评审给的第一种方案：
  - 领域码与策略契约一字不动，`isAtmErrorCode` 不扩大，`domain/tests/errors.rs` 的「108」照旧，r1 回应里「补齐 `ERROR_POLICIES`、两边相等」的做法撤回；
  - 显示用的码是 `packages/ui` 里独立的 `DisplayErrorCode`，没有策略；客户端新增 `rawCode` / `reason` 两个字段承接；
  - Rust 侧新增覆盖守卫：每个 Rust 码都在 `DisplayErrorCode` 里；
  - 补了评审要求的客户端用例：界面专有码不带 `retryable`、未知码保留 `rawCode`。
  - 另核实：`ui-bridge` 的 `error_reply` 总是写出布尔的 `retryable`，界面专有码经客户端时不依赖默认策略。
- **P1-02 误写成删除整个任务操作模块**：成立，已改（第 1 节）。核实：`work-item-operations.ts` 里没被引用的只有第 48～59 行的重复常量；`WorkItemOperations`、类型与函数被包入口、`inputs/task-patch.ts`、`ui/src/task-actions.ts` 使用。改为只删那段常量。
  - 顺带发现同一模块的 13 个操作带着中文按钮名 `ui.label` / `labelByStatus`，桌面 `task-actions.ts` 直接拿来显示——这是 r1 版本漏掉的一处中文来源。
  - 处理：桌面按操作标识从目录取文字（`Record<WorkItemOperation, string>`），守卫禁止读 `.ui.label`；`task-actions.test.ts` 的 13 处断言列入迁移；`protocol` 里的中文留给 2.x。
- **P1-03 `warningCodes` 缺少 Agent 输出隔离**：成立，已改（第 4 节）。核实：`preview_import` 同时被 `http/src/rest.rs` 的路由 25（`Disp::Au`）与 `ui-bridge/src/handlers.rs` 调用，`plan_view` 是共享的输出。改为：
  - 服务提供 `preview_import_detailed` 变体，`warningCodes` 只由 `ui-bridge` 挂到界面应答上，`plan_view` 与 Agent HTTP 的形状不变；
  - 新增一张「界面专用元数据挂在哪、不进哪」的表，把 `error.reason`、`warningCodes`、派单 `errorCode` 放在同一规则下。核实派单状态路由是 `Disp::U`（Agent HTTP 上 404），手机快照逐字段挑选 `error`，不会带上 `errorCode`；
  - 加导入预览带 / 不带警告的 Agent 应答逐字节等价测试，并写明以后的新增元数据只要经过 Agent HTTP 或 MCP 成功结果就要配同样的测试。导入预览与派单都不是 MCP 工具，不涉及 MCP 成功结果。
- **P2-01 快捷方式名的生命周期与回退**：成立，已改（第 2 节）。核实：`install.json` 是 `Transaction` 事务日志，每次安装新建、整体保存；根启动器在 `read_journal` 失败时显示的正是修复入口。改为：
  - 不存永久字段，提示里的名字一律按开始菜单里实际存在的文件现查（`atm-install-state::repair_entry()`，开始菜单定位从 `setup` 挪进共享 crate），记录缺失或损坏都不影响；
  - 规则覆盖了两个候选同时存在的情况，写明显示时去掉 `.lnk`；
  - 只在事务内用可选字段 `repairShortcut` 固定选择，续做、`--recover`、撤销不换名；
  - 补了评审列的用例。
- **P2-02 首次英文通知的启动来源没有传给宿主**：成立，已改（第 2 节）。核实了 `host/src/service.rs` 的 `Booted`、`runtime/src/lib.rs` 的 `Serving` 都不带来源，`FreshInstall` / 首次转换分支做完后 `continue`。改为：
  - runtime 在启动循环里得出 `BootOrigin`（`Fresh` / `Converted` / `Existing`），经 `Serving::origin()` 交给宿主，坏库与数据源冲突在之后真正进入服务的那次启动定来源；
  - 资格只在第一次运行 3.3 时判定一次并立即写进偏好文件（`pending` / `none`），避免「新装首次后台启动、下次被当成老用户」；
  - 「显示」由界面在横幅真正挂载后调 `ackLanguageNotice()` 才记录，后台启动与启动失败不会误记；
  - 横幅不走 2800 ms 的 toast 定时器；
  - 补了评审列的用例。
- **P2-03 初始清单哈希不能防止重新豁免**：成立，已改（第 5 节）。评审的反例成立：加回的文件仍在初始集合里，离线规则拦不住。改为两层：离线的「当前 ⊆ 初始」，加上相对基线清单的「当前 ⊆ 基线」。
  - 基线来源：PR 取目标分支，push 取 `HEAD^1`，本地取 `origin/main`；`ci.yml` 改 `fetch-depth: 2` 并拉取目标分支。
  - CI 上取不到基线直接报红；本地取不到则明确标为 skipped，不静默通过。
  - 阳性对照写入评审的反例：同一输入，离线规则不报、集合差检查报红。
- **r1 部分解决项**：F-01、F-02 的剩余缺口即上面的 P1-01 与 P1-03，已一并关闭；F-05 的剩余缺口即 P1-02，已关闭；F-06 的成功应答部分由 P1-03 的等价测试覆盖；F-09 的棘轮部分由 P2-03 关闭。
- **其余意见**：手机端「已认领 → 已领取」按评审建议补一条回归用例 `apps/mobile/test/labels.test.ts`（第 1 节）。评审指出新增测试与守卫目前只是设计，不能算作通过的证据——同意，实现阶段按 ADR 逐条落地并验红。

## 评审回应（Codex peer r3，CHANGES_REQUESTED）

逐条回到代码核实；全部成立。

- **P1-01 裸字面量守卫会拒绝合法英文目录**：成立，已改（第 5 节）。确实是规则本身的矛盾：英文目录的 `title: "Projects"` 命中「对象属性 `title` + 含字母的字面量」，而豁免里没有 `i18n/en/**`。按评审建议把两条检查的范围分开：
  - 裸字面量检查整体豁免 `i18n/zh-CN/**`、`i18n/en/**` 与 `i18n/fixed.ts`；
  - 中文检查继续扫英文目录，英文目录**不**豁免；
  - 目录一致检查继续核对 key、非空与样例输出；
  - 目录不借用待迁移清单豁免；
  - 加了四个成对对照：英文目录里的 `title: "Projects"` 通过、组件里同样的写法报红、英文目录里的中文译文报红、中文目录里的中文通过。
  - 顺带修正：第 5 节字符集原本写的是转义形式，r1 写文件时被工具换成了字面字符，现已改回 `\u3000-\u303F\uFF01-\uFF5E` 的转义写法（正则语义不变）。
- **P2-01 新装发布后中断会被误判成老用户**：成立，已改（第 2 节）。核实了评审给的路径：`store/src/conversion.rs` 的 `fresh_install` 先持久化库并发布（`PUBLISHING → PUBLISHED`，注释写明中断后按 S3 / S4 续做），`runtime/src/lib.rs` 在 `FreshInstall` 之后才 `continue` 到开放入口。中断在两者之间时，下次启动直接走 `Published`。改法：
  - 「是不是老用户」改为在**启动 runtime 之前**、任何发布副作用之前，只读一次 `N` 的转换清单，写进偏好文件的 `hadData`；
  - 第一次进入 `Serving` 时，再用 `hadData || source_root 不为空` 定资格。`source_root` 只在 2.x 转换时写入，`FreshInstall` 写的是 `None`；判新装不单凭它为空，满足评审「不能仅凭 `source_root: null`」的要求；
  - r2 的 `BootOrigin` 撤回，`FinishPublishing` 无需单独归类；
  - 用例补上三个中断点（写盘前、发布未完成、发布完成未服务）与转换中断恢复。
- **P3-01 横幅「已展示」与「当前可见」需要分开**：成立，已改（第 2 节）。核实了 `host/src/app.rs` 的 `close_window`：关窗会销毁整个 WebView。没有采用评审提的「挂载即确认、但横幅保留」，而是更简单的一种：
  - 持久记录只在用户操作（关闭或切换语言）时改成 `done`，挂载不写；
  - 横幅的可见状态是界面的内存状态；
  - 没处理过的横幅关窗再开照样出现，处理后不再出现；
  - 用例覆盖「挂载后不改记录」「关窗再开仍在」「点关闭后记录为 `done`」。
- **其余意见**：快捷方式部分按评审提醒补上了非事务入口：`register::commit` 的三个调用方（事务提交、`commit_pending` 补做、`--repair`）统一从 `chosen_repair_name` 取名字，`--repair` 同样遵守「已有文件优先」。棘轮基线：实现时要实际验证基线引用在 CI 上能解析（`git show` 成功），不只测集合算法——记入 T-1233 的验收。评审再次提醒这些守卫与测试目前只是设计——同意，实现阶段逐条落地并验红。

## 评审回应（Codex peer r4，APPROVED）

r4 批准设计，留下两条 P2 在实施时落实。两条都回到代码核实过，已写成 T-1233 / T-1235 的验收要求。

- **P2-01 `hadData` 只看转换清单，会漏认「清单缺失但发布物仍在」的老用户**：成立。核实：`read_manifest` 返回 `Missing` / `Corrupt` / `Present` 三态；`decide_reading` 在清单缺失或损坏、但发布物存在时走 `Quarantine`；`publication_exists` 把 `read_dir` 的错误当成「不存在」。处理（第 2 节）：
  - `hadData` 的口径改为「清单 `Present` 或 `Corrupt`，或发布物存在，或封存意图存在，或其中任何一项读不出」，只有三者都确定为空时才为假；
  - 写明不能直接复用 `publication_exists` 的布尔结果；
  - 新增「已有发布物 + 清单缺失或损坏 + 无偏好文件」用例，断言隔离、重建之后资格仍为 `pending`。验收归 T-1233。
- **P2-02 发布中断用例依赖现有 `Restart` 恢复流程**：成立。核实：新装在写下 `PUBLISHING` 清单与改名发布之间中断时，判定为 `Startup::Restart`；runtime 把 `Restart` 与 `FirstConversion` 合并，调用 `cv::run`；转换要求 2.x 的 `registry/registry.sqlite`，纯新装恢复不了。这是既有缺陷，不是本 ADR 引入的。处理（第 2 节、第 7 节）：
  - 前置修复列为 T-1235 的第一项：`Restart` 时 `source_root` 为空就走 `FreshInstall`，附独立回归用例；「发布未完成」这一个中断用例随修复由 T-1235 验收，T-1233 负责通知逻辑与其余用例，依赖方向不变；
  - 中断用例规定断言顺序：先断言进入 `Serving`，再断言来源仍是新装，最后断言没有横幅；启动失败或跳过不算通过。
- **状态**：本 ADR 改为 Accepted。[ADR-008](./ADR-008-chinese-fixed-ui.md) 的状态与 [ADR 索引](./README.md) 同步更新，本 ADR 可以单独合入。

## 实施记录（ATM-T-1233，Codex peer r1 CHANGES_REQUESTED → r2 APPROVED）

实施评审对设计正文的影响只有下面几处，其余是实现缺陷，已在代码里修掉（回应见 `output/peer-ATM-T-1233-r1-response.md`、`output/peer-ATM-T-1233-r2-response.md`）。

- **富文本条目的类型规则（r1 P2-03，r2 认可）**：第 1 节「类型化的 key」原写「函数条目把返回值放宽为 `string | ReactNode`」。实现改为按中文条目声明的返回类型分流：`string` 保持 `string`，其余放宽为 `ReactNode`（`packages/ui/src/i18n/types.ts` 的 `EntryResult`）。理由：全部放宽会让调用处无法把结果放进只收字符串的属性；`ReactNode` 本身含字符串，富文本条目上两种语言仍可自由选择文字或节点。目录一致检查按同一口径：非函数叶子必须是字符串，函数结果必须是字符串、元素或元素数组，富文本按 `renderToStaticMarkup` 的结果判断非空与英文里有没有中文（含属性）。类型对照在 `packages/ui/test/i18n-samples/rich-contract.ts`，经根 `tsconfig.json` 做类型检查。
- **可见位置的错误码例外（r1 P2-02）**：第 5 节「机器标识不在可见位置里」按位置理解；全大写不是豁免。唯一的例外按语法位置限定：`packages/ui/src` 里 `new Error(...)` 的参数是带下划线的全大写错误码（内部不变量，例如 `ATM_DIALOG_PROVIDER_MISSING`）。
- **棘轮的 CI 判定（r1 P1-01）**：第 5 节「CI 上取不到基线直接报红」里的「CI」指 `CI=1` / `CI=true`（不分大小写）或 `GITHUB_ACTIONS=true`——发布验证工作流与 `scripts/release.ts` 设的是 `CI=1`。只有引用可解析、`git ls-tree` 成功且树里确定没有清单时才以初始清单为基线；列树、读文件、解析失败都按「取不到」处理。运行该守卫的工作流（`ci.yml`、`windows-release-validation.yml`）checkout 都是 `fetch-depth: 2`。
- **发布脚本的语言（第 6 节）**：守卫按启动点逐个检查环境的实际来源（`apps/desktop/test/script-language-scan.ts`）；装到用户自己机器上的真实安装（`release-and-install.ts`、`launch-installed-app.ts` 的直接启动）用 `withLanguage(env, "user")`，只去掉继承的 `ATM_LANG`、不钉语言。
- **首次升级提示的真实宿主验收（r1 P2-04）**：`scripts/language-smoke.ts`（`pnpm smoke:language`），smoke 构建用 `ATM_SMOKE_SYSTEM_LANGUAGE` 指定系统显示语言（生产构建不编译这段）。重开窗口经第二实例 SHOW，与托盘「打开」走同一个 `request_show`，但不是实际点击托盘菜单。

**后续事项**：

- **T-1236**：Agent HTTP 的 `reason` 等价测试改为经实际 `reply()`（响应体、状态与相关头逐字节比较，并在实际响应路径注入泄漏验红）。r2 判为 P2 后续，当前无泄漏路径。同时启用 `errors.code` 覆盖守卫（现为 `it.todo`）。
- **T-1233 的 CI 验收**：棘轮基线在真实 CI 上的解析（PR 取目标分支、push 取 `HEAD^1`）随第一次推送的草稿 PR 验收，结果记入该 PR。
- **T-1235**：「发布未完成」中断点的前置修复与用例（原定，不变）。

## 实施记录（ATM-T-1237 视觉验收与收尾）

- **棘轮删除**：两份待迁移清单都已清空，TS 的 `i18n-pending.json` / `i18n-pending.initial.json`、基线比较（`git show` 基线、CI 判定）与 Rust 的 `literal-pending.txt` 一并删除；`ci.yml` 的 `fetch-depth: 2` 与目标分支拉取、`windows-release-validation.yml` 的 `fetch-depth: 2` 只为基线存在，一并撤回。守卫改为「扫描面里一个违规都不许有」，各自验红（往 `features/settings.tsx` 写回中文标题、往 `host/src/tray.rs` 加中文常量，都变红）。
- **按界面文字定位的脚本**：经 `scripts/ui-catalog.ts` 从目录取文字（`native-screens`、`source-choice-smoke` 跟随 `--lang`，其余脚本与宿主环境同为中文默认）；改动前后中文值逐条相等。第 6 节列出的 `packaged-blur-benchmark.ts` 里的中文只是种子数据，不是定位，未改。`native-screens --lang en` 配英文示例数据（`scripts/readme-seed-en.ts`，同一套灌数据步骤经映射写入英文，漏译即报错）。
- **`english.spec.ts` 与第 5 节「ASCII 夹具」的出入**：e2e 服务整轮共用一个库，别的 spec 已写入中文名字的项目与任务，夹具无法保证全是 ASCII。判定改为：拦下页面自己的 API 应答，只收数据字段（名称、标题、摘要、Agent 写的说明、时间线 `facts` 等）里的字符串，页面文字与读屏属性去掉这些数据后不得再有中文；服务端生成的说明（`message`、`detail`、`reason`、`action` 等）不算数据。`data-diagnostic`、`data-user-content` 照旧豁免。验红：在 Agent 页插入一个中文 span，用例报出。
- **视觉验收的截法**：中英 × 明暗 × 29 个画面在浏览器模式（Playwright + `atm-core-e2e`，1440×900）截取；真实宿主（WebView2）另用 `native-screens --backend v3 --lang en` 截 12 个主要页面。托盘菜单、安装器与宿主对话框没有截图：前者要在真实桌面上弹出并保持菜单，后者要构造安装失败，均不在隔离环境里可控；它们的英文由 `tray.rs` / `i18n.rs` 的逐行用例覆盖。
- **视觉验收顺带改变的中文显示**（都是缺陷修复，各有用例）：备份行按 `backupKindLabel` 显示种类（不再一律「手动备份」或空着）；Agent 页会话工作状态、对账行会话连接状态显示叫法而非原始枚举；记录视图读完后不再显示「已加载 N 项，已全部加载」，与任务列表一致。
- **措辞拍板后未改的一处**：派单关闭（`DISPATCH_DISABLED`）的中文原话「请先在 ATM 设置里打开『交给 Claude』」与设置页开关名「自动开工」不一致，但这句由 `dispatch` 生成后，除了经 ui-bridge 给桌面界面，还会经 `sync` 的 `dispatch_outcome` → `ack_error` 写进手机命令回执的 `dispatchError.message`（派单台账按命令 ID 持久、重放原样返回），属于对外输出，按第 1 节「对外输出字节不变」不改。英文界面按错误码渲染，已经指向 Claude auto-start。要统一需连同手机端的显示与回执兼容一起评估。

## 附注（ADR-020 密钥库，2026-12-11）

ADR-020 §7.4 要求新的密钥库领域码进入客户端目录与 `isAtmErrorCode`，客户端要认得原码（密钥库 WI-01/02 评审 r1 P1-05）。这与第 3 节第 1 条「策略契约不动」的关系如下，第 1 条担心的情形不会出现：

- 2.x 的 108 项原样留在 `LEGACY_ERROR_POLICIES`，状态码、可重试与输出不变；`domain/tests/errors.rs` 仍逐项对照这 108 项。
- 密钥库的 15 个码（`VAULT_*`、`SECRET_*`、`PROJECT_PATH_UNBOUND`）**连同策略**放在 `VAULT_ERROR_POLICIES`，与 Rust 目录逐项一致（同一个测试文件的独立用例），再合进 `ERROR_POLICIES`。识别与策略同时加，`AtmError` 构造时查得到默认值，不会出现「识别通过、策略查不到」的二次异常。
- 界面专有码（`SYNC_UNAVAILABLE` 等）仍不进 `ERROR_POLICIES`，照旧由 `rawCode` 承接。
