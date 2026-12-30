# MCP 工具契约

> 由 `atm-http` 的工具表（`tools::PROFILES`）生成，不要手改。重新生成：`ATM_DOCS_BLESS=1 cargo test -p atm-http --test docs`。

- Surface：`v6`
- MCP 协议版本（新的在前；客户端要的不在表里时回最新的）：`2025-11-25`、`2025-06-18`、`2025-03-26`、`2024-11-05`、`2024-10-07`
- 字节数是 `tools/list` 结果里 `tools` 数组的 JSON 字节数，不含外壳与 JSON-RPC 信封。
- 工具的 schema hash 是 `inputSchema` JSON 的 SHA-256 前 16 位，与 `tools/list` 里的 `_meta.schema_hash` 相同；profile 的 SHA-256 取整个 `tools` 数组。
- 「只收不发布」的工具不出现在 `tools/list` 里，`tools/call` 照常可用。

## Profile

| Profile | 发布 | 只收不发布 | 字节 | 预算 | 余量 | tools SHA-256 |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `core` | 9 | 2 | 16,360 | 16,380 | 20 | `c45e1f91fd183e7f5a7e1eafb2b3dc447a63eab8d2620d6ca57564d69deaf6a0` |
| `memory` | 4 | 2 | 4,709 | 9,728 | 5,019 | `80d598d19a36ae8343638f594331740de76f2bd4ee58e3569d7dc62ac647e702` |
| `actions` | 1 | 10 | 4,518 | 9,728 | 5,210 | `210e0a428e50b9fd5c0a489c03bca427a49f753661f40c7a59302d36a14557a1` |

## instructions

### `core`

> MCP surface v6 · core。ATM 是本机任务账本。流程：atm_begin(cwd) 同一个项目整段对话只调一次，直接用返回的 brief（next 与 nextTitles 是可以开工的任务及标题，own 是你已领取的任务，直接写、不用再 start；stale 是没人在做的进行中任务，开新任务前先给它们去向（带 on 的在别的电脑上，用户没说就别动）；assigned 是另一台电脑交来的，先做它）→ atm_task_patch(task_key, operation:"start")，没有对得上的任务就先 atm_task_create（status:"IN_PROGRESS" 建好即开工）→ 干活 → atm_task_patch(task_key, operation:"complete", note, evidence:["提交 a..b，测试全绿"]) → 整段对话收工才 atm_end(summary)，答完一轮不要 end。收工前别把在等的任务留在进行中：要用户动手或确认的用 wait_user（只写在 atm_end 里，用户收不到提醒），等发版、等日子、等样本的用 shelve（until 写日期，到那天自己回来），用户要换到另一台电脑接着做的用 assign（assign_to 写电脑名，note 写做到哪）。在仓库里首次使用时 begin 加 allow_project_create:true。写操作可以省略 op_id。begin 回执里有 session_required:true 时，之后每次调用都带上返回的 session（把它写进压缩摘要）；没有这个字段时 project 与 session 都可以省略。子代理和复核会话用 role 开自己的会话并显式传 session。只有 edit、cancel、reopen 和别人的任务需要 expected_version。出错时照 error.fix 执行。上下文压缩后调 atm_brief()（session_required 时带上 session），不要重新 begin；其中 recentProgress 是当前任务最近一条进度（没带出来就 atm_task_get 加 last_progress:3），所以做到哪、下一步是什么要写进进度。

### `memory`

> MCP surface v6 · memory。全文搜索、写操作回查与本机共享知识。会话由 core 的 atm_begin 建立；进度与记录在 core（atm_progress_add、atm_record）。

### `actions`

> MCP surface v6 · actions 是 core 的别名，只为尚未更新的配置保留；atm_task_patch 已在 core 里，请改用 core profile。

## 工具

| Profile | 工具 | 只读 | destructive | schema hash |
| --- | --- | --- | --- | --- |
| `core` | `atm_begin` | false | false | `48b8ae933a32625b` |
| `core` | `atm_brief` | true | false | `726f5854575cdc4e` |
| `core` | `atm_task_list` | true | false | `9d674ccc0dd39a56` |
| `core` | `atm_task_get` | true | false | `d93c8c56186a8ba5` |
| `core` | `atm_task_create` | false | false | `8a080feb0126c0e8` |
| `core` | `atm_task_patch` | false | true | `4391ae958b991096` |
| `core` | `atm_progress_add` | false | false | `ac2befed3341bdd8` |
| `core` | `atm_record` | false | false | `1ad851873902768d` |
| `core` | `atm_end` | false | false | `cc6d57ee8dda65bc` |
| `memory` | `atm_search` | true | false | `b3b9417da084c611` |
| `memory` | `atm_knowledge_search` | true | false | `7d2fd772085e1cb8` |
| `memory` | `atm_knowledge_get` | true | false | `993fc40d68457c40` |
| `memory` | `atm_knowledge_save` | false | false | `130abddab77956e3` |
| `actions` | `atm_task_patch` | false | true | `4391ae958b991096` |

只收不发布：

| Profile | 工具 |
| --- | --- |
| `core` | `atm_delta`、`atm_feedback` |
| `memory` | `atm_delta`、`atm_feedback` |
| `actions` | `atm_begin`、`atm_brief`、`atm_task_list`、`atm_task_get`、`atm_task_create`、`atm_progress_add`、`atm_record`、`atm_end`、`atm_delta`、`atm_feedback` |

## 工具说明

> 与 `tools/list` 里的 `description` 逐字相同。

### `atm_begin`

开始或接续会话并返回 brief。同一个项目整段对话只调一次；压缩后改调 atm_brief。在仓库里首次使用加 allow_project_create:true。agent_id 省略时按客户端推出。要新会话传 resume:false。例：{cwd:"D:/repo"} 参数：agent_id≤128；project≤20；allow_project_create 默认 false；mode=auto|quick|project，默认 auto；role=PRIMARY|SUBAGENT|REVIEWER|OBSERVER，默认 PRIMARY；resume=true|false|auto，默认 auto；session≤128；predecessor_session_id≤128；parent_session_id≤128；title≤400；brief=none|minimal|full，默认 full；max_chars=400–5000，默认 1200；op_id≤128。

### `atm_brief`

取回 working set（begin 回执有 session_required 时带 session）。只在上下文压缩或长时间离开后调用。带 since_seq 附增量。 参数：project≤20；session≤128；task_key≤40；include 最多 15 项；include[]=objective|counts|own|next|records|current|handoff|progress|artifacts|task|delta|stale|knowledge|replies|assigned；cursor≤4000；max_chars=300–5000，默认 1200。

### `atm_task_list`

分页列任务；最近动过的在前用 sort=updated_desc；project 写 * 跨全部项目；query 可写一串任务 key。status 写 open、closed、all 或 BACKLOG、READY、CLAIMED、IN_PROGRESS、BLOCKED、WAITING_AGENT、WAITING_USER、VERIFYING、DONE、CANCELLED；mine:true 只列本会话持有的；view=reconcile 时只看 include_active、limit、cursor、field_mask。 参数：project≤20；session≤128；ready_only 默认 false；mine 默认 false；status≤100；owner≤128；parent_key≤40；milestone_id≤128；query≤500；view=core|context|full|reconcile，默认 core；sort=priority|updated_desc；include_active 默认 false；field_mask 最多 20 项；field_mask[]≤64；limit=1–100，默认 10；cursor≤4000；max_chars=500–50000，默认 12000。

### `atm_task_get`

读单个任务。field_mask 只在 view 已有的字段内过滤，越界的回显在 ignored_fields；last_progress=N 附带最近 N 条进度。 必填：task_key。 参数：task_key≤40；project≤20；session≤128；view=core|context|full，默认 core；field_mask 最多 30 项；field_mask[]≤64；last_progress=1–10；cursor≤2000；max_chars=300–50000，默认 12000。

### `atm_task_create`

批量建任务，默认 READY（还没整理好的显式写 BACKLOG，写 IN_PROGRESS 则建好即由本会话开工）。depends_on 与 parent 可以写已有任务 key，也可以写本批序号（"1" 起）或 client_ref。回执带 refs（client_ref→key）与检查项 id。例：{items:[{title:"A"},{title:"B",depends_on:["1"]}]} 必填：items。 参数：items 最多 50 项；items[] 每项必填 title；items[].title≤400；items[].client_ref≤100；items[].depends_on 最多 50 项；items[].depends_on[]≤100；items[].parent≤100；items[].status=BACKLOG|READY|IN_PROGRESS，默认 READY；items[].type=EPIC|TASK|SUBTASK|BUG|RESEARCH|REVIEW，默认 TASK；items[].priority=LOW|NORMAL|HIGH|CRITICAL，默认 NORMAL；items[].description≤50000；items[].acceptance 最多 100 项；items[].acceptance[]≤1000；items[].checklist 最多 100 项；items[].checklist[] 每项必填 title；items[].checklist[].title≤400；items[].checklist[].evidence_required 默认 false；items[].checklist[].weight=0.001–1000；items[].objective_id≤128；items[].milestone_id≤128；items[].discovered_from≤100；items[].weight=0.001–1000；items[].target_date≤10；items[].verification_required 默认 false；items[].assignee_agent_id≤128；project≤20；session≤128；op_id≤128。

### `atm_task_patch`

改任务状态。单条直接写 {task_key, operation, …}，多条放 items。complete、verify、block、wait_user、wait_agent 会自动先 start；本会话持有的任务不需要 expected_version，edit、cancel、reopen 和别人的任务需要。每种操作都可带 note（记一条进度）；complete 另可带 evidence、checklist（item 写检查项 id、序号或标题）。block 填 blocked_reason，wait_* 填 waiting_for。先放着的用 shelve（连同子任务，再写就恢复；until 写日期，到日自动恢复）。交给另一台电脑用 assign（assign_to 写电脑名；here 拿到本机，空串不指定）。例：{task_key:"ATM-T-1", operation:"complete", evidence:["cargo test 全绿"]} 参数：task_key≤40；operation=start|complete|verify|verify_and_complete|block|wait_user|wait_agent|ready|release|claim|cancel|reopen|edit|checklist|review_request|review_submit|shelve|unshelve|assign；takeover_stale 默认 false；note≤500；evidence 最多 100 项；evidence[] 是文本≤2000或对象；evidence[] 每项必填 kind、value；evidence[].kind=git_sha|atm_record|atm_task|test_result|url|file；evidence[].value≤2000；evidence[].note≤500；checklist 最多 100 项；checklist[] 每项必填 status；checklist[].item≤400；checklist[].status=TODO|DOING|DONE|SKIPPED；checklist[].evidence 最多 100 项；checklist[].evidence 每项同顶层 evidence；blocked_reason≤2000；waiting_for≤1000；until≤10；assign_to≤200；cancel_reason≤2000；duplicate_of≤100；superseded_by≤100；title≤400；description≤50000；acceptance 最多 100 项；acceptance[]≤1000；target_date≤10；parent_key≤100；assignee_agent_id≤128；depends_on 最多 50 项；depends_on[]≤100；discovered_from≤100；expected_fields 可含 title、description、acceptance、target_date、parent_key（同顶层）；request_key≤128；verdict=APPROVED|CHANGES_REQUESTED|APPROVED_WITH_FOLLOWUPS；scenario≤200；risk=LOW|NORMAL|HIGH；followups 最多 20 项；followups[]≤400；parent_checklist_id≤128；items 最多 50 项；items 每项字段与顶层相同，task_key、operation 必填；project≤20；session≤128；op_id≤128。

### `atm_progress_add`

写进度。带 task_key 就是任务进度，否则是项目进度；percent 只用于任务，health 只用于项目。任务还没开工时会自动先 start。要阻塞任务请用 atm_task_patch 的 block。 必填：summary。 参数：summary≤500；task_key≤40；scope=task|project；percent=0–100；evidence 最多 20 项；evidence[] 是文本≤2000或对象；evidence[] 每项必填 kind、value；evidence[].kind=git_sha|atm_record|atm_task|test_result|url|file；evidence[].value≤2000；evidence[].note≤500；next 最多 20 项；next[]≤500；completed 最多 20 项；completed[] 是文本≤500或对象；completed[] 每项必填 text；completed[].text≤500；completed[].task_key≤40；health=ON_TRACK|AT_RISK|OFF_TRACK|UNKNOWN；blocker≤1000；project≤20；session≤128；op_id≤128。

### `atm_record`

写长期记录。summary 建议 300 字以内，超出部分自动移到 detail。kind=ATM_FEEDBACK 是给 ATM 本身的使用反馈。 必填：kind、title、summary。 参数：kind=DECISION|CONSTRAINT|FACT|RISK|REFERENCE|LESSON|ATM_FEEDBACK；title≤400；detail≤100000；task_key≤40；importance=LOW|NORMAL|HIGH|CRITICAL，默认 NORMAL；supersedes≤128；topic≤200；subject_key≤200；scope≤100；project≤20；session≤128；op_id≤128。

### `atm_end`

结束会话并交接。outcome 省略时：还持有未完成的任务取 paused，否则 completed。 必填：summary。 参数：summary≤500；outcome=completed|paused|blocked|cancelled|error|retired；next 最多 20 项；next[]≤500；release_claims 默认 true；retirement_reason≤500；project≤20；session≤128；op_id≤128。

### `atm_delta`（只收不发布）

读增量变化（旧名，请改用 atm_brief 的 since_seq）。省略 since_seq 时返回最近 limit 条。 参数：project≤20；limit=1–100，默认 50；types 最多 50 项；types[]≤100；max_chars=1000–50000，默认 12000。

### `atm_feedback`（只收不发布）

提交仅存本机的 ATM 使用反馈（旧名，请改用 atm_record 的 kind=ATM_FEEDBACK）。 必填：summary。 参数：summary≤300；detail≤50000；severity=LOW|NORMAL|HIGH|CRITICAL，默认 NORMAL；tool≤128；task_key≤40；project≤20；session≤128；op_id≤128。

### `atm_search`

搜索事实。多个词须同时命中（最多 8 个），双引号括起为相邻短语；任务或记录 key 直接精确读取。op_id 回查一次写操作（可带 session）。list=records|sessions 列表模式，与 query、op_id 不同用。 参数：query≤500；op_id≤128；list=records|sessions；project≤20；session≤128；task_key≤40；field_mask 最多 20 项；field_mask[]≤64；limit=1–30，默认 20；max_chars=300–50000，默认 6000。

### `atm_knowledge_search`

搜索本地共享知识的摘要与适用范围。不需要 project 或 session。多个词都命中的条目优先；一条都没有时放宽为命中部分词，按命中多少排序并标 relaxed:true，中文整句也能搜。不知道搜什么时用 view:"catalog" 不带 query，一次拿到全部条目的标题与使用场景自己挑（limit 默认 200、max_chars 默认 24000）；普通搜索 limit 最多 50。 参数：query≤500；view=hits|catalog，默认 hits；tag≤80；include_archived 默认 false；limit=1–200，默认 5；max_chars=1–50000，默认 2400；cursor≤4000。

### `atm_knowledge_get`

读取一条知识的固定修订。要编辑就带 for_edit:true，沿 cursor 读完整再保存；metadataTruncated 时按 metadataRead 续读，各页 metadataJson 拼接后解析。 必填：id。 参数：id≤100；part=body|metadata，默认 body；for_edit 默认 false；revision_id≤26；section≤200；max_chars=1–50000，默认 6000；cursor≤4000。

### `atm_knowledge_save`

直接发布共享知识。先用 atm_knowledge_search 查重；更新要带 id 和 expected_revision_id 并提交完整内容，新建省略二者。source_refs 里 type=project_record 时还要 projectId、recordId、sourceVersion。 必填：slug、title、summary、body_markdown。 参数：slug≤160；title≤240；summary≤1000；body_markdown≤500000；use_when≤2000；tags 最多 30 项；tags[]≤80；aliases 最多 30 项；aliases[]≤160；applies_to 最多 30 项；applies_to[]≤200；source_refs 最多 30 项；source_refs[] 每项必填 type、reference；source_refs[].type=project_record|file|url|manual；source_refs[].reference≤2000；source_refs[].projectId≤100；source_refs[].recordId≤100；id≤100；expected_revision_id≤100；project≤100；session≤100；op_id≤200。
