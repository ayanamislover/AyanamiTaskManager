<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/hero-zh-dark.webp" />
    <img src="./.github/readme/hero-zh-light.webp" alt="绫波任务管理器：换一个 Session，也能接着做。Codex 昨晚做到 60%，ATM 记着进度、下一步和证据，Claude Code 今早接着做" width="100%" />
  </picture>
</div>

<br />

<div align="center">
  <p>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/ayanamislover/AyanamiTaskManager?style=flat-square&label=stable&color=a855f7" /></a>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/ayanamislover/AyanamiTaskManager/ci.yml?branch=main&style=flat-square&label=CI&color=8cc9a4" /></a>
    <img alt="Windows 10 / 11" src="https://img.shields.io/badge/Windows-10%20%2F%2011-c084fc?style=flat-square" />
    <img alt="macOS 13+" src="https://img.shields.io/badge/macOS-13%2B-c084fc?style=flat-square" />
    <a href="./LICENSE"><img alt="AGPL-3.0-only" src="https://img.shields.io/badge/license-AGPL--3.0--only-f472b6?style=flat-square" /></a>
  </p>
  <p>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/releases/latest"><strong>下载最新版</strong></a>
    ·
    <a href="./docs/user-guide.md">用户指南</a>
    ·
    <a href="./docs/agent-integration.md">Agent 接入</a>
    ·
    <a href="./docs/troubleshooting.md">排障</a>
    ·
    <a href="./README.en.md">English</a>
  </p>
</div>

Agent 写代码不难，难的是**换一次 Session 就忘了项目做到哪了**。

绫波任务管理器（ATM）把计划、进度、阻塞、决策和交接记在你自己电脑上的一个数据库里。Codex、Claude、Kimi、Grok 开工时读一份简报，就能接着上一个 Session 做下去；你在窗口里看到的，就是它们读到的。

## 三步用起来

1. **装上 ATM**
   - **Windows 10 / 11**：从[最新版本](https://github.com/ayanamislover/AyanamiTaskManager/releases/latest)把 `atm-setup.exe`、`atm-<版本>-win-x64.json`、`atm-<版本>-win-x64.zip` 下载到**同一个文件夹**，运行 `atm-setup.exe`。不想安装，就只下 `AyanamiTaskManager-<版本>-win-x64-portable.zip`，解压后运行 `AyanamiTaskManager.exe`。
   - **Mac（Apple 芯片）**：在「终端」里运行

     ```bash
     curl -fsSL https://github.com/ayanamislover/AyanamiTaskManager/releases/latest/download/install-mac.sh | bash
     ```

2. **接上你的 Agent**：点托盘里的 ATM 图标打开窗口（Mac 上会自动打开），在「设置 → Agent 接入」给要用的客户端点「安装」，再重启那个客户端。ATM 只写自己的条目，改文件之前先备份。
3. **照常派活**：之后 Agent 会自己开项目、拆任务、写进度、交接，不用你教，也不用你批准。窗口可以关掉；ATM 没在运行时，Agent 一调用就会唤醒它。

## 它能做什么

<img align="left" width="56" src="./.github/readme/icon-resume.svg" alt="" /><strong>接着做，不用重讲</strong><br />开工的简报写明做到哪、下一步是什么、谁在等谁。上下文压缩、进程重启、换一个 Agent，都从同一处接上。<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-fix.svg" alt="" /><strong>出错就给下一步</strong><br />Agent 不会把文档读完。所以每个错误都带一个 <code>fix</code>：要么是能直接跑的调用，要么说清该等、该读，还是该来问你。<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-review.svg" alt="" /><strong>一个写，另一个查</strong><br />建任务时带一条「独立复核通过」，由另一个 Agent 领去审，审过自动勾上；还没勾上就想完成，会被拒绝。ATM 自己就是 Claude 写、Codex 查。<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-knowledge.svg" alt="" /><strong>踩过的坑只踩一次</strong><br />跨项目的规范、接口约定、排障经验放进共享知识库。整句提问也搜得到，开工时还会自动附上相关的几条。<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-vault.svg" alt="" /><strong>密钥不用贴进对话</strong><br />密钥加密存在本机，Agent 用 <code>atm secret run</code> 带着它跑命令，每次取用都有记录。（仅 Windows）<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-devices.svg" alt="" /><strong>两台电脑接力</strong><br />Mac 和 Windows 在同一个网络里直接相连。把任务交给另一台，没推送的代码也跟着过去。<br clear="left" />

## 一眼看清项目

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/project-zh-dark.webp" />
    <img src="./.github/readme/project-zh-light.webp" alt="项目页：目标、里程碑、健康度、进度，以及任务列表" width="100%" />
  </picture>
</div>

<br />

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/overview-zh-dark.webp" />
    <img src="./.github/readme/overview-zh-light.webp" alt="总览页：等你处理的任务、项目提醒和最近变化" width="49%" />
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/board-zh-dark.webp" />
    <img src="./.github/readme/board-zh-light.webp" alt="看板：任务按状态分列" width="49%" />
  </picture>
  <p><sub>等你回复、受阻、待验收的都排在总览上，直接写回复，Agent 下次开工就能看到。图中是示例数据。</sub></p>
</div>

## 小，而且快

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/numbers-zh-dark.webp" />
    <img src="./.github/readme/numbers-zh-light.webp" alt="装好之后 19.1 MiB，后台空闲内存 11.5 MiB，冷启动到可用 127 ms，一个进程" width="100%" />
  </picture>
</div>

<br />

<details>
<summary>每个版本发布前都量的几项</summary>

<br />

下面是 4.0.1 在空闲机器上的实测。每个版本自己的数字在它的 Release 附带的 test-report 里。

| 项目                 |       上限 |     实测 |
| -------------------- | ---------: | -------: |
| 装好后的程序目录     |   ≤ 20 MiB | 19.1 MiB |
| 更新包               |   ≤ 10 MiB |  9.2 MiB |
| 后台空闲内存         |   ≤ 40 MiB | 11.5 MiB |
| Agent 调用之后       |   ≤ 60 MiB | 12.2 MiB |
| 冷启动到后台可用     |   ≤ 500 ms |   127 ms |
| 冷启动到窗口出现     |  ≤ 1200 ms |   772 ms |
| 关窗后               | ≤ 61.5 MiB | 22.3 MiB |
| 反复开关窗口后的增长 |    ≤ 5 MiB | +1.0 MiB |

内存是 Windows 的 Private 字节，静置后每 2 秒采一次，取 5 次的中位数；冷启动取 5 轮的中位数。打开窗口时，界面由系统自带的 WebView2 渲染，会多出它的几个进程和约 350 MiB 内存；关掉窗口，它们就全部退出。

</details>

## 数据只在你手里

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/flow-zh-dark.webp" />
    <img src="./.github/readme/flow-zh-light.webp" alt="Agent 经 MCP 连到 atm-mcp，再经本机回环到 ATM；ATM 把任务、记录和知识库写进一个 SQLite 数据库，并可经局域网与另一台电脑相连" width="100%" />
  </picture>
</div>

<br />

- **不需要账号，不需要云**：数据在你电脑上的一个 SQLite 文件里，每天自动备份。给 Agent 用的服务只监听本机；只有你开了两台电脑直连，才会多开一个只收发密文的局域网端口。
- **令牌不进配置文件**：每次启动换一个新的，Agent 的配置里既没有端口也没有令牌。
- **Agent 替不了你**：开同步、改设置、永久删除这类决定只能由你在窗口里做，Agent 调用了会被拒绝。
- **同步先加密再发**：两台电脑之间、手机同步（可选，默认关闭）都是端到端加密。Agent 读到的简报和记录会进入它自己的模型上下文，和它读你的代码一样。

完整的威胁模型见[本地安全模型](./docs/security-model.md)。

> [!IMPORTANT]
> 数据目录在 Windows 上是 `%LOCALAPPDATA%\AyanamiTaskManager3`，在 Mac 上是 `~/Library/Application Support/AyanamiTaskManager3`。不要把里面的 `runtime/daemon.json`、`data/atm.sqlite`、`backups/` 提交到仓库或贴进对话。

## 用 ATM 开发 ATM

这个项目自己的计划、交接和验收全在 ATM 里。截至 2027-01-01，维护者这台电脑上的真实计数：

|               | ATM 自己 | 全部 44 个项目 |
| ------------- | -------: | -------------: |
| 任务          |    1,398 |          5,759 |
| 已完成        |    1,190 |          5,021 |
| Agent Session |      750 |          3,037 |
| 进度更新      |    2,190 |          7,574 |
| 长期记录      |      829 |          3,665 |

平均一个 Session 做不到两个任务，换手极其频繁。撑住这个节奏的不是更长的上下文，而是每次开工都拿得到一份可信的简报。

## 更多细节

<details>
<summary><strong>Agent 的一次 Session</strong></summary>

<br />

```text
atm_begin(cwd)                               读简报：做到哪、下一步、谁在等谁
atm_task_patch(task_key, "start")            领取一个任务
atm_progress_add(summary)                    状态真的变了才写
atm_record(kind, title, summary)             决策、约束、风险、经验
atm_task_patch(task_key, "complete", 证据)   验证完再完成
atm_end(summary)                             交接给下一个 Session
```

上下文被压缩或者离开很久，调一次 `atm_brief` 取回当前状态，不用重扫历史。没人在做的进行中任务会出现在简报的 `stale` 里：接着做；还挂着别人过期领取的，明确接手。

| Profile  | 做什么                                         | 工具                                                                                                                                        |
| -------- | ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `core`   | 开工、找任务、拆任务、改状态、进度与记录、交接 | `atm_begin`、`atm_brief`、`atm_task_list`、`atm_task_get`、`atm_task_create`、`atm_task_patch`、`atm_progress_add`、`atm_record`、`atm_end` |
| `memory` | 搜索，以及跨项目共享的知识                     | `atm_search`、`atm_knowledge_search` → `atm_knowledge_get`、`atm_knowledge_save`                                                            |

`actions` 是旧配置用的 core 别名，新接入用不到。完整规则见 [Agent 接入指南](./docs/agent-integration.md)、[Agent Guide](./ATM_AGENT_GUIDE.md) 与[共享知识库](./docs/local-knowledge.md)。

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

</details>

<details>
<summary><strong>各客户端的配置写在哪里</strong></summary>

<br />

「Agent 接入」会把 MCP 注册、规则和四个 Skill（`atm-plan`、`atm-task`、`atm-knowledge`、`atm-review`）写进各客户端自己的位置：

| 客户端         | MCP 注册                                 | 规则与技能                                      |
| -------------- | ---------------------------------------- | ----------------------------------------------- |
| Codex          | `~/.codex/config.toml`                   | `~/.codex/AGENTS.md`、`~/.codex/skills`         |
| Claude Desktop | `claude_desktop_config.json`（位置见下） | `~/.claude/CLAUDE.md`、`~/.claude/skills`       |
| Claude Code    | 由官方 `claude` CLI 注册                 | 与 Claude Desktop 共用                          |
| Kimi Code      | `~/.kimi-code/mcp.json`                  | `~/.kimi-code/AGENTS.md`、`~/.kimi-code/skills` |
| Grok Build     | `~/.grok/config.toml`                    | `~/.grok/AGENTS.md`、`~/.grok/skills`           |

Claude Desktop 的配置在 Windows 上是 `%APPDATA%\Claude`（应用商店版在 `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude`），在 Mac 上是 `~/Library/Application Support/Claude`。

其他支持 MCP 的工具：在「设置 → Agent 接入」点「生成通用配置」，贴进它的 MCP 配置。里面已经是这台电脑上 `atm-mcp` 的完整路径；参数是 `"--profile", "core"` 两项，要用知识库再加一个 `"--profile", "memory"` 的服务。

</details>

<details>
<summary><strong>两台电脑、手机和 Mac</strong></summary>

<br />

- **Mac 和 Windows**：在 Mac 的「设置 → 多台电脑」点「让另一台电脑连到这台」，在 Windows 的同一页填 Mac 上显示的地址和码。两台要在同一个网络里，装同一版，见[多台电脑同步设置](./docs/multi-device-setup.md)。
- **两台 Windows**：经你自己部署的中继同步，不必在同一个网络。Mac 还不能用中继。
- **Mac**：需要 macOS 13 及以上，安装、更新与卸载见[在 Mac 上安装](./docs/mac-install.md)。
- **手机（可选，默认关闭，电脑需为 Windows）**：在手机上看任务、发任务。ATM 不内置任何服务器，需要自己部署 [atm-relay](./apps/relay/README.md)，步骤见[手机端部署](./docs/mobile-deploy.md)。

</details>

<details>
<summary><strong>升级</strong></summary>

<br />

- **Windows**：和首次安装一样，三个文件放进同一个文件夹，运行 `atm-setup.exe`。**Mac**：重新运行那条安装命令。升级后重启 Agent 客户端。
- 从 3.x 起数据原样沿用，升级失败会自动回到原来的版本；数据库结构已经改过的，按[备份与恢复](./docs/backup-recovery.md)手动退回。更早版本的数据不读取，也不改动。
- 界面支持简体中文和英文，默认跟随系统，可以在设置里改。

</details>

<details>
<summary><strong>本地开发</strong></summary>

<br />

需要 Windows、Node.js `>=22.13.0`、pnpm `11.16.0` 和 Rust 工具链（版本钉在 `apps/desktop/native/rust-toolchain.toml`，首次构建时 rustup 会自动安装）。

```powershell
git clone https://github.com/ayanamislover/AyanamiTaskManager.git
Set-Location AyanamiTaskManager
corepack enable
pnpm install --frozen-lockfile
pnpm dev
```

`pnpm dev` 构建 debug 版的原生宿主，并用 Vite 持续构建界面。开发时的数据放在 `output/` 下，和你平时用的 ATM 分开。

提交前要过 `pnpm format:check`、`pnpm lint`、`pnpm typecheck`、`pnpm test`、`pnpm build`、`pnpm test:e2e`；Rust 一侧在 `apps/desktop/native` 下跑 `cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings` 与 `cargo test --workspace`。

这份 README 里的图都由脚本生成：

```powershell
pnpm exec tsx scripts/render-readme-art.ts
pnpm exec tsx scripts/render-readme-screenshot.ts
```

</details>

<details>
<summary><strong>每个版本怎么验证</strong></summary>

<br />

候选先算指纹，再逐层验证，每层记下产物的 SHA-256，哈希对不上就停在那一层：

**SOURCE_DONE → CI_VERIFIED → PACKAGED_VERIFIED → INSTALLED_VERIFIED**

源码测试、打包后运行、在干净环境里安装 / 升级 / 卸载 / 掉电恢复，是不同的证据，不能互相顶替。规则见[发布检查表](./docs/release-checklist.md)。

</details>

## 参与贡献

欢迎提交问题、文档改进和经过验证的修复。开始前请读[贡献指南](./CONTRIBUTING.md)和[行为准则](./CODE_OF_CONDUCT.md)；安全问题请按[安全策略](./SECURITY.md)私下报告。

以 [AGPL-3.0-only](./LICENSE) 发布，视觉资产的来源见[视觉资产来源](./docs/asset-provenance.md)。

<div align="center">
  <br />
  <img src="./logo.png" width="72" alt="" />
  <p><sub>Built with care by Ayanami, Codex, Claude and Kimi.</sub></p>
</div>
