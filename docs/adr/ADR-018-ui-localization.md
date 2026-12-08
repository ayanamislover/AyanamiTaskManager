# ADR-018：界面中英双语，Agent 侧文字保持中文

状态：Proposed（2026-12-08，ATM-T-1232；随 3.3.0 发布）。接受后修订 [ADR-008](./ADR-008-chinese-fixed-ui.md) 的「中文 UI」部分：英文枚举、固定领域字段、集中映射、不裸露内部状态这几条照旧，只是「集中映射」从一份中文表变成中英两份目录。

## 背景

3.2 的用户可见文字全部是硬编码的简体中文：桌面界面（`packages/ui/src` 55 个文件、约 1180 行、860～930 条不重复文案，外加 `apps/desktop/src/renderer.tsx` 的窗口按钮）、原生部分（宿主托盘与对话框、`atm-setup`、根启动器、`atm.exe` CLI，约 200 条）、服务产生的错误提示（`service` / `domain` 里约 290 处 `DomainError`，一半是 `format!` 拼出来的）。

3.3.0 做完整英文化。范围外：手机端；所有给 Agent 看的文字（MCP 工具说明、错误信封里的 `message` 与 `fix.why`、brief 里拼出的文字、`ATM_AGENT_GUIDE`、Skills、`docs/`）。**Agent 经 MCP / Agent HTTP 拿到的字节不变**——它们有 `http/tests/snapshots` 的逐字节快照与每个 profile 的字节预算。

调研时确认的几件事实，决定了下面的取舍：

- **界面的错误文字就是服务端的 `message`。** `ErrorState`、`MutationErrorAlert`、各处 `notify` 都直接显示 `error.message`；唯一按码映射的是 `presentation.tsx` 的 `agentIntegrationErrorMessage`（而且是在 message 里找码子串）。
- **同一个 `DomainError` 同时流向 Agent 和界面。** 界面的写入走与 MCP 工具同一个处理器（`ui-bridge/src/handlers.rs` 的 `tool()`），错误经 `envelope_reply` / `domain_reply` 转成 2.0 信封。User 主体只在 `ui-bridge` 构造（P-003），所以 `ui-bridge` 是「这是给人看的」唯一可靠的判定点。
- **3.x 新增的错误码到界面时被抹成了 `INVALID_RESPONSE`。** `packages/client/src/http.ts` 用 `isAtmErrorCode` 对照 2.x 的 `ERROR_POLICIES`（107 个码），而 Rust 目录有 125 个：`STORE_BUSY`、`DATABASE_DAMAGED`、`CLAIM_NOT_OWNED`、`WORK_ITEM_TERMINAL`、`SERVICE_UNAVAILABLE`、`TARGET_CHANGED`、`SCOPE_RESTORED`、`OPERATION_UNDONE_BY_RESTORE` 等 18 个码在客户端都变成了 `INVALID_RESPONSE`。今天没人发现，是因为界面只看 message；一旦按码渲染，这就是缺陷。
- **语言必须在没有数据库时也拿得到。** 数据库读不出（`damaged-database`）、数据源冲突（`data-source-choice`）时界面照样要渲染，托盘照样要有菜单；`atm-setup` 与根启动器根本不连服务；CLI 只带 Agent 凭证。
- **WebView2 的 `navigator.language` 不能当用户的选择。** wry 0.55 建环境时固定用 `GetUserDefaultUILanguage()` 设 `CoreWebView2EnvironmentOptions.Language`，所以生产里它只反映 Windows 显示语言，反映不了应用内的切换；在 vite dev server + Playwright 里它是浏览器的 locale（Playwright 默认 `en-US`）。
- **CI 是英文 Windows。** 任何「跟随系统」的默认值在 CI 上都会变成英文，而现有几百条测试用中文定位和断言（`packages/ui/test` 约 300 处、`apps/desktop/e2e` 约 350 处、`scripts/native-screens.ts` 等打包烟测、CLI / jobs 的 Rust 测试）。
- **中文自己就有两套叫法。** `protocol` 的 `WORK_ITEM_STATUS_LABELS`（待整理 / 可开始 / 已认领 / 进行中 / 待验收）与 `ui/src/task-progress.ts`（待规划 / 待开始 / 已领取 / 执行中 / 验收中）不一致。

## 决策

### 1. 界面文案目录：自写，不引入依赖

**不引入 i18n 库。** 目录就是 TypeScript 对象，带参数的条目是函数；复数、日期、数字、相对时间全部用 WebView2 自带的 `Intl`。运行时代码约 150 行。

| 方案                    | 体积（min+gz） | 缺 key / 拼错 / 参数类型                            | 额外构建                     | 结论                               |
| ----------------------- | -------------- | --------------------------------------------------- | ---------------------------- | ---------------------------------- |
| i18next + react-i18next | 约 20 KB       | 要做模块增强，900 多个 key 的模板字面量类型拖慢 tsc | 无                           | 多出的是用不到的后端、检测、懒加载 |
| react-intl（FormatJS）  | 约 30 KB       | 字符串 id，参数不进类型                             | 抽取工具链                   | ICU 对两种语言是过度设计           |
| Lingui / Paraglide      | 小             | 好                                                  | Babel/SWC 宏或 vite 编译插件 | 换来的东西自写也有                 |
| 自写（推荐）            | 0              | `tsc` 直接检查：缺 key、多 key、参数个数与类型      | 无                           | 采用                               |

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

- **类型化的 key**：`Messages<T>` 把字符串条目映射成 `string`、函数条目保留参数并把返回值放宽为 `string | ReactNode`、对象递归。`en` 对象字面量少一个 key、多一个 key、参数不对都是编译错误；调用处是属性访问，拼错也是编译错误。没有字符串 key，就没有运行时查找与「key 不存在」的分支。
- **插值**：函数参数。需要富文本（例如句中嵌一个按钮名或 `<code>`）的条目返回 `ReactNode`，这类文件用 `.tsx`。
- **复数**：英文条目里用 `plural(n, { one: "# task", other: "# tasks" })`（`Intl.PluralRules("en")`）；中文条目直接写模板字符串，不调 `plural`。
- **日期、数字、相对时间**：现有的 `formatTime`（`Intl.DateTimeFormat("zh-CN")`）、`mcp-bridge-panel` 的 `toLocaleString("zh-CN")`、`project-statistics-panel` 的 `toLocaleString()`、`reconciliation.ts` 与 `mobile-sync-support.ts` 两处手写的「刚刚 / N 分钟前」一起收进 `i18n/format.ts`，由 `useFormat()` 按当前语言取：中文 `zh-CN`；英文 `en-US`，统一 24 小时制（`hourCycle: "h23"`），月份用缩写（`Dec 8, 14:05`）。相对时间用 `Intl.RelativeTimeFormat(locale, { numeric: "auto" })`，「刚刚 / just now」仍是目录条目。`formatDuration` 的 `3h 12m` 本来就与语言无关，不动。
- **组织**：`packages/ui/src/i18n/` 下 `index.ts`（Provider、`useT`、`useFormat`、`useLanguage`）、`types.ts`、`format.ts`，以及 `zh-CN/<命名空间>.ts` 与 `en/<命名空间>.ts` 一一对应，各有一个 `index.ts` 汇总。命名空间按功能区，与 `features/` 对齐：`common`、`status`、`shell`、`overview`、`projects`、`project`、`tasks`、`records`、`timeline`、`reconcile`、`knowledge`、`agents`、`settings`、`data`（备份、导入导出、数据源、库损坏）、`mobileSync`、`dispatch`、`errors`。
- **600 行预算**：`source-size-budget.test.ts` 扫的是 `apps/*/src` 与 `packages/*/src` 下全部 `.ts/.tsx`，目录文件同样受限。按上面的切法，最大的命名空间（`tasks`，约 150 条）也在 250 行以内；超了就再按子区拆（`tasks/drawer.ts`），**不进 `architecture-exceptions.json`**。不用 JSON 目录绕开预算：JSON 表达不了参数类型。
- **命名规范**：命名空间与 key 用 camelCase，按「这段文字在界面上的角色」起名而不是复述内容（`emptyTitle`、`confirmTrash.message`、`actions.restore`、`notify.restored`），这样改措辞不用改 key；只给读屏的文字以 `Aria` 结尾；枚举的叫法用枚举值本身做 key 并写成 `Record<枚举, string>`（`t.status.workItem.BLOCKED`），新增枚举值时两种语言都会编译失败。跨功能区的通用词（确定、取消、重试、暂无、不可用）只放 `common`；拿不准是否通用的先放自己的命名空间，收尾时再合并。
- **非组件代码**：`presentation.tsx`、`reconcile-actions.ts` 这类纯函数显式接收 `t`（或 `Catalog`）参数，不用全局可变的「当前目录」——全局变量切换语言时不会触发重渲染。
- **默认值**：React context 的默认值是中文目录。生产的根组件必然包一层 Provider（有一条测试断言这一点）；没包 Provider 的单元测试自动是中文。
- **随语言变的逻辑**：个别逻辑本身绑着中文，例如 `sidebarProjectHint` 对长 ASCII 名称提示「建议改用简洁中文名称」——英文界面下长 ASCII 名称是常态，这条提示在英文下不出现。改文案时遇到这类就改逻辑，不硬翻。
- **数据不翻译**：项目名、任务标题、记录正文、Agent 写的进度都是用户/Agent 的数据，原样显示。服务端在数据里写下的默认值（例如 `work/create.rs` 自动建的里程碑标题「执行」）也是数据，不随语言变。
- `protocol` 包里的 `*_LABELS` 留给手机端（范围外）；桌面端不再引用它们，状态叫法统一从目录取。顺带把上面两套中文状态叫法收成一套（见「待拍板」）。

### 2. 语言设置：宿主持有，存在 3.x 根下的偏好文件里

**取值**：偏好 `"system" | "zh-CN" | "en"`，生效语言 `"zh-CN" | "en"`。

**存放**：`N\preferences.json` 里的 `language` 字段（`N` = `%LOCALAPPDATA%\AyanamiTaskManager3`，测试用 `ATM3_DATA_DIR` 换掉；安装版与便携版共用），临时文件 + rename 原子写（沿用宿主 `health::write_atomically` 的写法）。不放 `N\runtime\`（那里是 `daemon.json`、`host.json` 这类随进程生灭的文件），也不放安装根的 `state\`（便携版换目录就丢）。不进 core 的 `settings` 表，理由：

- 库读不出、数据源冲突、服务还没起来时都要用它，`atm-setup`、根启动器、CLI 也要用它——这些都拿不到数据库或没有 User 能力；
- 它与「登录自启动」（宿主本地、存注册表）、主题（界面本地）同属外壳偏好，不是项目事实；放进库会被整库备份的恢复回滚；
- 不用注册表：注册表是整机共享的，开发机上的测试、烟测会读到用户自己的选择而不确定；文件在 `ATM3_DATA_DIR` 里，沙箱天然隔离。

**解析顺序**（新 crate `atm-locale` 的 `resolve(n)`，宿主、`atm-setup`、根启动器、CLI、`jobs` 共用）：

1. 环境变量 `ATM_LANG`（`zh-CN` / `en`）：给测试与 CI 钉语言，也给想临时换语言的用户；
2. 偏好文件里的显式选择 `zh-CN` / `en`；
3. 偏好是 `system` 或没有文件：取 Windows 显示语言——`GetUserPreferredUILanguages(MUI_LANGUAGE_NAME)` 的第一项，失败时退回 `GetUserDefaultUILanguage()`。主语言是 `zh` 的用中文，其余用英文。不用 `GetUserDefaultLocaleName`：那是区域格式，不是显示语言。

**老用户升级**：3.3 首次启动时如果还没有偏好文件，但 `N\data\atm.sqlite`（或 2.x 根）已经存在，说明这是升级而不是首次安装——写下 `zh-CN`，保持他们一直在用的中文；没有旧数据才写 `system`。`resolve` 在「没文件但有旧数据」时同样返回中文，所以先于宿主运行的更新安装器也是中文。（这条是否采用见「待拍板」。）

**界面读写**：

- 宿主建 WebView 时把 `{ preference, resolved }` 写进注入脚本（`bridge::INIT_SCRIPT` 从常量改成按语言生成），`window.ayanamiDesktop.language` 在首帧之前就有，不会先闪一屏错的语言；渲染器启动时同步设置 `document.documentElement.lang`（`index.html` 里写死的 `zh-CN` 只是兜底）。
- 新增宿主本地方法 `setLanguage(preference)`（`bridge.rs` 的 `Local`，参数只认三个值）：写文件、更新进程内的当前语言、重建托盘菜单与提示、返回新的 `{ preference, resolved }`。界面收到后切换 Provider 的状态，整棵树重渲染，即刻生效，不重载页面。已经弹出的通知、已经显示的 toast 保持原语言。
- 设置页「维护与 Windows」一节，自启动旁边加一行语言选择（自绘 `AtmSelect`，与该节已有控件同一套外壳）：跟随系统 / 简体中文 / English。语言名用各自的本名，不翻译。
- 没有宿主桥的浏览器模式（vite dev server、e2e、README 截图）：`?lang=` → `localStorage["atm.language"]` → `navigator.language`。只有这条路径读 `navigator.language`。

**宿主**：托盘（`tray.rs` 已经按快照重建菜单，切换时多一次重建）、宿主对话框、Toast 通知（`jobs/src/notify.rs`）、更新提示都在用到时读 `atm_locale::current()`。

**atm-setup / 根启动器**：启动时 `resolve(v3_root)`，只读，不写偏好文件。

**CLI**：自己的输出（帮助、用法错误、`doctor` / `recover` 的说明）按 `resolve` 的结果；`--json` 的字段名与错误码不变。经 Agent HTTP 转来的服务端 `message` 属于 Agent 路径，保持中文（见第 3 节与「待拍板」）。

### 3. 核心错误提示：界面按错误码渲染，服务端 message 保持中文

比较过两种做法：

|                | A：`ui-bridge` 按语言渲染 message                       | B：界面按 `code` + `details` 自己渲染（推荐）                                            |
| -------------- | ------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| Agent 字节不变 | 要保证只在 User 路径换文字，靠纪律                      | 服务端 message 一个字不动，天然成立                                                      |
| 英文写在哪     | Rust 里另起一份目录，与界面目录两套术语                 | 与其余界面文案同一份目录、同一张术语表、同一条 key 守卫                                  |
| 改动面         | 约 290 个构造点都要给出英文（一半是 `format!`）         | 按码写约 60 条，通用码的少数构造点补一个子码                                             |
| 中文界面       | 要么重写一遍中文，要么回退原文                          | 原样显示服务端 message，零回归                                                           |
| 精确度         | 每处都能写到最具体                                      | 通用码（`INVALID_ARGUMENT`、`VALIDATION_ERROR`、`NOT_FOUND`）只到「哪个字段 / 哪类对象」 |
| 以后加错误     | 每个新错误都要两种语言，负担落在给 Agent 写的服务代码上 | 新码不写英文就走兜底文字，守卫提醒补齐                                                   |

在 290 处里，`session.rs`、`review.rs`、`rebind.rs`、`http` 下的约 80 处只有 Agent 碰得到（User 没有 session，也不提交复核）；剩下的大多是参数与 schema 校验，界面的表单在提交前已经挡住。界面真正可能显示的是约 60 个码：版本冲突、找不到、生命周期冲突、非法状态转换、依赖环、完成门槛、备份与导入的各种失败、库忙、库损坏等，而它们大多一码一义。

**决定采用 B**，具体是：

1. **客户端保留真实错误码。** `packages/errors` 的 `ERROR_POLICIES` 补齐 Rust 目录里那 18 个 3.x 码；`domain/tests/errors.rs` 从「TS ⊆ Rust」改为两边相等。宿主桥自己的码（`SERVICE_BUSY`、`SOURCE_CONFLICT`、`SOURCE_CHOICE_RUNNING`、`SOURCE_NOT_IN_CONFLICT`）、`ui-bridge` 的 `DISPATCH_UNAVAILABLE` / `SYNC_UNAVAILABLE`、Agent 集成码与更新状态码列成一份「界面专有码」清单，一起进守卫。
2. **`errorText(error)`**（`i18n/errors.ts`，所有显示错误的地方都经过它：`ErrorState`、`MutationErrorAlert`、`notify`、`agentIntegrationErrorMessage`）：中文时返回 `error.message`，行为与今天相同；英文时取 `t.errors.code[code]?.(details)`，没有就是兜底的 `t.errors.fallback(code)`（「Something went wrong (CODE).」一类，带上码便于排障）。`INVALID_ARGUMENT` / `VALIDATION_ERROR` 用 `details.problems` / `details.field` 说出是哪个字段。
3. **通用码的子码只给界面。** `DomainError` 加一个 `reason: Option<&'static str>`；`Envelope` 里同名字段 `#[serde(skip)]`，所以 Agent 信封的序列化不变；只有 `ui-bridge` 的 `domain_reply` / `envelope_reply` 把它写成 2.0 信封里新增的 `error.reason`。只在界面确实会遇到的通用码构造点补子码（估计 30～40 处），界面按 `code.reason` 取文字。加一条 Rust 测试：带 `reason` 的错误经 Agent 信封序列化后不含这个字段。
4. **成功应答里的说明文字同样按码。** 更新状态（`jobs/src/update.rs` 的 `action_for`）界面按 `code` 自己写；`read/metrics.rs` 一类的 `message` 字段按状态码映射；派单历史的 `run.error` 是写进历史的自由文本（「派单已关闭」「用户取消」），历史记录加一个 `errorCode`（只增字段，手机端不受影响），界面按码渲染，旧记录照原文显示。
5. `packages/client` 自己产生的错误（分页安全上限、非 JSON 应答）也是「码 + 中文 message」，同样由 `errorText` 按码出英文；`client`、`protocol`、`errors` 三个共享包不进中文字面量守卫。

代价：英文界面在通用码上没有中文那么具体；本地化后的中文与英文在少数提示上内容不完全对等。两者都可接受：英文的兜底仍然给出码与字段，排障需要的信息不缺。

### 4. 守卫

**TS：生产代码不得有中文字面量**（`packages/ui/test/i18n-literal-guard.test.ts`）

- 扫描面：`packages/ui/src/**/*.{ts,tsx}` 与 `apps/desktop/src/renderer.tsx`。断言扫描面不少于 60 个文件且包含几个点名的文件，防止路径写错后永远是绿的。
- 用 TypeScript 编译器 API 遍历 AST，只看 `StringLiteral`、`NoSubstitutionTemplateLiteral`、模板字符串的各段、`JsxText`、JSX 属性的字符串值。注释不是 AST 节点，天然豁免，不靠正则去猜什么是注释。
- 字符集：`/[\p{Script=Han}　-〿！-～]/u`（汉字、全角标点「，（）：」等）。必须带 `u` 标志：本次调研里 grep 的 `\x{4e00}` 在本机 locale 下就静默失效过一次。
- 豁免只有三类，都按路径写死：`i18n/zh-CN/**`；语言选择器里各语言的本名（单独一个 `languageNames` 常量文件）；迁移期的待办清单（见下）。测试文件不在 `src` 下，不用豁免。
- 阳性对照：取一个真实的已迁移文件，分别把一处 `t.x.y` 换回 `"设置"`、JSX 文本、`aria-label="关闭"`、模板字符串里的中文，四种写法都必须报出这个文件；再验证 `// 中文注释`、`/** 中文 JSDoc */` 不报。按全局规则，实现时逐条把根因写回去确认用例真的变红。
- **迁移期的棘轮**：守卫随基础设施一起上线，带一份 `i18n-pending.json`（尚未迁移的文件，一行一个、排序）。清单里的文件可以有中文；清单里的文件已经没有中文时也报红（逼着删掉条目）。界面文案那一步完成时清单必须为空，视觉验收那一步把棘轮机制本身删掉。

**TS：中英目录一致**（`packages/ui/test/i18n-catalog.test.ts`）

- 主要靠类型：`en` 的每个命名空间都标注为 `Messages<typeof zh>`。
- 运行时再比一次（防 `as any` 与类型断言）：两边 key 树完全相同；对应条目同为字符串或同为函数，函数的 `length` 相同；英文条目的值（函数用占位参数调用一次）不含上面的中文字符集；中文条目非空。
- 「界面专有码」清单 + Rust 目录里界面可达的码，每个在 `t.errors.code` 里都有英文条目（漏了就走兜底，但守卫要求补齐）。

**TS：英文渲染不漏中文**（视觉验收前的最后一道）：主要页面在 `en` 下用 ASCII 夹具渲染，断言输出的文字、`aria-label`、`title`、`placeholder` 里没有中文字符（语言本名除外）。它兜住静态守卫看不到的运行时拼接，比如漏改的服务端 message。

**Rust**

- 目录：新 crate `atm-locale` 提供 `Lang`、`current()`、`set_current()`、`resolve()`、测试用的线程局部 `scoped(lang, || ..)`，以及 `pub struct Text { zh: &'static str, en: &'static str }` 与 `const fn Text::new(zh, en)`。各 crate 的文字集中在自己的 `src/i18n.rs` 里写成 `pub const TRAY_OPEN: Text = Text::new("打开绫波任务管理器", "Open AyanamiTaskManager");`；带参数的写成按 `match current()` 分支的函数。两种语言缺一个就编译不过，key 一致由类型系统保证，不需要另写守卫。
- 中文字面量守卫（`atm-locale/tests/literal_guard.rs`）：扫 `host`、`launcher`、`setup`、`cli` 的 `src/**`，以及 `jobs/src/notify.rs`、`jobs/src/update.rs`；跳过 `i18n.rs`、`//` 与 `/* */`（含嵌套）注释、文档注释、`#[cfg(test)]` 模块；正确处理原始字符串 `r#"…"#` 与字符字面量。阳性对照同 TS：往真实文件里放回一个中文字面量必须变红，中文注释与测试模块里的中文不报。另断言每个 `Text::new` 的英文参数里没有中文。
- **刻意不扫** `domain`、`service`、`store`、`http`、`ui-bridge`、`mcp-shim`、`dispatch`、`sync`：它们的中文是 Agent 路径的事实或界面按码渲染时的中文原文。守卫里把这份排除清单连同理由写明，并断言它们确实被排除，免得以后有人「顺手修掉」而改动了 Agent 拿到的字节。Agent 侧的字节由既有的 `http/tests/snapshots` 与工具字节预算继续把关。

### 5. 现有测试：钉住中文，不改断言

不把断言改成 key：断言 key 只能证明调用了哪条目录，证明不了用户看到的文字，几百处改动的收益抵不上成本。做法是**所有既有测试默认跑中文**，英文另加少量专门的用例。

- **单元测试**（`renderToStaticMarkup` 等 34 个文件）：context 默认中文，零改动。约 10 处读源码断言中文的用例（`expect(source).toContain("…")`）改为断言目录条目或渲染结果。每个迁移批次给自己的功能区加至少一条 `en` 渲染用例。
- **e2e**（vite dev server + 浏览器，没有宿主桥）：`playwright.config.ts` 的 `use` 加 `locale: "zh-CN"`，现有 spec 不动；新增一个 `english.spec.ts`，用 `test.use({ locale: "en-US" })` 走主要导航与一个写入流程。
- **打包与原生烟测**（`scripts/native-screens.ts`、`packaged-smoke.ts`、`window-smoke.ts`、`login-startup-smoke.ts`）：拉起宿主时传 `ATM_LANG=zh-CN`。CI 是英文 Windows，不钉就会整体变英文、全部用中文定位的步骤失败。`native-screens` 再加一轮 `ATM_LANG=en` 出英文截图，供视觉验收。
- **Rust**：单元测试里用 `atm_locale::scoped(Lang::ZhCn, ..)`，不用进程级的 `set_current`（同一进程里的测试并发跑，全局切换会互相干扰）；CLI 的集成测试（`cli/tests/support` 已经设 `ATM3_DATA_DIR`）同样传 `ATM_LANG=zh-CN`，另加几条英文输出的用例。`ui-bridge` 测试里的中文是服务端原文，不受影响。

### 6. 工作拆分

依赖顺序：T-1233 → T-1234 / T-1235 / T-1236 并行 → T-1237。

| 任务                    | 内容                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | 规模估计                                                 |
| ----------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------- |
| ATM-T-1233 基础设施     | `i18n/`（Provider、`useT`、`useFormat`、`Messages`、`plural`、`format.ts`）；`common`、`status` 两个命名空间与 `presentation.tsx`、`async-state.tsx` 的迁移（后面各批都要引用）；全部命名空间的空文件与汇总 `index.ts` 预先建好；`atm-locale` crate（解析、偏好文件、系统语言、`Text`、`scoped`）；宿主 `setLanguage`、注入脚本、托盘重建；设置页语言选择；浏览器模式的语言来源；Playwright 与烟测脚本钉中文；TS 字面量守卫（带棘轮清单）、目录一致守卫、Rust 守卫骨架；ADR-008 状态与 ADR 索引更新 | 约 1500 行（一半是测试），1 个 agent，1～1.5 天          |
| ATM-T-1234 界面文案     | 其余约 800 条文案迁入目录并写英文；每批删掉自己在棘轮清单里的行，加 `en` 渲染用例                                                                                                                                                                                                                                                                                                                                                                                                                   | 每批 150～250 条、600～900 行 diff；见下方并行方案       |
| ATM-T-1235 原生部分     | 托盘、宿主对话框与 Toast、更新提示（`jobs`）、根启动器、`atm-setup` 的提示与对话框、开始菜单快捷方式名与说明、CLI 帮助与本地错误                                                                                                                                                                                                                                                                                                                                                                    | 约 200 条、800 行，1 个 agent（或 CLI 单独拆一个），1 天 |
| ATM-T-1236 核心错误提示 | `ERROR_POLICIES` 补齐与双向守卫；`errorText` 与 `errors` 命名空间（约 60 个码）；`DomainError.reason` 与 `ui-bridge` 透传、30～40 处子码；更新状态码、派单 `errorCode`、成功应答里的说明文字；Agent 字节不变的测试                                                                                                                                                                                                                                                                                  | 800～1200 行，1 个 agent，1 天                           |
| ATM-T-1237 视觉验收     | 中英 × 明暗 × 主要页面截图与逐页检查（英文普遍长 30%～60%：侧栏、标签页、按钮、徽章、表头最容易溢出）；托盘、安装器、对话框在英文下的截图；英文渲染不漏中文的用例；删棘轮；README / README.en.md 里「界面只有中文」的说明、发布说明                                                                                                                                                                                                                                                                 | 0.5～1 天，修 CSS 的量看截图                             |

**界面文案适合并行**，按功能区切成互不相交的五批，每批独占自己的源文件、命名空间文件和功能测试：

1. 外壳与总览：`shell/*`、`routes/*`、`app.tsx`、`overview*`、`projects.tsx`、`command-palette`、`quick`、`cursor-collection`、`renderer.tsx` 的窗口按钮（约 200 条）；
2. 任务：`task-drawer`、`project-task-views`、`project-task-controls`、`create-task-modal`、`create-record-modal`、`task-progress.ts`、`task-dispatch`（约 210 条）；
3. 项目页：`project.tsx`、`project-summary`、`project-progress-strip`、`project-diagnostics`、`project-statistics-panel`、`project-update-modal`、`timeline*`、`reconcil*`（约 190 条）；
4. 知识库与 Agent：`knowledge*`、`agents`、`agent-integration-card`、`mcp-bridge-panel`（约 190 条）；
5. 设置与数据：`settings*`、`mobile-sync-*`、`dispatch-panel`、`project-data-modal`、`data-source-choice`、`damaged-database`、`deleted-backup-recovery`（约 330 条，可再拆成「设置 + 手机同步」与「派单 + 数据工具」）。

冲突面只剩三处，都事先消掉：汇总 `index.ts` 由 T-1233 预先接好全部命名空间；`common` 在 T-1233 里定稿，各批不往里加，确有通用词先放自己的命名空间，T-1237 统一合并；棘轮清单一行一个文件，各批只删自己的行，合并冲突是平凡的。`e2e/desktop.spec.ts` 这类跨功能区的测试因为钉了中文不需要改。英文措辞的一致性靠下面的术语表，T-1237 再统一过一遍。

### 7. 术语表（雏形）

与 README.en.md 已有的叫法保持一致；枚举值本身（`READY`、`DONE`）在 API 与 Agent 侧不变。

| 中文                                                  | 英文                                                                             | 说明                                              |
| ----------------------------------------------------- | -------------------------------------------------------------------------------- | ------------------------------------------------- |
| 绫波任务管理器 / ATM                                  | AyanamiTaskManager / ATM                                                         | 产品名不翻译，同 README.en.md                     |
| 受管项目                                              | managed project                                                                  |                                                   |
| 工作项 / 任务                                         | work item / task                                                                 | 统称 work item；类型 `TASK` 叫 task               |
| 目标                                                  | objective                                                                        |                                                   |
| 里程碑                                                | milestone                                                                        |                                                   |
| 大型事项（EPIC）                                      | epic                                                                             |                                                   |
| 子任务 / 缺陷 / 研究 / 评审                           | subtask / bug / research / review                                                | `WORK_ITEM_TYPE`                                  |
| 待整理、待规划（BACKLOG）                             | Backlog                                                                          | 中文两套叫法需先统一                              |
| 可开始、待开始（READY）                               | Ready                                                                            |                                                   |
| 已认领、已领取（CLAIMED）                             | Claimed                                                                          | 动作「领取」= claim，「释放」= release            |
| 进行中、执行中（IN_PROGRESS）                         | In progress                                                                      |                                                   |
| 受阻（BLOCKED） / 阻塞                                | Blocked / blocker                                                                |                                                   |
| 等待用户（WAITING_USER）                              | Waiting on you                                                                   | README 用 "waiting on you"；待拍板                |
| 等待其他 Agent（WAITING_AGENT）                       | Waiting on agent                                                                 |                                                   |
| 待验收、验收中（VERIFYING）                           | Verifying                                                                        | 用户侧的「验收」动作与收件箱叫 acceptance；待拍板 |
| 已完成 / 已取消                                       | Done / Cancelled                                                                 |                                                   |
| 优先级：低 / 普通 / 高 / 紧急                         | Low / Normal / High / Critical                                                   |                                                   |
| 健康度：进展正常 / 存在风险 / 偏离计划 / 尚未判断     | Health: On track / At risk / Off track / Not assessed                            |                                                   |
| 进度 / 进度来源                                       | progress / progress source                                                       |                                                   |
| 检查项 / 必证 / 证据                                  | checklist item / evidence required / evidence                                    |                                                   |
| 记录                                                  | record                                                                           | README：long-lived records                        |
| 决策 / 约束 / 事实 / 风险 / 参考 / 经验 / 验证 / 豁免 | Decision / Constraint / Fact / Risk / Reference / Lesson / Verification / Waiver | `RECORD_KINDS`                                    |
| 交接                                                  | handoff                                                                          |                                                   |
| 简报                                                  | brief                                                                            |                                                   |
| 会话 / Agent 会话                                     | session / agent session                                                          |                                                   |
| 主 Agent / 子 Agent / 审阅者 / 观察者                 | Primary agent / Subagent / Reviewer / Observer                                   |                                                   |
| 单 Agent / 自动判断 / 多 Agent                        | Solo / Auto / Multi-agent                                                        | 协作模式                                          |
| 独立复核                                              | independent review                                                               |                                                   |
| 知识库 / 知识条目                                     | knowledge base / entry                                                           | README：shared knowledge                          |
| 对账 / 需对账                                         | reconcile / needs reconciling                                                    | 待拍板                                            |
| 临时任务 / 晋升                                       | quick task / promote                                                             |                                                   |
| 垃圾箱                                                | Trash                                                                            |                                                   |
| 归档 / 恢复                                           | archive / restore                                                                |                                                   |
| 备份 / 整库备份 / 恢复                                | backup / full backup / restore                                                   |                                                   |
| 导入 / 导出 / 项目包                                  | import / export / project package                                                | `.aytproj`                                        |
| 数据来源                                              | data source                                                                      |                                                   |
| 总览 / 收件箱                                         | Overview / inbox                                                                 | README："waiting on you" 列表                     |
| 时间线 / 事件                                         | timeline / events                                                                |                                                   |
| 视图（保存的筛选）                                    | saved view                                                                       |                                                   |
| 前置 / 依赖                                           | depends on / dependency                                                          |                                                   |
| Agent 接入 / 全局规则                                 | Agent integration / global rules                                                 | README：Agent integration                         |
| 手机同步 / 配对 / 中继                                | phone sync / pairing / relay                                                     |                                                   |
| 派单 / 交给 Claude / 自动开工                         | Claude run / Hand to Claude / auto-start                                         | 待拍板                                            |
| 系统通知：全部 / 仅严重事件 / 不通知                  | Notifications: All / Critical only / Off                                         |                                                   |
| 完全退出                                              | Quit                                                                             | 托盘                                              |
| ATM 修复（开始菜单）                                  | ATM Repair                                                                       | 见「待拍板」                                      |

## 待拍板

1. **不引入 i18n 依赖**（第 1 节）。推荐自写。
2. **语言选项是三项**（跟随系统 / 简体中文 / English）还是两项。推荐三项：「跟随系统」就是偏好文件里的 `system`，不多费事。
3. **老用户升级时钉住中文**（第 2 节）。推荐采用：英文显示语言的中文用户升级后不会突然变成英文；代价是他们想跟随系统得去设置里改一次。
4. **繁体中文系统**（zh-TW / zh-HK / zh-MO）显示简体中文还是英文。推荐简体中文。
5. **开始菜单「ATM 修复.lnk」**：按安装/更新时的语言建 `ATM 修复` 或 `ATM Repair`，卸载与更新时两个名字都清；提示里引用当前语言的名字，只有用户在两次更新之间换过语言时才可能对不上。另一个选择是统一改成不随语言变的 `ATM Repair`。另外注意：中文名的 `.lnk` 在英文 CI 上经 `WScript.Shell` 读回是空的，测试要用 `Shell.Application`。
6. **术语有争议的几处**：`WAITING_USER`（Waiting on you / Waiting for user）、`VERIFYING`（Verifying / Awaiting acceptance）、对账（Reconcile）、派单（Claude run / Dispatch）、大型事项（Epic）、产品名在句中写 `AyanamiTaskManager` 还是 `Ayanami Task Manager`。
7. **中文状态叫法先统一成一套**：`protocol`（待整理 / 可开始 / 已认领 / 进行中 / 待验收）与 `task-progress.ts`（待规划 / 待开始 / 已领取 / 执行中 / 验收中）选哪套。这会改变部分中文界面现在的用词。
8. **CLI 在英文下转述的服务端错误仍是中文**：它走 Agent HTTP，是 Agent 路径。推荐 3.3.0 接受这个限制（CLI 同时打印错误码），以后需要时再让 CLI 按码映射常见错误。
9. **英文错误提示在通用码上没有中文具体**（第 3 节的代价）。

## 与既有 ADR 的关系

- **ADR-008**：「Renderer 必须通过集中映射显示，不得裸露内部状态」不变，集中映射变成中英两份目录；「中文 UI」改为「中文为基准语言的双语 UI」。
- **ADR-006（紧凑 MCP）**：工具说明、错误信封、`fix` 与字节预算一概不动；本 ADR 新增的 `DomainError.reason` 不进 Agent 信封。
- **ADR-016（原生宿主）**：语言偏好与自启动一样归宿主管，新增的桥方法 `setLanguage` 只接受可信入口文档、参数白名单校验。

## 后果

- 新增 `packages/ui/src/i18n/`、原生 crate `atm-locale`、各原生 crate 的 `src/i18n.rs`；`N\preferences.json` 成为宿主的第一份偏好文件；卸载与数据一样保留它。
- 2.0 形状的界面错误信封多一个可选的 `error.reason`；派单历史多一个可选的 `errorCode`。两者都是只增字段。
- 新功能的每一句界面文字都要同时写中英两条；守卫保证不会只写一边。
- Agent 侧文字、`docs/`、手机端保持中文。README.en.md 里「界面只有简体中文」的说明在 3.3.0 发布时更新。

## 依赖理由

不新增第三方依赖。界面用 WebView2 自带的 `Intl`（`PluralRules`、`DateTimeFormat`、`RelativeTimeFormat`、`NumberFormat`）；原生侧取系统语言只需给已有的 `windows-sys` 打开 `Win32_Globalization` feature。
