<div align="center">
  <img src="./logo.png" width="128" alt="AyanamiTaskManager logo" />
  <h1>绫波任务管理器</h1>
  <p><strong>让 Codex、Claude、Kimi 与每一次开发 Session，共享同一份可信项目事实。</strong></p>
  <p>Local-first tasks, handoffs and shared knowledge for AI agents on Windows.</p>

  <p>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/ayanamislover/AyanamiTaskManager?style=flat-square&label=stable&color=7c5ce7" /></a>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/ayanamislover/AyanamiTaskManager/actions/workflows/ci.yml/badge.svg?branch=main" /></a>
    <img alt="Windows" src="https://img.shields.io/badge/Windows-10%20%2F%2011-2d2838?style=flat-square" />
    <a href="./LICENSE"><img alt="AGPL-3.0-only" src="https://img.shields.io/badge/license-AGPL--3.0--only-7c5ce7?style=flat-square" /></a>
  </p>

  <p>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/releases/latest"><strong>下载最新版</strong></a>
    ·
    <a href="./docs/user-guide.md">用户指南</a>
    ·
    <a href="./docs/agent-integration.md">Agent 接入</a>
    ·
    <a href="./docs/security-model.md">安全模型</a>
    ·
    <a href="./docs/troubleshooting.md">排障</a>
    ·
    <a href="./README.en.md">English</a>
  </p>
</div>

<br />

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/screenshot-project-dark.png" />
    <img src="./docs/assets/screenshot-project-light.png" alt="ATM 项目页：目标、里程碑、健康度、进度，以及任务列表" width="100%" />
  </picture>
  <p><sub>示例数据：结构取自真实项目，字面内容全部重写。用 <code>pnpm exec tsx scripts/render-readme-screenshot.ts</code> 复现。</sub></p>
</div>

---

Agent 写代码不难，难的是**换一次 Session 就忘了项目做到哪了**。上下文被压缩、进程重启、换一个 Agent 接手，项目历史只留在聊天记录里。每次开工都得重新翻一遍，翻完还未必翻对。

ATM 把计划、任务、进度、阻塞、长期记录、证据和交接放进本机的一个数据库。Agent 开工时读一份 brief，就能接着上一个 Session 做下去。它不存整段对话，只留下会影响项目推进的事实。桌面界面、MCP、CLI 和本地 HTTP 读写的是同一个库：你在界面上看到的，就是 Agent 读到的。

> [!NOTE]
> 桌面界面支持简体中文和英文，默认跟随 Windows 显示语言，随时可以在「设置 → 维护与 Windows → 界面语言」里切换。给 Agent 看的内容（工具说明、brief、错误提示）保持中文，Agent 用什么语言都能读；`docs/` 下的文档也是中文。

## 三步用起来

1. 从 [Latest Release](https://github.com/ayanamislover/AyanamiTaskManager/releases/latest) 把 `atm-setup.exe`、`atm-<版本>-win-x64.json`、`atm-<版本>-win-x64.zip` 下载到同一个文件夹，运行 `atm-setup.exe`。安装器从它所在的文件夹读取清单和安装包，只下载 `atm-setup.exe` 会报「没有找到安装包清单」。支持 Windows 10/11 x64；界面用系统自带的 WebView2 渲染，一般已经预装。不想安装就用 `AyanamiTaskManager-*-win-x64-portable.zip`。Apple 芯片的 Mac 见[在 Mac 上安装](./docs/mac-install.md)。
2. 打开 ATM，进入「设置 → Agent 接入」，给要用的客户端点「安装」：Codex、Claude Desktop、Claude Code、Kimi Code。ATM 只合并自己的条目，写入前先备份原配置。装完重启客户端。
3. 对 Agent 说一句：

   > 执行项目前先访问 ATM 工具，并阅读 `%LOCALAPPDATA%\AyanamiTaskManager\ATM_AGENT_GUIDE.md`；受管开发任务的计划、进度、证据和交接均通过 ATM 管理。

之后 Agent 会自己开项目、拆任务、写进度、交接。项目还没登记时自动创建，只有名字、代码或目录拿不准时才问你。

## Agent 怎么用它

一次 Session 的最短路径：

1. `atm_begin` 开工，直接用返回的 brief。
2. 挑一个 READY 的任务，`atm_task_patch(operation: "start")` 领取。
3. 状态真的变了才写 progress；决策、事实、风险和证据写 record。
4. 验证完 `complete`（可以带上证据），收工 `atm_end`。

上下文被压缩或者离开很久，再调一次 `atm_brief` 取回当前状态，不用重扫历史。

「Agent 接入」会把 MCP 注册、规则和四个 Skill（`atm-plan`、`atm-task`、`atm-knowledge`、`atm-review`）写进各客户端自己的位置：

| 客户端         | MCP 注册                                      | 规则与技能                                      |
| -------------- | --------------------------------------------- | ----------------------------------------------- |
| Codex          | `~/.codex/config.toml`                        | `~/.codex/AGENTS.md`、`~/.codex/skills`         |
| Claude Desktop | `%APPDATA%/Claude/claude_desktop_config.json` | `~/.claude/CLAUDE.md`、`~/.claude/skills`       |
| Claude Code    | 由官方 `claude` CLI 注册                      | 与 Claude Desktop 共用                          |
| Kimi Code      | `~/.kimi-code/mcp.json`                       | `~/.kimi-code/AGENTS.md`、`~/.kimi-code/skills` |

其他支持 MCP 的工具，例如 Antigravity、DSH（DeepSeek Harness），可以手动接入：添加一个 stdio MCP 服务，命令写 `%LOCALAPPDATA%\AyanamiTaskManager\current\resources\atm-mcp.exe`，参数写 `--profile core`；要用知识库，再加一个参数为 `--profile memory` 的服务。细节见 [Agent 接入指南](./docs/agent-integration.md)。

### 少走弯路

工具面是照着 Agent 实际怎么犯错改出来的。Agent 不会把文档读完，所以错误本身要能指路：

- **出错就给下一步**：每个错误都带一个 `fix`，多数情况下就是一条可以照抄执行的调用，版本号、漏掉的参数都已经填好。
- **少一次是一次**：还没开工的任务直接 `complete`，会在同一个事务里先补 start；等待中的任务也一样。阻塞中的任务不会替你解除阻塞，被拒时给出一次 `[start, complete]`，照抄一次就完成。
- **没人管的任务不会烂在那里**：会话断了、领取过期的任务出现在 brief 的 `stale` 里，要么接着做，要么用 `takeover_stale` 明确接手；`atm_end` 说完成时还攥着进行中的任务，会被拒绝并告诉你怎么交代。
- **独立复核是一等公民**：一次复核是一个 `REVIEW` 任务加一次 `review_request` 和一次 `review_submit`。规划时给任务带一条「独立复核通过」检查项，复核结论为 `APPROVED` 时它自动勾上，没通过之前这个任务完成不了。ATM 自己就是 Claude 实现、Codex 复核，一轮轮迭代到通过。

| Profile  | 做什么                                         | 工具                                                                                                                                        |
| -------- | ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `core`   | 开工、找任务、拆任务、改状态、进度与记录、交接 | `atm_begin`、`atm_brief`、`atm_task_list`、`atm_task_get`、`atm_task_create`、`atm_task_patch`、`atm_progress_add`、`atm_record`、`atm_end` |
| `memory` | 搜索，以及跨项目共享的知识                     | `atm_search`、`atm_knowledge_search` → `atm_knowledge_get`、`atm_knowledge_save`                                                            |

旧配置里的 `actions` profile 是 core 的别名，照常可用；`atm_delta`、`atm_feedback` 分别并入了 `atm_brief(since_seq)` 与 `atm_record(kind: "ATM_FEEDBACK")`，旧名仍能调用。完整规则见 [Agent 接入指南](./docs/agent-integration.md) 与 [Agent Guide](./ATM_AGENT_GUIDE.md)。

<!-- MCP_TOOL_STATS:BEGIN -->

<!-- prettier-ignore-start -->

### MCP 工具面统计（生成）

> 由 `atm-http` 的工具表生成，逐项含义见 [docs/generated/mcp-tool-contracts.md](docs/generated/mcp-tool-contracts.md)。重新生成：`ATM_DOCS_BLESS=1 cargo test -p atm-http --test docs`。

| 指标 | 当前值 |
| --- | ---: |
| MCP surface | v6 |
| Profile 数 | 3 |
| 发布的工具（去重） | 13 |
| 只收不发布的旧名（`atm_delta`、`atm_feedback`） | 2 |

| Profile | 工具数 | tools 字节 | 预算 | 余量 |
| --- | ---: | ---: | ---: | ---: |
| core | 9 | 16,360 bytes | 16,380 bytes | 20 bytes |
| memory | 4 | 4,709 bytes | 9,728 bytes | 5,019 bytes |
| actions | 1 | 4,518 bytes | 9,728 bytes | 5,210 bytes |

<!-- prettier-ignore-end -->

<!-- MCP_TOOL_STATS:END -->

## 共享知识库

跨项目的规范、接口约定和排障经验放在知识库里，每台机器一份，所有项目、所有 Agent 共用。项目 Record 只放项目自己的事实。

- **不用猜准关键词**：问「怎么连腾讯云服务器」这种整句也能搜到。每个词都命中的结果为空时自动放宽，按命中多少、命中在哪排序，回执带 `relaxed: true`；放宽后还是空的，回执直接给出查目录的那次调用。
- **一眼看全**：`view: "catalog"` 一次列出全部条目的标题、标签和适用范围，库不大时比搜索更直接。
- **不搜也会出现**：开工时 brief 按项目路径和任务里的关键词，附上最多 3 条相关知识，并写明为什么相关。
- **引用不漂**：先读摘要，再读选中的那篇；引用写成不可变的 `id@revisionId`，原文以后再改也不影响。
- **Agent 直接发布**：有可复用的结论时 Agent 自己写进去，不用你逐篇导入；界面里有修订历史、归档和 Markdown 导入导出。

细节见[本地共享知识库](./docs/local-knowledge.md)。

## 桌面端

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/screenshot-overview-dark.png" />
    <img src="./docs/assets/screenshot-overview-light.png" alt="ATM 总览页：跨项目 KPI、等你处理清单、各项目健康度与最近变化" width="100%" />
  </picture>
  <p><sub>总览把所有受管项目的进行中、受阻、等待和在线 Agent 放在一屏。</sub></p>
</div>

- **总览与项目**：健康度、里程碑、目标日期、进度来源；「等你处理」逐条列出等你回复、受阻和待验收的任务。
- **任务**：列表、看板、时间线、层级四种视图，加上长期记录；筛选组合可以存成视图。没人管的进行中任务在对账里一键处置。
- **Agent**：按项目聚合在线与历史 Session，显示每个 Session 的 Git 分支、HEAD 和工作区状态；同一分支上有多个 Session 时提醒。
- **数据安全**：每天自动备份，可以在线恢复、导入导出；数据库读不出时进入恢复页，列出可用的整库备份。永久删除项目只能由你在界面上强确认。
- **常驻**：关窗收进托盘，服务和 Agent 接入照常运行；可以开机后台启动。安装版还登记一个保活计划任务，ATM 意外退出后约 5 分钟内自动拉起。
- **手机同步（可选，默认关闭）**：在手机上看任务、发任务，勾「交给 Claude」就自动领取开工。ATM 不内置任何服务器，需要你自建 [atm-relay](./apps/relay/README.md)，内容端到端加密。见[手机端部署](./docs/mobile-deploy.md)与[手机同步说明](./docs/mobile-sync.md)。

操作细节见[用户指南](./docs/user-guide.md)，遇到问题看[排障指南](./docs/troubleshooting.md)，便携版的差异见[便携版说明](./docs/portable-usage.md)。

## 一个进程，不到 17 MiB

核心用 Rust 写成，窗口、托盘、本地服务、MCP 和 CLI 都在一个 `AyanamiTaskManager.exe` 进程里，不带 Node，也不带 Electron。下面每一条都是发布门禁，超线就不出包（3.2.1 实测）：

| 项目                    | 门禁线           | 实测     |
| ----------------------- | ---------------- | -------- |
| 装好后的程序目录        | ≤ 20 MiB         | 16.8 MiB |
| 更新包                  | ≤ 10 MiB         | 8.4 MiB  |
| 后台空闲内存（Private） | ≤ 40 MiB         | 7.8 MiB  |
| Agent 调用之后          | ≤ 60 MiB         | 9.2 MiB  |
| 冷启动到后台可用        | ≤ 500 ms         | 144 ms   |
| 冷启动到窗口出现        | ≤ 1200 ms        | 525 ms   |
| 反复关开窗口            | 不上涨超过 5 MiB | +0.8 MiB |

内存是 Windows 的 Private 字节，取 5 轮中位数。每个版本的实测值在它的 Release 附带的 test-report 里。

## 安全边界

- **只在本机**：服务只监听 loopback，不需要任何云端账号。
- **令牌不落进配置**：每次启动生成新的 Bearer token，写进只给当前 Windows 用户用的发现文件；Agent 配置连的是 stdio bridge，它每次请求都重新读发现文件，所以配置里既没有端口也没有 token。
- **Agent 替不了你**：Agent 持有的凭证做不了只属于用户的操作（授权、改设置、永久删除）。调用了会得到 403，什么都不变。
- **手机同步不信任中继**：内容在本机加密后才发出去，中继只看得到键名、大小和时间；中继 token 和空间密钥经 Windows DPAPI 加密保存。

完整的威胁模型和非目标见[本地安全模型](./docs/security-model.md)。

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/architecture-dark.svg" />
    <img src="./docs/assets/architecture-light.svg" alt="AI Agents 经 MCP 连接本地动态 bridge，与桌面 UI（WebView2）、CLI 共用同一套应用服务，写入本地 SQLite" width="100%" />
  </picture>
</div>

> [!IMPORTANT]
> 不要把 `%LOCALAPPDATA%\AyanamiTaskManager3\runtime\daemon.json`、Bearer token、`data\atm.sqlite` 或 `backups\` 提交到仓库，也不要贴进对话或 ATM Record。

## 每个版本怎么验证

候选先算指纹：gitHead、工作区状态、源码与 lockfile 的哈希、各阶段输入的哈希。然后逐层验证，每层记下产物的 SHA-256：

**SOURCE_DONE → CI_VERIFIED → PACKAGED_VERIFIED → INSTALLED_VERIFIED**

任何一层的哈希对不上，流水线就停在那一层。源码测试、打包后运行、在干净环境里安装 / 升级 / 卸载 / 掉电恢复，是不同的证据，不能互相顶替。测试数量和实测值由当轮报告生成，旧版本的绿灯不会贴到新候选上。规则见[发布检查表](./docs/release-checklist.md)。

## 用 ATM 开发 ATM

这个项目自己的规划、拆分、交接和验收都由 ATM 管理。我们每天验证的不是「能不能记下一条任务」，而是**换一个 Session 之后，能不能准确地接着做**。

截至 2026-12-08，本机库里的真实计数：

| 指标          | ATM 自身开发                  | 本机全部 33 个受管项目 |
| ------------- | ----------------------------- | ---------------------- |
| 工作项        | 1,229（1,061 完成 / 33 取消） | 4,648（4,003 完成）    |
| Agent Session | 693，来自 348 个 Agent 身份   | 2,635                  |
| 进度更新      | 1,819                         | 6,050                  |
| 长期记录      | 779                           | 3,426                  |
| 事件          | 11,464                        | 40,114                 |
| 独立复核结论  | —                             | 105                    |
| 时间跨度      | 4 个月（8/7 – 12/8）          | —                      |

值得看的不是总量，而是节奏：693 次开工分布在 348 个 Agent 身份上，平均每个 Session 只对应不到两个工作项。单次会话很短、换手极频繁，这是 Agent 开发的常态。撑住这个节奏的不是更长的上下文，而是每次开工都拿得到一份可信的 brief。

## 升级

- **数据在哪**：数据在 `%LOCALAPPDATA%\AyanamiTaskManager3`，项目、共享知识和设置都在 `data\atm.sqlite` 一个库里。`%LOCALAPPDATA%\AyanamiTaskManager` 放 ATM 同步给 Agent 的 Guide、文档与 Skills，以及 2.x 留下的旧数据（只读不写）。
- **怎么装**：和首次安装一样，把 `atm-setup.exe`、`atm-<版本>-win-x64.json`、`atm-<版本>-win-x64.zip` 下载到同一个文件夹，运行 `atm-setup.exe`。应用内的「立即更新」不联网，只读本机数据目录下的 `updates\`。
- **3.x 之间**：数据原样沿用；升级失败会自动回到原来的版本。
- **从 2.x**：先装 [v3.5.0](https://github.com/ayanamislover/AyanamiTaskManager/releases/tag/v3.5.0) 并打开一次，让它把数据转换好，再装最新版。之后的版本不再转换 2.x 的数据，遇到时会停下说明，旧数据不动。
- **从 1.x**：先装 [v2.0.0](https://github.com/ayanamislover/AyanamiTaskManager/releases/tag/v2.0.0)，再按上一条做。
- **Agent 配置不用改**：新版把 `atm-mcp.exe` 放在原来的位置，启动时也会修正指向旧版本的条目。升级后重启客户端即可。

步骤见[排障指南](./docs/troubleshooting.md#只有-2x-的数据)。

## 本地开发

需要 Node.js `>=22.13.0`、pnpm `11.16.0` 和 Rust 工具链。Rust 版本钉在 `apps/desktop/native/rust-toolchain.toml`，第一次在该目录构建时 rustup 会自动安装。

```powershell
git clone https://github.com/ayanamislover/AyanamiTaskManager.git
Set-Location AyanamiTaskManager
corepack enable
pnpm install --frozen-lockfile
pnpm dev
```

`pnpm dev` 先构建 debug 版的原生宿主，再用 Vite 持续构建界面，由宿主直接加载。开发时的数据根放在 `output/` 下，和本机正在用的 ATM 分开：Agent 文档与 Skills 所在的 `ATM_DATA_DIR` 是 `output/dev-data`，3.x 数据根 `ATM3_DATA_DIR` 是 `output/dev-data3`，启动前设置这两个变量可以换目录。`pnpm test:e2e` 用的 Vite 开发服务器固定在 `http://127.0.0.1:9999`。

提交前要过的门禁：

```powershell
pnpm format:check
pnpm lint
pnpm typecheck
pnpm test
pnpm build
pnpm test:e2e
```

Rust 一侧在 `apps/desktop/native` 下跑 `cargo fmt --check`、`cargo clippy --workspace --all-targets` 与 `cargo test --workspace`。发布链在这些之上还会打包，跑 packaged / distribution smoke、安装演练、掉电演练和预算测量，最后落一份四层证据包。

README 里的图和截图都由脚本生成：

```powershell
pnpm exec tsx scripts/render-architecture-diagram.ts
pnpm exec tsx scripts/render-readme-screenshot.ts
```

## 参与贡献

欢迎提交问题、文档改进和经过验证的修复。开始前请读[贡献指南](./CONTRIBUTING.md)和[行为准则](./CODE_OF_CONDUCT.md)。安全问题请不要公开提 Issue，按[安全策略](./SECURITY.md)私下报告。

## 开源许可

AyanamiTaskManager 以 [GNU Affero General Public License v3.0 only](./LICENSE) 发布。logo 与视觉资产的来源见[视觉资产来源](./docs/asset-provenance.md)；第三方依赖遵循各自的许可证。

<div align="center">
  <sub>Local-first · Agent-native · Built with care by Ayanami, Codex, Claude and Kimi.</sub>
</div>
