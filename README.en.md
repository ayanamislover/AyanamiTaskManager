<div align="center">
  <img src="./logo.png" width="128" alt="AyanamiTaskManager logo" />
  <h1>AyanamiTaskManager</h1>
  <p><strong>One trusted source of project facts for Codex, Claude, Kimi and every session they start.</strong></p>
  <p>Local-first tasks, handoffs and shared knowledge for AI agents on Windows.</p>

  <p>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/ayanamislover/AyanamiTaskManager?style=flat-square&label=stable&color=7c5ce7" /></a>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/ayanamislover/AyanamiTaskManager/actions/workflows/ci.yml/badge.svg?branch=main" /></a>
    <img alt="Windows" src="https://img.shields.io/badge/Windows-10%20%2F%2011-2d2838?style=flat-square" />
    <a href="./LICENSE"><img alt="AGPL-3.0-only" src="https://img.shields.io/badge/license-AGPL--3.0--only-7c5ce7?style=flat-square" /></a>
  </p>

  <p>
    <a href="https://github.com/ayanamislover/AyanamiTaskManager/releases/latest"><strong>Download</strong></a>
    ·
    <a href="./README.md">中文</a>
    ·
    <a href="./docs/agent-integration.md">Agent integration</a>
    ·
    <a href="./docs/security-model.md">Security model</a>
  </p>
</div>

<br />

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/screenshot-project-dark.png" />
    <img src="./docs/assets/screenshot-project-light.png" alt="The ATM project page: objectives, milestones, health, progress and the task list" width="100%" />
  </picture>
  <p><sub>Sample data: the shape comes from a real project, every word is rewritten.</sub></p>
</div>

---

Getting an agent to write code is easy. Getting the **next** session to know where the project stands is not. Context gets compacted, processes restart, another agent takes over, and the project's history lives only in a chat log that somebody has to reread — and may still misread.

ATM keeps plans, tasks, progress, blockers, long-lived records, evidence and handoffs in one local database. An agent starts work by reading a brief and carries on from where the last session stopped. ATM does not store conversations, only the facts that move the project. The desktop app, MCP, the CLI and the local HTTP API all read and write the same database: what you see in the window is what the agent reads.

> [!NOTE]
> The desktop app comes in English and Simplified Chinese. It follows your Windows display language; switch it any time under **Settings → Maintenance and Windows → Interface language**. What agents read (tool descriptions, briefs, error messages) stays in Chinese, and agents work with it in any language. The documents under `docs/` are in Chinese.

## Get started

1. From the [latest release](https://github.com/ayanamislover/AyanamiTaskManager/releases/latest), download `atm-setup.exe`, `atm-<version>-win-x64.json` and `atm-<version>-win-x64.zip` into the same folder and run `atm-setup.exe`. The installer reads the manifest and package from its own folder; with `atm-setup.exe` alone it stops with "No installer manifest was found". Windows 10/11 x64; the UI renders in the WebView2 runtime that ships with Windows. Prefer no installer? Use `AyanamiTaskManager-*-win-x64-portable.zip`. Apple-silicon Macs: [installing on a Mac](./docs/mac-install.md) (in Chinese).
2. Open ATM, go to **Settings → Agent integration** and click **Install** for each client you use: Codex, Claude Desktop, Claude Code, Kimi Code. ATM merges only its own entries and backs up the original config first. Restart the client afterwards.
3. Tell your agent once:

   > Before working on a project, open the ATM tools and read `%LOCALAPPDATA%\AyanamiTaskManager\ATM_AGENT_GUIDE.md`. Plans, progress, evidence and handoffs for managed work all go through ATM.

From then on the agent opens the project, breaks the work down, records progress and hands off by itself. Unknown projects are created on the fly; it only asks you when a name, code or folder is ambiguous.

## How an agent uses it

The shortest session:

1. `atm_begin` — and work straight from the brief it returns.
2. Pick a READY task and take it with `atm_task_patch(operation: "start")`.
3. Write progress only when the state really changes; decisions, facts, risks and evidence go into records.
4. `complete` once verified (evidence attached), `atm_end` when done.

After a context compaction or a long break, one `atm_brief` call brings back the current state — no rescanning history.

Agent integration writes the MCP registration, rules and four skills (`atm-plan`, `atm-task`, `atm-knowledge`, `atm-review`) to each client's own location:

| Client         | MCP registration                              | Rules and skills                                |
| -------------- | --------------------------------------------- | ----------------------------------------------- |
| Codex          | `~/.codex/config.toml`                        | `~/.codex/AGENTS.md`, `~/.codex/skills`         |
| Claude Desktop | `%APPDATA%/Claude/claude_desktop_config.json` | `~/.claude/CLAUDE.md`, `~/.claude/skills`       |
| Claude Code    | registered through the official `claude` CLI  | shared with Claude Desktop                      |
| Kimi Code      | `~/.kimi-code/mcp.json`                       | `~/.kimi-code/AGENTS.md`, `~/.kimi-code/skills` |

Any other MCP-capable tool — Antigravity or DSH (DeepSeek Harness), for example — can be connected by hand: add a stdio MCP server whose command is `%LOCALAPPDATA%\AyanamiTaskManager\current\resources\atm-mcp.exe` with the argument `--profile core`, and a second one with `--profile memory` for the knowledge base. Details are in the [agent integration guide](./docs/agent-integration.md).

### Built for how agents actually fail

The tool surface was shaped by watching agents get things wrong. Agents don't read the manual, so the errors have to point the way:

- **Every error carries a `fix`** — usually a ready-to-run call with the version and the missing arguments already filled in.
- **Fewer round trips**: `complete` on a task that was never started, or one waiting on someone, starts it in the same transaction. A blocked task is never unblocked behind your back; the refusal hands back a single atomic `[start, complete]` to run if you mean it.
- **Nothing rots unowned**: tasks left behind by a crashed or expired session show up under `stale` in the next brief — resume them, or take them over explicitly with `takeover_stale`. `atm_end` refuses to report "completed" while the session still holds work in flight, and says where it should go.
- **Independent review is built in**: a review is a `REVIEW` task plus one `review_request` and one `review_submit`. Give a task an "independent review passed" checklist item when you plan it; an `APPROVED` verdict ticks it, and the task cannot complete until then. ATM itself is built this way — Claude implements, Codex reviews, round after round until approved.

| Profile  | What it covers                                             | Tools                                                                                                                                       |
| -------- | ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `core`   | start, find and split work, change state, record, hand off | `atm_begin`, `atm_brief`, `atm_task_list`, `atm_task_get`, `atm_task_create`, `atm_task_patch`, `atm_progress_add`, `atm_record`, `atm_end` |
| `memory` | search and cross-project knowledge                         | `atm_search`, `atm_knowledge_search` → `atm_knowledge_get`, `atm_knowledge_save`                                                            |

Every tool, parameter and receipt is listed in the generated [tool contracts](./docs/generated/mcp-tool-contracts.md). Each profile's schema has a byte budget enforced in CI, so the tools stay cheap to keep in an agent's context.

## Shared knowledge

Conventions, interface contracts and troubleshooting lessons that apply across projects live in one knowledge base per machine, shared by every project and every agent. Project records keep only that project's facts.

- **No need to guess the exact words**: a whole question like "how do I reach the Tencent Cloud server" finds the right entry. When no entry matches every word, the search relaxes and ranks partial matches (`relaxed: true`); if that still finds nothing, the receipt hands over the call that lists the catalog.
- **See it all at once**: `view: "catalog"` lists every entry's title, tags and scope in one call.
- **Shows up without a search**: the brief at `atm_begin` attaches up to three related entries — matched on the project's folders and the task wording — and says why each one is relevant.
- **Citations don't drift**: read the summary, then the entry; cite it as an immutable `id@revisionId`.
- **Agents publish directly** when they learn something reusable. The desktop app keeps revision history, archiving and Markdown import/export.

## Desktop app

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/screenshot-overview-dark.png" />
    <img src="./docs/assets/screenshot-overview-light.png" alt="The ATM overview: KPIs across projects, items waiting on you, project health and recent changes" width="100%" />
  </picture>
</div>

- **Overview and projects**: health, milestones, target dates and where progress comes from; "waiting on you" lists every task that needs your reply, is blocked, or waits for acceptance.
- **Tasks**: list, board, timeline and tree views plus long-lived records; save any filter combination as a view. Abandoned in-progress work is resolved in one place.
- **Agents**: online and past sessions per project, each with its Git branch, HEAD and working-tree state — with a warning when several sessions share a branch.
- **Your data stays safe**: daily automatic backups, online restore, import/export; if the database can't be read, a recovery page lists the backups you can restore. Permanently deleting a project takes an explicit confirmation from you.
- **Always there**: closing the window sends it to the tray while the service and agent access keep running; optional start at login, and a watchdog task brings ATM back within about five minutes if it ever exits unexpectedly.
- **Phone sync (optional, off by default)**: view and send tasks from your phone, tick "hand to Claude" and it gets picked up. ATM ships no server — you host your own [atm-relay](./apps/relay/README.md), and content is end-to-end encrypted.

## One process, under 17 MiB

The core is written in Rust. Window, tray, local service, MCP and CLI all run in one `AyanamiTaskManager.exe` — no Node, no Electron. Every line below is a release gate; a candidate over the line does not ship (measured on 3.2.1):

| Measure                          | Gate             | Measured |
| -------------------------------- | ---------------- | -------- |
| Installed program folder         | ≤ 20 MiB         | 16.8 MiB |
| Update package                   | ≤ 10 MiB         | 8.4 MiB  |
| Idle in the background (Private) | ≤ 40 MiB         | 7.8 MiB  |
| After agent calls                | ≤ 60 MiB         | 9.2 MiB  |
| Cold start to service ready      | ≤ 500 ms         | 144 ms   |
| Cold start to window shown       | ≤ 1200 ms        | 525 ms   |
| Opening and closing the window   | grows by < 5 MiB | +0.8 MiB |

Memory is Windows Private Bytes, median of five rounds. Each release's own numbers are in the test report attached to it.

## Security boundaries

- **Local only**: the service listens on loopback and needs no cloud account.
- **No tokens in config files**: a fresh bearer token is generated at every start and written to a discovery file only the current Windows user can read. Agents connect through a stdio bridge that rereads that file on every request, so their config holds neither a port nor a token.
- **Agents can't act as you**: the agent credential cannot perform user-only actions such as granting access, changing settings or permanent deletion. Trying returns 403 and changes nothing.
- **Phone sync doesn't trust the relay**: content is encrypted on your machine before it leaves; the relay sees only key names, sizes and times.

Full threat model and non-goals: [security model](./docs/security-model.md).

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/architecture-dark.svg" />
    <img src="./docs/assets/architecture-light.svg" alt="AI agents reach a local bridge over MCP; the desktop UI (WebView2) and the CLI share the same application service, which writes to local SQLite" width="100%" />
  </picture>
</div>

## How each release is verified

A candidate is fingerprinted first: git HEAD, working-tree state, hashes of sources, lockfile and every stage's inputs. It then climbs one layer at a time, recording the SHA-256 of what each layer produced:

**SOURCE_DONE → CI_VERIFIED → PACKAGED_VERIFIED → INSTALLED_VERIFIED**

If a hash doesn't match, the pipeline stops at that layer. Source tests, running the packaged build, and installing / upgrading / uninstalling / surviving power loss on a clean environment are different kinds of evidence and never stand in for each other. Test counts and measurements come from the current run, so an old green light can't be pinned on a new candidate.

## Built with itself

ATM's own planning, task breakdown, handoffs and acceptance all run through ATM. What gets tested every day is not "can it store a task" but **can the next session pick up exactly where the last one stopped**.

Real counts from the maintainer's own database, as of 2026-12-08:

| Measure             | ATM's own development            | All 33 managed projects on that machine |
| ------------------- | -------------------------------- | --------------------------------------- |
| Work items          | 1,229 (1,061 done, 33 cancelled) | 4,648 (4,003 done)                      |
| Agent sessions      | 693, from 348 agent identities   | 2,635                                   |
| Progress updates    | 1,819                            | 6,050                                   |
| Long-lived records  | 779                              | 3,426                                   |
| Events              | 11,464                           | 40,114                                  |
| Independent reviews | —                                | 105                                     |
| Span                | 4 months (Aug 7 – Dec 8)         | —                                       |

The totals matter less than the rhythm: 693 work sessions spread across 348 agent identities, fewer than two work items per session. Sessions are short and hands change constantly — that is what agent development looks like. What keeps it on track is not a longer context window but a brief you can trust every time work starts.

## Upgrading

- **Where your data lives**: `%LOCALAPPDATA%\AyanamiTaskManager3`, with projects, shared knowledge and settings in one `data\atm.sqlite`. `%LOCALAPPDATA%\AyanamiTaskManager` holds the guide, documents and skills ATM syncs for agents, plus read-only data left by 2.x.
- **How**: same as a first install — put `atm-setup.exe`, `atm-<version>-win-x64.json` and `atm-<version>-win-x64.zip` in one folder and run `atm-setup.exe`. The in-app **Update now** does not go online; it only reads `updates\` under the local data folder.
- **Within 3.x**: your data carries over as is; a failed upgrade rolls back to the previous version.
- **From 2.x**: install [v3.5.0](https://github.com/ayanamislover/AyanamiTaskManager/releases/tag/v3.5.0) first and open it once so it converts your data, then install the latest release. Later versions no longer convert 2.x data; they say so and leave it untouched.
- **From 1.x**: install [v2.0.0](https://github.com/ayanamislover/AyanamiTaskManager/releases/tag/v2.0.0) first, then follow the 2.x step.
- **Agent configs need no changes**: just restart the clients after upgrading.

## Development

You need Node.js `>=22.13.0`, pnpm `11.16.0` and a Rust toolchain (pinned in `apps/desktop/native/rust-toolchain.toml`; rustup installs it on the first build).

```powershell
git clone https://github.com/ayanamislover/AyanamiTaskManager.git
Set-Location AyanamiTaskManager
corepack enable
pnpm install --frozen-lockfile
pnpm dev
```

`pnpm dev` builds the debug native host and keeps rebuilding the UI with Vite. Development data lives under `output/`, apart from the ATM you use day to day.

Gates before a commit: `pnpm format:check`, `pnpm lint`, `pnpm typecheck`, `pnpm test`, `pnpm build`, `pnpm test:e2e`; on the Rust side, in `apps/desktop/native`, `cargo fmt --check`, `cargo clippy --workspace --all-targets` and `cargo test --workspace`.

## Contributing

Issues, documentation improvements and verified fixes are welcome. Please read the [contributing guide](./CONTRIBUTING.md) and the [code of conduct](./CODE_OF_CONDUCT.md) first. Report security issues privately as described in the [security policy](./SECURITY.md).

## License

AyanamiTaskManager is released under the [GNU Affero General Public License v3.0 only](./LICENSE). See [asset provenance](./docs/asset-provenance.md) for the logo and visual assets; third-party dependencies follow their own licenses.

<div align="center">
  <sub>Local-first · Agent-native · Built with care by Ayanami, Codex, Claude and Kimi.</sub>
</div>
