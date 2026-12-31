# atm-store schema v1 说明

> 下文提到的 2.x 转换已于 ATM-D-806 移除；表结构不变。

`migrations/0001_schema_v1.sql` 的底稿是 `output/atm3-spec/05-data-mapping.md` §2.2，
再按 `10-w0-r1-resolutions.md`（W0 peer r1～r12 的定案）调和。本文逐条列出和 05 不一致的地方及原因。
05 没写、这里也照抄的部分不再赘述。

## 与 05 的差异

| #   | 位置                                                 | 05 的写法                                                                       | v1 的写法                                                                                                                                    | 原因                                                                                                                                                                                                                                                                               |
| --- | ---------------------------------------------------- | ------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | 幂等                                                 | `project_idempotency` + `global_idempotency` + `idempotency_tombstones` 三张表  | 一张 `idempotency_receipts`，用 `scope_kind/scope_id` 区分范围                                                                               | R3：查找只需走一条路径；三表分立时 R3′ 的双候选判定要跨表拼接                                                                                                                                                                                                                      |
| 2   | 墓碑                                                 | 单独的 `idempotency_tombstones` 表，只存回执摘要 `receipt_sha256`               | 回执行原地翻转：`state = TOMBSTONED`，并写 `tombstoned_by_gen` / `tombstoned_at`；CHECK 保证三者同时出现                                     | R4：撤销是同一行的状态变化，不是另起一行；回执正文保留，R3′ 的「两边都 TOMBSTONED → UNDONE」直接读 state                                                                                                                                                                           |
| 3   | 幂等新键                                             | 单列 `key`：2.0 原键，3.0 新写入也按 2.0 的公式拼出同样形状的字符串             | 原值列 `(ns_kind, ns_id, op_id)`；转换来的知识行反推不出 op_id，三列允许同时为 NULL，此时必须有 `legacy_key`                                 | R3：新写入不再拼接，避免分隔符歧义；2.0 的键逐值保留在 `legacy_key`                                                                                                                                                                                                                |
| 4   | 调用索引                                             | 无                                                                              | `call_principal_kind / call_principal_id / call_operation` 三列，加 `op_id` 组成全局部分唯一索引 `ux_receipts_call`，**不含 scope**          | A3（ATM-D-303）：begin、project.create、无目标的 quick.promote 共用同一 principal 的 op_id 空间，跨项目也不能重放成两次写入。CHECK 保证调用列只出现在 `ns_kind = 'CALL'` 的行上、三列齐全，且 `ns_id = call_principal_id`。`ns_kind` 为 NULL 时用 COALESCE，否则 NULL 会让约束失效 |
| 5   | 全局流                                               | `global_events`                                                                 | 改名为 `global_feed`，新增 `project_id`、`event_id`、`undone_by_restore_gen`                                                                 | R6：按范围恢复时只给备份点之后的行打撤销标记，不删除；读侧据此判断「已被恢复撤销」                                                                                                                                                                                                 |
| 6   | `global_feed.event_id`                               | —                                                                               | 不设 FK，另加 CHECK `event_id IS NULL OR project_id IS NOT NULL`                                                                             | 恢复后项目流回到备份时的状态，被撤销的事件已不在 `events` 里，但全局流的行要保留原 event_id                                                                                                                                                                                        |
| 7   | `projects.lifecycle`                                 | `ACTIVE/ARCHIVED/TRASHED/RESTORING`                                             | 去掉 `RESTORING`                                                                                                                             | L-001：持久化的生命周期只有三个；恢复中的状态只存在于进程内（`restore_guard`），崩溃后不会留下卡在 RESTORING 的项目                                                                                                                                                                |
| 8   | `projects.scope_gen`                                 | `NOT NULL DEFAULT 0`                                                            | `NOT NULL`，无默认值，FK 指向 `scope_generations(gen)`                                                                                       | gen 0 不存在于 `scope_generations`；有默认值时漏写会悄悄指向一个不存在的世代，FK 延迟到提交才报，定位困难。漏写直接在插入时报 NOT NULL                                                                                                                                             |
| 9   | `knowledge_meta.scope_gen`                           | 普通整数                                                                        | FK 指向 `scope_generations(gen)`                                                                                                             | 同 #8，所有世代引用都必须指向真实分配过的世代                                                                                                                                                                                                                                      |
| 9b  | 回执的 `scope_generation`                            | `scope_gen INTEGER NOT NULL`，无 FK                                             | 项目、知识库回执：NOT NULL 语义由 CHECK 保证，FK 指向 `scope_generations(gen)`；GLOBAL 回执为 NULL，不能变成墓碑，`scope_id` 只能是 `GLOBAL` | 项目、知识库同 #8。GLOBAL（quick registry、begin 的 NONE 分支，A3）不属于任何恢复范围，没有世代可指：空库里一个项目都没有时 quick.create 也要能落盘，不能借项目的世代，也不能凭空造一个知识库范围（W1 peer r1 P1-01）                                                              |
| 10  | `quick_tasks`                                        | 只有 `promoted_project_id` + `promoted_work_item_key`                           | 增加 `promoted_work_item_id`                                                                                                                 | R5：全局对象引用项目实体时双重绑定，同时存公开 key 和不可复用的实体 id；恢复后 key 可能被另一实体重新占用，读取时比对 id 就能识别                                                                                                                                                  |
| 11  | `dispatch_runs`                                      | 只有 `task_key`；`exit_code INTEGER`                                            | 增加 `task_id`；增加 `exit_code_set`（0/1，CHECK：为 0 时 `exit_code` 必须为 NULL）                                                          | 同 #10（R5）。2.0 的 `exitCode` 有三态（没有这个键 / `null` 被信号结束 / 整数），单列 `exit_code` 只能表示两态，反投影的 JCS 摘要会不等（W3b5）                                                                                                                                    |
| 12  | `handoffs`                                           | 无确认者列                                                                      | 增加 `ack_by_session`，复合 FK 指向 `agent_sessions`                                                                                         | R4′：待确认的交接可以由发出方 lineage 中任一 ONLINE 后继确认，要记下确认者                                                                                                                                                                                                         |
| 13  | 项目范围索引                                         | 2.0 原索引                                                                      | 全部移植，列表前面加上 `project_id`                                                                                                          | 单库后所有项目共用一张表，不加前缀的索引在多项目下会退化成全表扫描                                                                                                                                                                                                                 |
| 14  | `schema_migrations`                                  | 写在 schema 里                                                                  | 由迁移执行器（`src/lib.rs::migrate`）创建，不在迁移文本里                                                                                    | 执行器在读出已应用迁移之前就需要这张表；放进迁移文本会循环依赖。每条迁移登记 SHA-256，已应用的迁移文本被改动时直接拒绝打开                                                                                                                                                         |
| 15  | `projects.legacy_json`                               | 无                                                                              | 转换时存 2.x 的 `registry.db_path` 与整行 `project_meta`                                                                                     | W1f 发现：2.0 从不同步 registry 与 project_meta 的 name、lifecycle、updated_at 等（例如归档后 project_meta 仍是 ACTIVE），单库一行放不下两份；不存原值，VERIFY 就无法反投影 project_meta                                                                                           |
| 16  | `idempotency_receipts.legacy_op_id` / `legacy_class` | 无                                                                              | 转换来的项目回执保存 2.0 原 op_id 与 R7‴ 分类                                                                                                | W1f 发现：新键 `(ns_kind, ns_id, op_id)` 只给能被命中的类；惰性类（PROMOTION_HISTORY / LEGACY_UNCLASSIFIED）与 BEGIN 不进新键，原 op_id 必须另存，否则逐值保留做不到                                                                                                               |
| 17  | `legacy_backups.source`                              | `CATALOG`、`PRE_MIGRATION_FILE`、`KNOWLEDGE_BEFORE_RESTORE`、`KNOWLEDGE_ORPHAN` | 再加 `UNCONVERTIBLE_PROJECT`                                                                                                                 | 05 §4.1 的 `--accept-unconvertible`：用户点名舍弃的 MIGRATION_FAILED 项目，原库作为 legacy 资产登记，可日后单独导入（W3b6）                                                                                                                                                        |

## 沿用 05、容易误改的地方

- `restore_guard`（05 §2.7）：知识修订平时不可改、不可删，删除触发器只在这张表有 `KNOWLEDGE` 行时放行。这一行只在恢复事务内插入、提交前删除，其他连接看不到它，所以恢复期间别处的写入依然受约束。不要为了恢复去关触发器。
- `search_fts`（05 §2.5）：外部内容 FTS5，trigram 分词，`content_rowid` 绑定显式的 `INTEGER PRIMARY KEY doc_id`，用 ai/ad/au 三个触发器同步。SQLite 只保证显式 INTEGER PRIMARY KEY 在 VACUUM 后不变，隐式 rowid「可能」被重排，那样索引和内容就会错位，所以 `doc_id` 必须是显式主键。当前打包的 SQLite 实测 VACUUM 并没有重排隐式 rowid，VACUUM 用例因此抓不到这个错，守卫改成直接断言 `doc_id` 就是 rowid 的别名（`tests/search.rs`）。

## 连接参数

`configure()` 对每条连接设置：

- `journal_mode = WAL`：文件库没切成 WAL 就报错（内存库返回 `memory`，不检查）。
- `synchronous = NORMAL`。
- `foreign_keys = ON`：这是连接级参数，默认关闭，漏开时所有复合 FK 都会形同虚设。
- 关闭「双引号回退」（`SQLITE_DBCONFIG_DQS_DML/DDL = 0`，`lib.rs::harden`），写线程、读连接、旁路连接都关。默认情况下找不到的 `"标识符"` 会被悄悄当成字符串字面量：W1f 里一处列名写错，结果把列名本身写进了数据，没有任何报错。关掉之后写错就报错。
- 注册同步钩子（`src/sync_hooks.rs`，规格 `docs/multi-device-sync.md` §3.4）：`update_hook` 看到触发器往 `sync_dirty` 插行就置位，`commit_hook` 在置位且没有 flush 时否决提交，`rollback_hook` 清位。从未开启同步的库里触发器不写 `sync_dirty`，钩子永远放行。

`Store::open` 另外设置（`src/engine.rs`，取值依据见 `output/w1-bench/REPORT.md`）：

- `cache_size = -1024`（每条连接 1 MiB page cache，写连接和每个读连接都设）：W1g 在 104 MiB 样本库上的 cache 矩阵（每格一次，有界观测）里 512 KiB～8 MiB 时延看不出差别，内存随之上涨；重复、交错的矩阵留到 W2 性能复核。
- `wal_autocheckpoint = 0`：checkpoint 不在提交里顺手做。写线程每执行完一个作业就通知独立的 checkpoint 线程（只置位），后者做 PASSIVE，两次至少隔 1 s。PASSIVE 放在写线程上时，一次最长 349 ms，期间写入全部排队；只在队列排空时通知，则队列一直有积压时永远没有 checkpoint（W1 peer r1 P1-02）。
- `journal_size_limit = 64 MiB`，同时是 WAL 软上限：读者一直占着快照时 PASSIVE 追不平，WAL 只增不减（实测 30 s 涨到 2.2 GiB）。PASSIVE 报告的帧数超过软上限时，写线程在两个作业之间做一次 RESTART（最多等读者 100 ms）。读者一直重叠、总占着同一个 read mark 时 RESTART 会等满 100 ms 后放弃，下一次 PASSIVE（至少隔 1 s）再试；等读者这一部分让写线程停顿的比例，稳态下约为 10%。这是等待预算的估计，不含 RESTART 成功时的页复制与 fsync，不是总停顿或单次停顿的上限，正式总预算仍需在 W2 测量。放在 checkpoint 线程上做时，积压下它抢不到写锁。这是软上限：复制和 fsync 期间写入排队，峰值取决于写入速度和读者，不是硬上限。

## 迁移 0002：多台电脑同步（WI-02）

- `migrations/0002_multi_device_sync.sql`：规格 §3.1 的 `sync_*` 表、§3.2 的四个可空列（`home_site`、`assigned_site`、`origin_site`、`parent_checklist_digest`），以及 §3.3 的捕获触发器。只加不改，已有行的值不变（`tests/sync_schema.rs` 逐列比对升级前后）。
- 捕获触发器监听的列与 `src/sync_schema.rs` 的单元清单一致，用例在打开的库上逐个核对。迁移一旦发布就不能再改，清单变化要另写新迁移。
- `sync_touch` 表与 `sync_touch_*` 触发器由迁移 0012 去掉了：没有代码再读。
- 迁移 0009 的注释说搁置只归本机；0013 起它随项目同步（`shf` 单元），仍然不进项目包，按项目恢复时仍然保留。
- 宿主启动时先调 `backup_before_migration`：已有数据的库要套用新迁移，就先做一份 `PRE_MIGRATION` 整库备份（在旧 schema 上做），做不成不迁移。库比程序新时 `check_applied` 拒绝打开（拒绝降级），什么都不写。
- 旧 schema 的整库备份与项目包（迁移集合是内置迁移的真前缀，`schema_fit` 为 `Older`）：先迁移一份副本再恢复或导入——按范围恢复与「从整库备份导入一个项目」在暂存里迁移副本，项目包迁移解出来的暂存库，离线整库恢复迁移暂存的库；备份与包本身不动。比本程序新、文本不同的仍然拒绝（`tests/previous_schema.rs`、`tests/package.rs`、`tests/recover.rs`）。
- 带 `project_id` 的同步表列在 `sync_schema::SYNC_PROJECT_TABLES`：按范围恢复不碰、不进项目包、永久删除项目时一起删。

## 迁移 0003：远端会话只读（多台电脑同步评审 min-r3）

- `migrations/0003_remote_session_guard.sql`：`agent_sessions` 上两个 BEFORE 触发器（UPDATE、DELETE）。别的电脑同步过来的会话（`origin_site` 非空）在还有同步范围的项目里只有应用器（持有 `sync_applying`）能改、能删，其他写入 `RAISE(ABORT, 'SYNC_REMOTE_SESSION')`，整笔写入回滚；服务层在 `write::internal` 一处翻译成 `SESSION_NOT_FOUND`（`details.reason = REMOTE_SESSION`）。
- 不再同步的项目（范围已删：退出同步、只留在本机）不拦，永久删除与按范围恢复照常能处理这些行（两者本来就拒绝还在同步的项目）。
- 文本与 `sync_schema::REMOTE_SESSION_GUARD` 逐字一致（`tests/sync_schema.rs` 核对）。只加触发器，不改表与已有行。

## 验证

- 用例：`tests/schema.rs`，共 13 条。
- 变异验红：38 条变异，覆盖每个唯一索引、CHECK（含 GLOBAL 回执的三条）、触发器、FK 的延迟属性、连接参数，以及迁移执行器的 sha 校验 / 未知版本 / 重复应用。全部 RED，还原后按字节核对一致，整套用例退出码 0。
- 证据：`output/w1-evidence/store-mutation-evidence.json`。
- 双引号回退的两条变异（写线程、读连接）随 W1f 一起验红，证据在 `output/w1-evidence/legacy-mutation-evidence.json`。

## 迁移 0004、0005：密钥库

- `migrations/0004_vault_local.sql`：密钥库阶段 A 的本机表（ADR-020，`docs/secrets-vault.md` §3.1）。在密钥库分支上原本是 0003；合入多台电脑同步之后按「合入时取下一个号」改成 0004，文本不变。
- `migrations/0005_vault_sync.sql`：密钥库上云的最小记账 `vault_sync`（ATM-D-797，`docs/secrets-vault.md` §12）：条目 ID、版本号、是否删除、是否待传、来自哪台电脑，不存值也不存密文。只加不改。
