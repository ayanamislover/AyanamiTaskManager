<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/hero-en-dark.webp" />
    <img src="./.github/readme/hero-en-light.webp" alt="Ayanami Task Manager. New session, same project: Codex got to 60% last night, ATM remembers the progress, next step and evidence, and Claude Code carries on this morning" width="100%" />
  </picture>
</div>

<br />

<div align="center">
  <p>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/ayanamislover/AyanamiTaskManager?style=flat-square&label=stable&color=a855f7" /></a>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/ayanamislover/AyanamiTaskManager/ci.yml?branch=main&style=flat-square&label=CI&color=8cc9a4" /></a>
    <img alt="Windows 10 / 11" src="https://img.shields.io/badge/Windows-10%20%2F%2011-c084fc?style=flat-square" />
    <img alt="macOS 13+" src="https://img.shields.io/badge/macOS-13%2B-c084fc?style=flat-square" />
    <a href="./LICENSE"><img alt="AGPL-3.0-only" src="https://img.shields.io/badge/license-AGPL--3.0--only-f472b6?style=flat-square" /></a>
  </p>
  <p>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/releases/latest"><strong>Download</strong></a>
    ·
    <a href="./docs/user-guide.md">User guide</a>
    ·
    <a href="./docs/agent-integration.md">Agent integration</a>
    ·
    <a href="./docs/troubleshooting.md">Troubleshooting</a>
    ·
    <a href="./README.md">简体中文</a>
  </p>
  <p><sub>The app speaks English; the guides linked here are in Chinese.</sub></p>
</div>

Getting an agent to write code is easy. The hard part is that **every new session forgets where the project was**.

Ayanami Task Manager (ATM) keeps plans, progress, blockers, decisions and handoffs in one database on your own computer. Codex, Claude, Kimi and Grok read a short brief when they start and carry on from the last session. What you see in the window is what they read.

## Get started

1. **Install ATM**
   - **Windows 10 / 11**: from the [latest release](https://github.com/ayanamislover/AyanamiTaskManager/releases/latest), download `atm-setup.exe`, `atm-<version>-win-x64.json` and `atm-<version>-win-x64.zip` into **one folder** and run `atm-setup.exe`. Prefer not to install? Download only `AyanamiTaskManager-<version>-win-x64-portable.zip`, unpack it and run `AyanamiTaskManager.exe`.
   - **Mac (Apple silicon)**: run this in Terminal

     ```bash
     curl -fsSL https://github.com/ayanamislover/AyanamiTaskManager/releases/latest/download/install-mac.sh | bash
     ```

2. **Connect your agents**: click the ATM icon in the system tray to open the window (on a Mac it opens by itself). In **Settings → Agent integration**, click **Install** for each client you use, then restart that client. ATM writes only its own entries and backs up files before changing them.
3. **Work as usual**: your agents now open projects, split work, report progress and hand off on their own, with no approval from you. You can close the window; if ATM isn't running, an agent's first call wakes it.

## What it does

<img align="left" width="56" src="./.github/readme/icon-resume.svg" alt="" /><strong>Carry on without a recap</strong><br />The brief says what's done, what's next and who is waiting for whom. After a context compaction, a restart or a change of agent, work resumes from the same place.<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-fix.svg" alt="" /><strong>Errors that say what to do next</strong><br />Agents don't read the manual. Every error carries a <code>fix</code>: a call to run as is, or whether to wait, read first or ask you.<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-review.svg" alt="" /><strong>One writes, another checks</strong><br />Create a task with an “independent review passed” item and another agent picks up the review. Passing ticks the item; until it's ticked, completing the task is refused. ATM itself is written by Claude and checked by Codex.<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-knowledge.svg" alt="" /><strong>Learn a lesson once</strong><br />Conventions, interface contracts and fixes that apply across projects go into a shared knowledge base. Agents can ask in whole sentences, and related entries come with the brief.<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-vault.svg" alt="" /><strong>Secrets stay out of the chat</strong><br />Secrets are encrypted on your computer. Agents run commands with them through <code>atm secret run</code>, and every use is logged. (Windows only)<br clear="left" />

<img align="left" width="56" src="./.github/readme/icon-devices.svg" alt="" /><strong>Hand off between two computers</strong><br />Connect a Mac and a Windows PC directly over your network. Hand a task to the other one and unpushed code goes with it.<br clear="left" />

## The whole project at a glance

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/project-en-dark.webp" />
    <img src="./.github/readme/project-en-light.webp" alt="The project page: goal, milestone, health, progress and the task list" width="100%" />
  </picture>
</div>

<br />

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/overview-en-dark.webp" />
    <img src="./.github/readme/overview-en-light.webp" alt="The overview: tasks waiting for you, project reminders and recent changes" width="49%" />
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/board-en-dark.webp" />
    <img src="./.github/readme/board-en-light.webp" alt="The board: tasks in columns by status" width="49%" />
  </picture>
  <p><sub>Anything that needs your reply, is blocked or waits for acceptance is on the overview. Reply right there, and the agent sees it next time it starts. Sample data shown.</sub></p>
</div>

## Small and quick

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/numbers-en-dark.webp" />
    <img src="./.github/readme/numbers-en-light.webp" alt="16.8 MiB installed, 7.8 MiB idle memory, 144 ms cold start to ready, one process" width="100%" />
  </picture>
</div>

<br />

<details>
<summary>The limits every release has to meet</summary>

<br />

A build over the limit doesn't ship. These were measured on 4.1.0; each release's own numbers are in the test report attached to it.

| Measure                      |     Limit | Measured |
| ---------------------------- | --------: | -------: |
| Installed program folder     |  ≤ 20 MiB | 16.8 MiB |
| Update package               |  ≤ 10 MiB |  8.4 MiB |
| Idle in the background       |  ≤ 40 MiB |  7.8 MiB |
| After agent calls            |  ≤ 60 MiB |  9.2 MiB |
| Cold start to service ready  |  ≤ 500 ms |   144 ms |
| Cold start to window shown   | ≤ 1200 ms |   525 ms |
| After closing the window     |  ≤ 62 MiB |   22 MiB |
| Growth over repeated opening |   ≤ 5 MiB | +0.8 MiB |

Memory is Windows Private Bytes, the median of five samples taken two seconds apart after settling; cold start is the median of five runs. While the window is open, the system's WebView2 renders it, which adds a few processes and about 340 MiB of memory. They all exit when you close it.

</details>

## Your data stays with you

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/flow-en-dark.webp" />
    <img src="./.github/readme/flow-en-light.webp" alt="Agents reach atm-mcp over MCP, which forwards to ATM over loopback. ATM writes tasks, records and knowledge to one SQLite database and can connect to your other computer over the LAN" width="100%" />
  </picture>
</div>

<br />

- **No account, no cloud**: your data is one SQLite file on your computer, backed up daily. The service agents use listens on this computer only; a LAN port, which carries only encrypted data, opens only if you connect two computers.
- **No tokens in config files**: a new token is made at every start, and agents' configs hold neither a port nor a token.
- **Agents can't act as you**: turning on sync, changing settings and deleting for good are yours to do in the window. An agent that tries is refused.
- **Encrypted before it syncs**: sync between two computers, and phone sync (optional, off by default), are end-to-end encrypted. What an agent reads from ATM goes into its model's context, just like the code it reads.

The full threat model is in the [security model](./docs/security-model.md).

> [!IMPORTANT]
> Your data is in `%LOCALAPPDATA%\AyanamiTaskManager3` on Windows and `~/Library/Application Support/AyanamiTaskManager3` on a Mac. Don't commit or paste `runtime/daemon.json`, `data/atm.sqlite` or `backups/` from there.

## Built with itself

ATM's own planning, handoffs and acceptance all run through ATM. Real counts from the maintainer's computer, as of 2027-01-01:

|                    | ATM itself | All 44 projects |
| ------------------ | ---------: | --------------: |
| Tasks              |      1,398 |           5,759 |
| Completed          |      1,190 |           5,021 |
| Agent sessions     |        750 |           3,037 |
| Progress updates   |      2,190 |           7,574 |
| Long-lived records |        829 |           3,665 |

That's fewer than two tasks per session, with hands changing constantly. What keeps it on track isn't a longer context window but a brief you can trust every time work starts.

## More

<details>
<summary><strong>One agent session</strong></summary>

<br />

```text
atm_begin(cwd)                                   read the brief: done, next, who waits
atm_task_patch(task_key, "start")                claim a task
atm_progress_add(summary)                        only when something changed
atm_record(kind, title, summary)                 decisions, constraints, risks, lessons
atm_task_patch(task_key, "complete", evidence)   once it's verified
atm_end(summary)                                 hand off to the next session
```

After a context compaction or a long break, one `atm_brief` call brings back the current state. In-progress work that nobody is doing any more shows up under `stale`: carry on with it, or take it over explicitly if another session's expired claim is still on it.

| Profile  | What it covers                                             | Tools                                                                                                                                       |
| -------- | ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `core`   | start, find and split work, change state, record, hand off | `atm_begin`, `atm_brief`, `atm_task_list`, `atm_task_get`, `atm_task_create`, `atm_task_patch`, `atm_progress_add`, `atm_record`, `atm_end` |
| `memory` | search and cross-project knowledge                         | `atm_search`, `atm_knowledge_search` → `atm_knowledge_get`, `atm_knowledge_save`                                                            |

Every tool, parameter and receipt is in the generated [tool contracts](./docs/generated/mcp-tool-contracts.md).

</details>

<details>
<summary><strong>Where each client's configuration goes</strong></summary>

<br />

Agent integration writes the MCP registration, rules and four skills (`atm-plan`, `atm-task`, `atm-knowledge`, `atm-review`) to each client's own location:

| Client         | MCP registration                             | Rules and skills                                |
| -------------- | -------------------------------------------- | ----------------------------------------------- |
| Codex          | `~/.codex/config.toml`                       | `~/.codex/AGENTS.md`, `~/.codex/skills`         |
| Claude Desktop | `claude_desktop_config.json` (see below)     | `~/.claude/CLAUDE.md`, `~/.claude/skills`       |
| Claude Code    | registered through the official `claude` CLI | shared with Claude Desktop                      |
| Kimi Code      | `~/.kimi-code/mcp.json`                      | `~/.kimi-code/AGENTS.md`, `~/.kimi-code/skills` |
| Grok Build     | `~/.grok/config.toml`                        | `~/.grok/AGENTS.md`, `~/.grok/skills`           |

Claude Desktop keeps its config in `%APPDATA%\Claude` on Windows (`%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude` for the Store version) and in `~/Library/Application Support/Claude` on a Mac.

For any other MCP-capable tool, click **Generate generic config** in **Settings → Agent integration** and paste the result into its MCP config. It already has the full path to `atm-mcp` on this computer. The arguments are two separate items, `"--profile", "core"`; add a second server with `"--profile", "memory"` for the knowledge base.

</details>

<details>
<summary><strong>Two computers, phone and Mac</strong></summary>

<br />

- **A Mac and a Windows PC**: on the Mac, open **Settings → Multiple computers** and click **Let another computer connect**. On the Windows PC, open the same page and enter the address and code shown on the Mac. Both must be on the same network and run the same version. See [syncing computers](./docs/multi-device-setup.md).
- **Two Windows PCs**: they sync through a relay you host yourself, on any network. A Mac can't use a relay yet.
- **Mac**: needs macOS 13 or later. Installing, updating and removing are covered in [install on a Mac](./docs/mac-install.md).
- **Phone (optional, off by default, with a Windows PC)**: view and send tasks from your phone. ATM ships no server; you host your own [atm-relay](./apps/relay/README.md). Steps are in [phone setup](./docs/mobile-deploy.md).

</details>

<details>
<summary><strong>Upgrading</strong></summary>

<br />

- **Windows**: same as a first install, with the three files in one folder. **Mac**: run the install command again. Restart your agent clients afterwards.
- From 3.x on, your data carries over as is, and a failed upgrade rolls back to the previous version. If the database had already been migrated, go back by hand as described in [backup and recovery](./docs/backup-recovery.md). Data from earlier versions is neither read nor changed.
- The app is available in Simplified Chinese and English. It follows your system language by default; you can change it in Settings.

</details>

<details>
<summary><strong>Development</strong></summary>

<br />

You need Windows, Node.js `>=22.13.0`, pnpm `11.16.0` and a Rust toolchain (pinned in `apps/desktop/native/rust-toolchain.toml`; rustup installs it on the first build).

```powershell
git clone https://github.com/ayanamislover/AyanamiTaskManager.git
Set-Location AyanamiTaskManager
corepack enable
pnpm install --frozen-lockfile
pnpm dev
```

`pnpm dev` builds the debug native host and keeps rebuilding the UI with Vite. Development data lives under `output/`, apart from the ATM you use day to day.

Before a commit: `pnpm format:check`, `pnpm lint`, `pnpm typecheck`, `pnpm test`, `pnpm build`, `pnpm test:e2e`; on the Rust side, in `apps/desktop/native`, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.

</details>

<details>
<summary><strong>How each release is verified</strong></summary>

<br />

A candidate is fingerprinted, then climbs one layer at a time. Each layer records the SHA-256 of what it produced, and a mismatch stops it there:

**SOURCE_DONE → CI_VERIFIED → PACKAGED_VERIFIED → INSTALLED_VERIFIED**

Source tests, running the packaged build, and installing, upgrading, uninstalling and surviving power loss on a clean environment are different kinds of evidence and never stand in for each other.

</details>

## Contributing

Issues, documentation improvements and verified fixes are welcome. Please read the [contributing guide](./CONTRIBUTING.md) and the [code of conduct](./CODE_OF_CONDUCT.md) first, and report security issues privately as described in the [security policy](./SECURITY.md).

Released under [AGPL-3.0-only](./LICENSE). See [asset provenance](./docs/asset-provenance.md) for the logo and visual assets.

<div align="center">
  <br />
  <img src="./logo.png" width="72" alt="" />
  <p><sub>Built with care by Ayanami, Codex, Claude and Kimi.</sub></p>
</div>
