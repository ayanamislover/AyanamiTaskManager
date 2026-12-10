# 多台电脑同步协议规格（机器空间 v1）

状态：WI-00（ATM-T-1247）定稿稿，待评审。设计依据是 [ADR-019](./adr/ADR-019-cross-device-sync.md) r6（已通过评审）；后续各 WI 照本文写代码、写测试。本文与 ADR 冲突时**以本文为准**，ADR 里对应的位置有一句指过来（见 §11）。本文不改变 ADR「已拍板」里的任何决定。

`native/` 指 `apps/desktop/native/`。行号对应基线 `db17cfb2`。

## 0. 约定

- **必须 / 不得**是实现要求，评审与守卫按它验收；**建议**可以不照做，但偏离要在代码注释里写原因。
- 「机器空间」指多台电脑共用的同步空间（ADR §7）；「手机空间」指 [mobile-sync.md](./mobile-sync.md) 里电脑与手机之间的空间。两者的前缀、密钥派生、配对码都分开，本文的任何对象都不写进手机空间。
- 「单元」指同步单元（ADR §1.1）；「镜像」指单元在某个版本上的列值；「原始头版本」指按 §6.3 合并出的、尚未经业务投影（§6.5）的头版本。
- 时间：`hlc` 见 §2.3；「中继时间」见 §2.4；文中的「天、小时」都是按本机单调时钟与 hlc 物理部分计算的时长，不依赖时区。
- JSON：线上与库里存的 JSON 都是 UTF-8。参与摘要的 JSON 一律按 §2.6 规范化，其余 JSON 只要求能被解析。

## 1. 常量总表

实现必须把下表定义成一个模块里的常量（Rust：`sync-protocol/src/desk/limits.rs`），测试引用常量而不是写死数字。

| 名称                     | 值                                       | 用在哪                                   |
| ------------------------ | ---------------------------------------- | ---------------------------------------- |
| `PROTOCOL_LEVEL`         | 1                                        | §5.3 名册、§6.17 协商                    |
| `KEY_PREFIX`             | `atm2`                                   | §2.8 文档键                              |
| `HKDF_SALT`              | `atm-desk/v1`                            | §5.1                                     |
| `PAIRING_PREFIX`         | `atmd1:`                                 | §5.2                                     |
| `PAIRING_TTL`            | 24 小时                                  | §5.2 `x` 字段                            |
| `MAX_SITE`               | 9,999                                    | §2.1                                     |
| `ROSTER_MAX_ENTRIES`     | 256                                      | §5.3                                     |
| `NO_SEGMENT`             | 1,000,000                                | §2.10 编号编码                           |
| `NO_MAX_IN_SEGMENT`      | 999,999                                  | §2.10                                    |
| `MAX_Q`                  | 2⁵³ − 1                                  | §2.2 流序号                              |
| `PART_CHARS`             | 160,000（与手机协议相同）                | §5.1 信封                                |
| `MAX_PARTS_OBJECT`       | 48                                       | 批、段、分区、B 对象、大镜像             |
| `MAX_PARTS_MUTABLE`      | 1                                        | 名册、设备文档、清单、领取文档、项目清单 |
| `MUTABLE_SOFT_RATIO`     | 0.75                                     | 可变文档到这个比例就先换代（§6.8）       |
| `LARGE_MIRROR_BYTES`     | 160 KiB（明文）                          | 超过就单独存成 `o/` 对象（§5.11）        |
| `SEGMENT_TARGET_BYTES`   | 128 KiB（明文）                          | §6.9 批合并成段                          |
| `SEGMENT_EVERY`          | 1 小时，或自己的批超过 64 个             | §6.9                                     |
| `PARTITION_TARGET_BYTES` | 1 MiB（明文）                            | §6.8 分区拆分                            |
| `CHECKPOINT_LOG_BYTES`   | 4 MiB（某条流未覆盖日志的封装后大小）    | §6.8 触发                                |
| `CHECKPOINT_EVERY`       | 7 天                                     | §6.8 触发                                |
| `GC_GRACE`               | 7 天（满额清理时 1 小时）                | §6.9、§6.11                              |
| `OUTBOX_KEEP`            | 被一份已生效 30 天的清单覆盖             | §6.9                                     |
| `CONFLICT_KEEP`          | 180 天                                   | §6.4                                     |
| `VERSION_META_KEEP`      | 180 天                                   | §6.4                                     |
| `BRIEF_CONFLICT_DAYS`    | 7 天，最多 3 行                          | §6.4                                     |
| `BASELINE_WAIT`          | 1 小时                                   | §6.2 等基线                              |
| `STAGE_NOTICE`           | 1 小时（列出并重拉）、7 天（设置页提示） | §6.2                                     |
| `CLAIM_LEASE`            | 10 分钟                                  | §6.12                                    |
| `CLAIM_TIMEOUT`          | 3 秒                                     | §6.12                                    |
| `CLAIM_RETRIES`          | 2                                        | §6.12                                    |
| `ONLINE_WINDOW`          | 60 秒内与中继有成功往返                  | §6.12                                    |
| `UPLOAD_DEBOUNCE`        | 1.5 秒                                   | §6.10                                    |
| `POLL_LONG` / `POLL`     | 25 秒长轮询 / 4 秒定时轮询               | §6.10                                    |
| `DEVICE_DOC_EVERY`       | 5 分钟；7 分钟内算在线                   | §5.4                                     |
| `CLOCK_SAMPLES`          | 5 个合法样本取中位数                     | §2.4                                     |
| `CLOCK_SAMPLE_MAX_SKEW`  | 1 年（超过的样本不合法）                 | §2.4                                     |
| `CLOCK_SWITCH`           | 中位数偏差 > 2 分钟才改用中继时间        | §2.4                                     |
| `CLOCK_SAMPLE_TTL`       | 24 小时                                  | §2.4                                     |
| `CLOCK_ANOMALY`          | 1 小时                                   | §6.2 异常时间提示                        |
| `QUOTA_DEFAULT`          | 500 MB（524,288,000 字节）               | §6.11                                    |
| `CLEAN_START` / `STOP`   | 70% / 60%                                | §6.11                                    |
| `MAINT_RESERVE`          | 6 MiB 与 50 个文档                       | §6.11                                    |
| `T_STEP`                 | 1 个月（30 天）                          | §6.11 清理水位每次推进                   |
| `QUOTA_RETRY`            | 10 分钟                                  | §6.11                                    |
| `REKEY_CATCHUP`          | 2 分钟                                   | §6.15 第 0 步                            |
| `REBUILD_BUDGET`         | 60 秒（`submit_with` 专用预算）          | §6.15 重建（R6-P2-02）                   |
| `REKEY_OLD_KEEP`         | 30 天                                    | §6.15 清理旧空间                         |
| `B_MAX_REFS`             | 256 个 B 对象                            | §5.12（R6-P2-03）                        |
| `MASK_AFTER`             | 10 分钟                                  | 配对码显示后自动遮住                     |

## 2. 标识与编码

### 2.1 机器号 `site`

- 整数 0～`MAX_SITE`。建空间的机器是 0，之后按名册的 `nextSite` 递增分配（§5.3），**永不复用**。
- 在 rev 里编码成 8 位小写 hex（`00000001`）；在流 ID、界面与编号里写十进制（`S1`）。

### 2.2 化身 `inc` 与流

- `inc`：宿主进程每次启动生成的 64 位随机数，编码成 16 位小写 hex。取自操作系统随机源（与 `crypto.rs` 的 `random_bytes` 相同）。
- **流** = （项目或知识库, `site`, `inc`）。流 ID 字符串 `"{site:04}.{inc}"`，例：`0001.9f3c2a7b10e4d5c6`。项目与知识库各自一组流，ID 只在组内唯一。
- **流序号 `q`**：流内从 1 连续递增，上限 `MAX_Q`。只在流真的有事务要上传时才创建流（ADR §9「流只在真的有数据时登记」）。

### 2.3 HLC

- 64 位无符号整数：高 48 位是 Unix 毫秒，低 16 位是计数。按无符号整数比较。
- 本机写事务开始 flush（§6.1）时分配一次：`hlc = max(hlc_last + 1, phys << 16)`，`phys` 按 §2.4 取。**同一个 SQLite 写事务里只分配一次**，事务内多次 flush 共用它。与事务一起持久化在 `sync_space.hlc`（§3.1）。
- 应用别的机器的事务：`hlc_last = max(hlc_last, tx.hlc)`，没有上限。
- `phys` 超出 48 位（`phys >= 2^48`）时拒绝这次时间来源，回退本机时钟；本机时钟本身超出 48 位时报内部错误（约公元 10889 年，不会发生）。计数部分 +1 溢出时自然进位到毫秒部分。
- 编码：16 位小写 hex，定宽。

### 2.4 物理时间来源

连接器维护一个时间来源状态：

```text
samples: 最近 CLOCK_SAMPLES 个合法样本 (relay_ms, local_wall_ms, local_mono_ns)
合法样本：响应 Date 头能按 RFC 9110 IMF-fixdate 解析，|relay_ms − local_wall_ms| ≤ 1 年
skew = median(relay_ms − local_wall_ms)               // 偶数个取较小的中位数
anchor = 最近一个样本
phys() =
  if samples 为空 或 anchor 超过 CLOCK_SAMPLE_TTL 或 进程重启后尚无新样本:
      local_wall_ms                                     // 来源 LOCAL
  elif |skew| ≤ 2 分钟:
      local_wall_ms                                     // 来源 LOCAL
  else:
      anchor.relay_ms + (now_mono_ns − anchor.local_mono_ns) / 1e6   // 来源 RELAY
```

- 所有运算用带溢出检查的 `i128`；任何一步溢出或结果为负，本次按 `LOCAL` 处理。
- 每个本机事务把时间来源（`LOCAL` / `RELAY`）记在 `sync_outbox.time_source`，设置页可查。
- 「当前中继时间」（领取有效性用，§6.12）= `local_wall_ms + skew`；没有合法样本时等于 `local_wall_ms`。

### 2.5 rev

- **rev = (hlc, site, digest)**，按三元组数值比较。
- 编码：`<hlc 16 hex>.<site 8 hex>.<digest 64 hex>`，共 90 个字符。定宽保证**字符串字典序与数值序相同**；实现可以直接比较字符串，测试要有「S10 与 S2」「hlc 进位」的向量。
- `base`：写入时本机该单元的原始头版本 rev；新建为 `null`。
- `cr`（创建版本）：可编号单元第一次写入时的 rev，之后每个版本原样携带，不变（§6.7）。

### 2.6 规范化 JSON 与摘要

- **规范化**：按 RFC 8785（JCS）。对象键按 UTF-16 码元排序；字符串按 JCS 转义；数字按 ECMAScript `Number.prototype.toString`（JCS §3.2.2.3）。不得出现 NaN、±∞。
- Rust 实现不得直接用 `serde_json` 的 f64 输出（`1.0` 会写成 `1.0`，JCS 要求 `1`）。WI-06 提供 `jcs::to_vec`，并带向量：`1.0→1`、`0.1→0.1`、`-0.0→0`、`1e21→1e+21`、`1e-7→1e-7`、`123456789012345680000→123456789012345680000`、字符串里的 `U+2028`、代理对。
- **单元摘要** `digest = SHA-256(JCS({"t": 单元类型, "id": 单元身份, "d": 0 或 1, "v": 镜像或 null}))`，`d = 1` 表示删除（此时 `v` 为 null）。**不含** `base`、`cr`、`hlc`、`site`。
- **检查项内容摘要**（评审绑定，ADR §2.5）：`ck_digest(K) = hex(SHA-256(JCS({"evidence_required": K.evidence_required, "kind": K.kind, "title": K.title, "weight": K.weight})))`，64 位小写 hex。`review_requests.parent_checklist_digest` 存的就是它。
- 镜像里列值的类型：TEXT → 字符串；INTEGER → JSON 整数；REAL → JSON 数字；NULL → `null`。`*_json` 列**按存储的原文作为字符串**放进镜像，不解析、不重排，所以同一行的摘要稳定。布尔列（SQLite 里的 0/1）保持整数。

### 2.7 单元身份

- 单元类型是 §4 表里的短代码（如 `wis`）。
- 单元身份是一个 JSON 值：单列主键是字符串（行 `id`）；自然键是数组（关系边 `[source_id, target_id, relation_type]`）；知识条目是 slug 字符串。项目内的单元身份**不含** `project_id`，项目由流所在的组决定。
- 单元键（本机索引与日志用）`unit_key = t + "|" + JCS(id)`，例：`wis|"01J…"`、`rel|["01A…","01B…","BLOCKS"]`。

### 2.8 文档键

`<D>` = `atm2/<spaceId>`，`spaceId` 是 12 个随机字节的小写 hex（24 位，与手机空间同一格式，`sync-protocol/src/keys.rs:31-34`）。全部键满足中继的 `^[A-Za-z0-9_./-]{1,200}$`（`apps/relay/src/documents.ts:12`）。

| 键                               | 例                                       | 最长 |
| -------------------------------- | ---------------------------------------- | ---- |
| `<D>/roster`                     | `atm2/0123…ab/roster`                    | 36   |
| `<D>/dev/<deviceId>`             | `atm2/…/dev/pc-0123456789ab`             | 49   |
| `<D>/code/<C>`                   | `C` = 20 hex                             | 55   |
| `<D>/revoked`、`<D>/moved/<n>`   | `n` 十进制 site                          | 40   |
| `<D>/p/<P>/m`                    | `P` = 20 hex                             | 54   |
| `<D>/p/<P>/cm`                   |                                          | 55   |
| `<D>/p/<P>/k/<E>`                | `E` = 20 hex                             | 75   |
| `<D>/p/<P>/b/<stream>/<q0>`      | `q0` 16 位十进制补零                     | 93   |
| `<D>/p/<P>/g/<stream>/<q0>-<q1>` |                                          | 110  |
| `<D>/p/<P>/c/<A>`                | `A` = 32 hex（内容地址，§2.9）           | 87   |
| `<D>/p/<P>/o/<A>`                | 大镜像                                   | 87   |
| `<D>/kb/…`                       | 同项目的 `m` 以外各键，`p/<P>` 换成 `kb` | 更短 |
| 分片 `<逻辑键>.<d>.<i>`          | `d` 16 hex，`i` 1～47                    | 130  |

最长 130 个字符，留 70 的余量。

### 2.9 哈希名

全部用机器空间的 `names` 钥（§5.1）做 HMAC-SHA256，取 hex 前若干位：

| 名  | 输入                                   | 位数 |
| --- | -------------------------------------- | ---- |
| kid | `"kid"`                                | 8    |
| `P` | `"project:" + project_id`（不是代码）  | 20   |
| `C` | `"code:" + 项目代码`                   | 20   |
| `E` | `"item:" + project_id + ":" + 任务 id` | 20   |
| `A` | `"obj:" + hex(SHA-256(对象明文))`      | 32   |

`P` 用项目 ID 而不是代码：同步中代码不允许改（ADR §1.1），但同代码不同 ID 的项目合并前后要能区分（ADR §5.2）。

### 2.10 编号

- 原机器（项目的 `home_site`）条目 `local_no = n`；机器 `s` 的条目 `local_no = (s + 1) × NO_SEGMENT + n`，`1 ≤ n ≤ NO_MAX_IN_SEGMENT`。
- 拆分：`local_no < NO_SEGMENT` → `(home, n)`；否则 `s = local_no / NO_SEGMENT − 1`、`n = local_no % NO_SEGMENT`。`s > MAX_SITE` 或 `n = 0` 是数据错误。
- 计数器名：原机器沿用现有名（`work_item`、`record`、`blocker`、`objective`、`milestone`、`review_request`、`review_submission`，见 `store/src/events.rs:180` 的调用方）；机器 `s` 用 `<名>@s<s>`，`next_value` 存的是 `n`，取号时加上段基数。
- 输出格式由 `ProjectKeys`（§6.7.4）决定；`domain/src/keys.rs:19-43` 的格式化函数只在 `ProjectKeys` 内部使用。

## 3. 数据模型

全部新表与新列在一个迁移 `0002_multi_device_sync.sql` 里（现在只有 `0001`，迁移表见 `store/src/lib.rs:120-135`）。迁移**不得**修改任何复制列的值。已有的 `sync_state`、`sync_processed`、`sync_published`（`0001_schema_v1.sql:538-550`）属于手机同步，不改、不复用。

### 3.1 新表

```sql
-- 本机在机器空间里的身份。没有加入任何空间时没有这一行。秘密（空间密钥、中继 token）不进库（DPAPI 文件，ADR-017）。
CREATE TABLE sync_space (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  space_id TEXT NOT NULL, device_id TEXT NOT NULL, site INTEGER NOT NULL,
  inc TEXT NOT NULL,                -- 本次运行的化身，启动时改写
  level INTEGER NOT NULL,           -- 当前空间协议等级
  hlc TEXT NOT NULL,                -- §2.3，16 hex
  state TEXT NOT NULL CHECK (state IN ('ACTIVE','PAUSED','REVOKED','REKEYING')),
  joined_at TEXT NOT NULL
);

-- 每个项目（project_id = '' 表示知识库）在空间里的状态。
CREATE TABLE sync_projects (
  project_id TEXT PRIMARY KEY,
  p_hash TEXT NOT NULL,             -- §2.9 P；知识库为 'kb'
  state TEXT NOT NULL CHECK (state IN ('ACTIVE','PAUSED','LEFT','RECONCILING','DETACHED','REKEY_CUT')),
  cm_revision INTEGER NOT NULL DEFAULT 0,   -- 最近读到的清单中继修订号
  cm_gen INTEGER NOT NULL DEFAULT 0,        -- 清单世代
  policy_gen INTEGER NOT NULL DEFAULT 0,    -- 范围策略世代
  history_floor_ms INTEGER NOT NULL DEFAULT 0,  -- 清单里的清理水位 T
  last_seen_relay_at TEXT
);

-- 触发器只看这张小表：行存在 = 该项目该范围正在捕获。
CREATE TABLE sync_scope (
  project_id TEXT NOT NULL, scope TEXT NOT NULL CHECK (scope IN ('base','records','kb','sessions')),
  PRIMARY KEY (project_id, scope)
) WITHOUT ROWID;

-- 应用远端数据时在同一事务里插入、提交前删除。必须在 main 库：触发器不能引用 temp 库的表。
CREATE TABLE sync_applying (singleton INTEGER PRIMARY KEY CHECK (singleton = 1));

-- 触发器标脏。普通 rowid 表、不设唯一约束（触发器里不用 UPSERT），flush 自己去重。
CREATE TABLE sync_dirty (project_id TEXT NOT NULL, unit_type TEXT NOT NULL, unit_id TEXT NOT NULL);

-- 本机发布过或收到过的单元（引用闭包用）。
CREATE TABLE sync_known (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL, PRIMARY KEY (project_id, unit_key)
) WITHOUT ROWID;

-- 发件表：一个 SQLite 写事务至多一行（同事务多次 flush 合并进同一行）。
CREATE TABLE sync_outbox (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id TEXT NOT NULL, hlc TEXT NOT NULL, time_source TEXT NOT NULL CHECK (time_source IN ('LOCAL','RELAY')),
  tx_json TEXT NOT NULL,            -- §5.8 事务记录，不含 q
  stream TEXT, q INTEGER,           -- 编入流以后才有；启动时未确认的会重编（§6.14）
  state TEXT NOT NULL CHECK (state IN ('PENDING','UPLOADED','QUARANTINED')),
  covered_at TEXT,                  -- 被清单覆盖的时间（中继时间）
  created_at TEXT NOT NULL
);
CREATE INDEX ix_sync_outbox_pending ON sync_outbox(project_id, state, seq);

-- 收件：已接收的事务原文；暂存的事务留在这里。
CREATE TABLE sync_inbox (
  project_id TEXT NOT NULL, stream TEXT NOT NULL, q INTEGER NOT NULL,
  hlc TEXT NOT NULL, tx_json TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('RECEIVED','STAGED','APPLIED')),
  stage_reason TEXT CHECK (stage_reason IN ('FK','BASELINE','LEVEL','NUMBER')),
  missing_json TEXT,                -- 缺什么（单元键、引用它的条目、被占的编号）
  first_seen TEXT NOT NULL, last_try TEXT,
  PRIMARY KEY (project_id, stream, q)
) WITHOUT ROWID;

-- 每条流的水位与例外（ADR §2.3 的四种进度里的前三种）。
CREATE TABLE sync_streams (
  project_id TEXT NOT NULL, stream TEXT NOT NULL,
  received_q INTEGER NOT NULL DEFAULT 0,  -- 连续已接收前缀
  applied_q INTEGER NOT NULL DEFAULT 0,   -- 连续已应用前缀
  PRIMARY KEY (project_id, stream)
) WITHOUT ROWID;
CREATE TABLE sync_applied_extra (       -- 前缀之外已应用的 q（例外）
  project_id TEXT NOT NULL, stream TEXT NOT NULL, q INTEGER NOT NULL,
  PRIMARY KEY (project_id, stream, q)
) WITHOUT ROWID;

-- 原始头版本（投影的输入）与单元元数据。
CREATE TABLE sync_heads (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  rev TEXT NOT NULL, base TEXT, cr TEXT,
  deleted INTEGER NOT NULL DEFAULT 0, mirror_json TEXT,   -- JCS 文本；deleted = 1 时为 NULL
  PRIMARY KEY (project_id, unit_key)
) WITHOUT ROWID;

-- 近 180 天见过的版本元数据（冲突判定，§6.4）。
CREATE TABLE sync_versions (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL, rev TEXT NOT NULL, base TEXT,
  seen_at_ms INTEGER NOT NULL,
  PRIMARY KEY (project_id, unit_key, rev)
) WITHOUT ROWID;
CREATE INDEX ix_sync_versions_base ON sync_versions(project_id, unit_key, base);

CREATE TABLE sync_conflicts (
  id TEXT PRIMARY KEY,              -- §6.4 冲突 ID
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  lost_rev TEXT NOT NULL, won_rev TEXT NOT NULL,
  lost_json TEXT,                   -- 被覆盖版本的镜像；删除为 NULL
  source TEXT NOT NULL CHECK (source IN ('MERGE','REJOIN','REKEY','QUARANTINE')),
  detected_at_ms INTEGER NOT NULL, lost_hlc_ms INTEGER NOT NULL
);
CREATE INDEX ix_sync_conflicts_unit ON sync_conflicts(project_id, unit_key, detected_at_ms DESC);

-- 只增单元 ack、ali 的本机物化（§4）。
CREATE TABLE sync_conflict_acks (project_id TEXT NOT NULL, conflict_id TEXT NOT NULL, PRIMARY KEY (project_id, conflict_id)) WITHOUT ROWID;
CREATE TABLE sync_aliases (
  project_id TEXT NOT NULL, old_key TEXT NOT NULL, entity_type TEXT NOT NULL, entity_id TEXT NOT NULL,
  origin_site INTEGER NOT NULL, merged_at TEXT NOT NULL,
  src TEXT NOT NULL CHECK (src IN ('MERGE','RENUMBER')),   -- §6.7.2：只有 MERGE 参与歧义
  PRIMARY KEY (project_id, old_key, entity_id)
) WITHOUT ROWID;

-- 重新加入与换钥的切面。
CREATE TABLE sync_reconcile (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  cut_json TEXT, cut_deleted INTEGER NOT NULL DEFAULT 0,
  cloud_rev TEXT, state TEXT NOT NULL CHECK (state IN ('PENDING','TOUCHED','DONE')),
  PRIMARY KEY (project_id, unit_key)
) WITHOUT ROWID;
CREATE TABLE sync_quarantine (
  project_id TEXT NOT NULL, outbox_seq INTEGER NOT NULL, tx_json TEXT NOT NULL, quarantined_at TEXT NOT NULL,
  PRIMARY KEY (project_id, outbox_seq)
) WITHOUT ROWID;

-- 范围关闭时记下的同步基线（ADR §8），不受 180 天清理影响。
CREATE TABLE sync_scope_baseline (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL, rev TEXT NOT NULL, digest TEXT NOT NULL,
  PRIMARY KEY (project_id, unit_key)
) WITHOUT ROWID;

-- 「会话与时间线」打开时回填的历史事件，只供时间线展示，不进 events。
CREATE TABLE sync_history_events (
  project_id TEXT NOT NULL, event_id TEXT NOT NULL, hlc TEXT NOT NULL, event_json TEXT NOT NULL,
  PRIMARY KEY (project_id, event_id)
) WITHOUT ROWID;

-- 本机写过的领取文档（§6.12）。
CREATE TABLE sync_claims (
  project_id TEXT NOT NULL, work_item_id TEXT NOT NULL,
  doc_revision INTEGER,             -- 本机最后一次写入得到的中继修订号
  state TEXT NOT NULL CHECK (state IN ('HELD','UNCONFIRMED','RELEASING')),
  session_id TEXT, op_id TEXT, updated_at TEXT NOT NULL,
  PRIMARY KEY (project_id, work_item_id)
) WITHOUT ROWID;

-- 换钥日志（发起方与保留机器各自一份，§6.15）。
CREATE TABLE sync_rekey (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  role TEXT NOT NULL CHECK (role IN ('INITIATOR','RETAINED')),
  step TEXT NOT NULL, old_space_id TEXT NOT NULL, new_space_id TEXT,
  revoked_site INTEGER NOT NULL, b_json TEXT,   -- 发起方：本机冻结时的 B（§6.15.2）
  started_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
-- 发起方冻结时的快照（§6.15.1 第 1 步），写完新空间后删除。
CREATE TABLE sync_rekey_snapshot (
  project_id TEXT NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('head','act','row','conf','vers','hev')),
  key TEXT NOT NULL, json TEXT NOT NULL,
  PRIMARY KEY (project_id, kind, key)
) WITHOUT ROWID;
```

### 3.2 新列

| 表                | 列                        | 类型与默认     | 用途                                                                     |
| ----------------- | ------------------------- | -------------- | ------------------------------------------------------------------------ |
| `projects`        | `home_site`               | `INTEGER` NULL | 原机器号；NULL = 从未同步                                                |
| `work_items`      | `assigned_site`           | `INTEGER` NULL | 指派到某台机器（ADR §3.4，状态组）                                       |
| `agent_sessions`  | `origin_site`             | `INTEGER` NULL | 创建会话的机器；NULL = 本机（ADR §3.6）                                  |
| `review_requests` | `parent_checklist_digest` | `TEXT` NULL    | §2.6 `ck_digest`；NULL 只出现在迁移前建的请求，按旧的本机 `version` 校验 |

### 3.3 触发器

由 WI-02 的生成器从 §4 的列表生成，**禁止手写**。每个复制表 `T`、每个单元类型 `u`（一张表可能对应多个单元，如 `work_items` 对应 `wic`、`wis`、`wia`），生成三个触发器：

```sql
CREATE TRIGGER sync_d_<u>_ai AFTER INSERT ON <T>
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
 AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = <范围表达式(NEW)>)
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, '<u>', <身份表达式(NEW)>); END;

CREATE TRIGGER sync_d_<u>_au AFTER UPDATE OF <u 的复制列> ON <T>
WHEN (OLD.c1 IS NOT NEW.c1 OR OLD.c2 IS NOT NEW.c2 OR …)
 AND NOT EXISTS (SELECT 1 FROM sync_applying)
 AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = <范围表达式(NEW)>)
BEGIN INSERT INTO sync_dirty … VALUES (NEW.project_id, '<u>', <身份表达式(NEW)>); END;

CREATE TRIGGER sync_d_<u>_ad AFTER DELETE ON <T>  -- 只有会被硬删的表（rel，§4）生成
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
 AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = OLD.project_id AND s.scope = <范围表达式(OLD)>)
BEGIN INSERT INTO sync_dirty … VALUES (OLD.project_id, '<u>', <身份表达式(OLD)>); END;
```

- `<范围表达式>` 是 §4 表「范围」列的 SQL 写法，例如记录：`CASE WHEN NEW.scope = 'REVIEW_AUDIT' THEN 'base' ELSE 'records' END`。知识库用 `''` 作 `project_id`。
- `<身份表达式>` 产出 §2.7 的 `JCS(id)` 文本：单列主键是 `json_quote(NEW.id)`；自然键是 `json_array(NEW.source_id, NEW.target_id, NEW.relation_type)`（SQLite 的 `json_array` 输出与 JCS 对纯字符串数组一致，WI-02 用向量核对）。
- 守卫②（ADR §14）：§4 列出的每张表、每个复制列都有触发器；列表外的列没有。

### 3.4 连接钩子

store 每打开一个读写连接就注册（`rusqlite` 的 `hooks` 特性已开，`store/Cargo.toml:12`）：

```text
conn_flag: Cell<bool>                // 只属于这个连接
update_hook(op, db, table, rowid):   if table == "sync_dirty" && op == INSERT: conn_flag = true
rollback_hook():                     conn_flag = false
commit_hook() -> bool:               if conn_flag { conn_flag = false; return true /* 否决提交 */ } else false
sync::flush 成功后:                   conn_flag = false
```

钩子里不得执行 SQL。验收：「标脏后回滚 → 下一笔无同步变化的事务提交成功」。

## 4. 同步单元逐列清单

「合并」：**L** = 取 rev 较大的版本（整个镜像）；**M** = 每列取最大（字符串按字典序，NULL 最小）；**A** = 只增集合，按身份去重。「范围」：`base` = 任务与进度（必选），`records`、`kb`、`sessions` 见 ADR §8。未列出的列一律不复制，守卫核对。

| 代码   | 表                    | 身份                                    | 合并 | 复制列                                                                                                                                                                                                                                                                | 范围                                           | 物化要点                                                                             |
| ------ | --------------------- | --------------------------------------- | ---- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------- | ------------------------------------------------------------------------------------ |
| `prj`  | `projects`            | `id`                                    | L    | `name`、`description`                                                                                                                                                                                                                                                 | base                                           | 本机行由订阅建（§6.14.1），只更新这两列                                              |
| `obj`  | `objectives`          | `id`                                    | L    | `local_no`、`title`、`description`、`definition_of_done_json`、`status`、`weight`、`created_at`                                                                                                                                                                       | base                                           | 可编号（`objective`）                                                                |
| `ms`   | `milestones`          | `id`                                    | L    | `local_no`、`objective_id`、`title`、`description`、`planned_start_date`、`target_date`、`status`、`weight`、`sort_key`、`created_at`                                                                                                                                 | base                                           | 可编号（`milestone`）                                                                |
| `wic`  | `work_items` 内容组   | `id`                                    | L    | `local_no`、`parent_id`、`objective_id`、`milestone_id`、`type`、`title`、`description`、`acceptance_json`、`priority`、`sort_key`、`target_date`、`weight`、`verification_required`、`source_quick_id`、`created_by_agent_id`、`created_by_session_id`、`created_at` | base                                           | 可编号（`work_item`）。新建行时状态组列取 `wis` 头版本，没有就整事务暂存             |
| `wis`  | `work_items` 状态组   | `id`                                    | L    | `status`、`phase`、`waiting_on`、`started_at`、`completed_at`、`assignee_agent_id`、`claimed_by_session_id`、`claim_lease_until`、`reported_progress`、`blocked_reason`、`waiting_for`、`cancel_reason`、`duplicate_of_id`、`superseded_by_id`、`assigned_site`       | base                                           | 本机行存投影后的值（§6.5）                                                           |
| `wia`  | `work_items` 活动时间 | `id`                                    | M    | `ever_claimed_at`、`last_started_at`、`last_session_closed_at`、`last_evidence_at`                                                                                                                                                                                    | base                                           | 没有 rev 竞争，不产生冲突                                                            |
| `ck`   | `checklist_items`     | `id`                                    | L    | `work_item_id`、`title`、`kind`、`status`、`weight`、`evidence_required`、`evidence_json`、`created_at`                                                                                                                                                               | base                                           | —                                                                                    |
| `rel`  | `work_item_relations` | `[source_id, target_id, relation_type]` | L    | `created_at`                                                                                                                                                                                                                                                          | base                                           | 删除是墓碑（`d = 1`）；唯一会被硬删的表（`service/src/work/patch.rs:1263`、`:1304`） |
| `blk`  | `blockers`            | `id`                                    | L    | `local_no`、`work_item_id`、`severity`、`title`、`detail`、`waiting_for`、`status`、`actor`、`created_at`、`resolved_at`                                                                                                                                              | base                                           | 可编号（`blocker`）                                                                  |
| `pu`   | `progress_updates`    | `id`                                    | A    | 全部列（`project_id` 除外）                                                                                                                                                                                                                                           | base                                           | 已存在就跳过                                                                         |
| `rr`   | `review_requests`     | `id`                                    | A    | `review_work_item_id`、`parent_work_item_id`、`parent_checklist_id`、`parent_checklist_digest`、`expected_candidate_hashes_json`、`created_by_agent_id`、`created_by_session_id`、`created_at`、`op_id`                                                               | base                                           | `local_no` 不在这里，在 `rrn`；新建时与 `rrn` 同一事务，物化时两者一起插入           |
| `rrn`  | `review_requests`     | `id`                                    | L    | `local_no`                                                                                                                                                                                                                                                            | base                                           | 编号单元（ADR §1.1 表下），可编号（`review_request`）                                |
| `rs`   | `review_submissions`  | **`request_id`**                        | L    | `id`、`local_no`、`verdict`、`reviewed_hashes_json`、`evidence_json`、`record_id`、`reviewer_agent_id`、`reviewer_session_id`、`created_at`、`op_id`                                                                                                                  | base                                           | 见下方「评审提交」；可编号（`review_submission`）                                    |
| `rec`  | `records`             | `id`                                    | L    | `local_no`、`kind`、`title`、`summary`、`detail`、`importance`、`status`、`supersedes_id`、`scope`、`work_item_id`、`actor`、`created_at`、`source_type`、`source_actor_id`、`source_session_id`、`source_ref`、`topic`、`subject_key`、`op_id`                       | `scope = 'REVIEW_AUDIT'` 为 base，其余 records | 可编号（`record`，D 与 R 共用）                                                      |
| `agt`  | `agents`              | `id`（Agent 名）                        | L    | `display_name`、`client_kind`、`capabilities_json`、`created_at`                                                                                                                                                                                                      | base（被引用时补发）                           | —                                                                                    |
| `ses`  | `agent_sessions` 存根 | `id`                                    | L    | `agent_id`、`role`、`origin_site`、`started_at`、`closed_at`                                                                                                                                                                                                          | base                                           | 只由 `origin_site` 那台机器写。见下方「会话」                                        |
| `sesx` | `agent_sessions` 其余 | `id`                                    | L    | `parent_session_id`、`thread_id`、`cwd`、`git_branch`、`work_state`、`current_work_item_id`、`predecessor_session_id`、`retirement_reason`、`close_reason`                                                                                                            | sessions                                       | 同上                                                                                 |
| `ho`   | `handoffs`            | `id`                                    | L    | `work_item_id`、`from_session_id`、`to_agent_id`、`to_session_id`、`summary`、`next_action`、`created_at`、`acknowledged_at`、`ack_by_session`                                                                                                                        | sessions                                       | `checkpoint_sequence` 物化时填本机当前项目序号                                       |
| `pup`  | `project_updates`     | `id`                                    | L    | `health`、`summary`、`completed_json`、`risks_json`、`next_json`、`status`、`actor`、`published_at`、`created_at`、`op_id`、`evidence_json`、`session_id`                                                                                                             | sessions                                       | `from_sequence`、`to_sequence` 填本机当前值                                          |
| `kb`   | 知识条目              | slug                                    | L    | `{snapshot, archived}`，`snapshot` 是头修订的 snapshot 去掉 `id`、`revision`、`revisionId`，另加 `origin_id`                                                                                                                                                          | kb                                             | 见下方「知识」                                                                       |
| `ack`  | 冲突确认              | 冲突 ID                                 | A    | —                                                                                                                                                                                                                                                                     | base                                           | `sync_conflict_acks`                                                                 |
| `ali`  | 改号对照              | `[old_key, entity_id]`                  | A    | `entity_type`、`origin_site`、`merged_at`、`src`                                                                                                                                                                                                                      | base                                           | `sync_aliases`                                                                       |

`version`、`updated_at`、`computed_progress`、`progress_source`、`heartbeat_at`、git 细节、`client_identity`、`connection_state`、`checkpoint_sequence`、各 `*_version` 展示列都不复制。

**评审提交（澄清 ADR §1.1 与 §2.5）**：`review_submissions` 有 `UNIQUE (project_id, request_id)`（`0001_schema_v1.sql:429`），本机一个请求只能有一条提交行，所以 ADR 说的「同一请求多条提交」不能作为只增集合物化。规则是：`rs` 以 `request_id` 为身份、取 rev 较大的版本，这就是「生效提交」；较小的那条进冲突历史（`sync_conflicts`）。物化时，如果胜出版本的 `id` 与本机行不同，在 `sync_applying` 下删除旧行、插入新行（没有别的表引用 `review_submissions`）。败方提交的审计记录（`records`，`scope = 'REVIEW_AUDIT'`）照常保留；「未生效」是派生标记：一条审计记录被某个 `rs` 版本引用、但不被它的头版本引用。`rs` 的 `local_no` 在镜像里，改号是对 `rs` 的普通写入，不需要编号单元。

**会话**：镜像里的 `origin_site` 取本机行的值，本机行为 NULL（本机会话）时写本机的 site；物化时 `origin_site` 等于本机 site 就存 NULL（重新加入、换钥重建后自己的会话回到本机，仍算本机会话）。存根 `ses` 与其余列 `sesx` 分成两个单元，「会话与时间线」关着时只发存根，打开时再发 `sesx`，两者都取较新，互不覆盖。在别的机器上物化时，不复制的 NOT NULL 列取：`work_state` = `sesx` 有值时取它，否则 `'IDLE'`；`connection_state` = `closed_at` 非空时 `'CLOSED'`，否则 `'ONLINE'`；`updated_at` = `closed_at` 或 `started_at`；`git_available = 0`。别机会话的在线状态以设备文档为准（ADR §3.6），**所有**把 `connection_state` 当本机事实的地方都必须加 `origin_site IS NULL` 过滤。WI-05 逐一核对的已知位置：`session.rs:699`、`:765`、`:1594`、`:1988`、`rebind.rs:69`、`read/reconcile.rs:362`、`:372`、`read/scope.rs:75`、`read/brief.rs:1315`、`work/review.rs:419`。

**知识（澄清 ADR §1.1）**：

- 单元身份是 slug。物化时，本机没有这个 slug 的条目就新建，**条目 ID 优先用镜像里的 `origin_id`**（本机已有同 ID 时才另生成），所以在没有并发新建同一 slug 的情况下，各机器的条目 ID 相同，Agent 照抄的 ID 能用。
- 应用较新的版本：在本机追加一条修订并设为头；较旧的版本作为非头修订追加（ADR D6）。
- **知识库同步打开时，改已有条目的 slug 被拒绝**：返回 `VALIDATION_ERROR`，`details.reason: "SLUG_SYNCED"`，`fix`：「新建一个 slug 为 Y 的条目，再归档旧条目」。理由：slug 是单元身份，改 slug 等于删一个单元、建另一个，而知识修订不能删（`0001_schema_v1.sql:172-175`），删掉的 slug 在别的机器上无法与本机得到相同的可见状态。这是兼容合同「开启中」一行新增的一项（ADR §12）。

**引用闭包**（ADR §2.1）：flush 对每个镜像检查下列引用；目标单元不在 `sync_known` 时，把目标的当前镜像作为同一事务的 op 一起发出。

| 单元              | 引用                                                                                                                                |
| ----------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| `ms`              | `objective_id` → `obj`                                                                                                              |
| `wic`             | `parent_id` → `wic`、`objective_id` → `obj`、`milestone_id` → `ms`、`created_by_agent_id` → `agt`、`created_by_session_id` → `ses`  |
| `wis`             | `duplicate_of_id`、`superseded_by_id` → `wic`；`assignee_agent_id` → `agt`；`claimed_by_session_id` → `ses`                         |
| `ck`、`blk`、`pu` | `work_item_id` → `wic`                                                                                                              |
| `rel`             | `source_id`、`target_id` → `wic`                                                                                                    |
| `rr`              | `review_work_item_id`、`parent_work_item_id` → `wic`；`parent_checklist_id` → `ck`；`created_by_session_id` → `ses`；同事务带 `rrn` |
| `rs`              | `request_id` → `rr`；`record_id` → `rec`；`reviewer_session_id` → `ses`                                                             |
| `rec`             | `supersedes_id` → `rec`；`work_item_id` → `wic`                                                                                     |
| `ses`             | `agent_id` → `agt`                                                                                                                  |
| `sesx`            | `parent_session_id`、`predecessor_session_id` → `ses`；`current_work_item_id` → `wic`                                               |
| `ho`              | `work_item_id` → `wic`；`from_session_id`、`to_session_id`、`ack_by_session` → `ses`；`to_agent_id` → `agt`                         |
| `pup`             | `session_id` → `ses`                                                                                                                |

`wic` 被补发时，同时补发它的 `wis`（新建行需要两组）。闭包是递归的：补发的镜像同样检查引用。

**外键检查**（暂存判断，§6.2）用的就是这张表里有数据库外键的那些引用（`0001_schema_v1.sql` 里 `REFERENCES` 的列）；`assignee_agent_id`、`claimed_by_session_id` 没有数据库外键，缺了不暂存，投影按「会话未知」处理（§6.5）。

## 5. 线上格式

所有文档的 `data` 都是 §5.1 的加密信封；下面写的是**解密后的明文 JSON**。字段名短是为了省片数。每种文档的明文带 `"v": 1` 与 `"k": 种类`；读取方遇到 `v` 不认识时按 §6.17 处理，遇到同 `v` 下不认识的字段**保留**在 `x`（可变文档重写时原样带回），不报错。

### 5.1 密钥与信封 v2

- 空间密钥：32 个随机字节，base64url。派生与手机协议相同，只换 salt：`HKDF-SHA256(secret, salt = "atm-desk/v1", info = "aead" | "names", 32 字节)`（手机是 `atm-sync/v1`，`sync-protocol/src/crypto.rs:22`）。
- 加密：与手机协议相同（明文超过 1 KiB 先 raw deflate level 6，AES-256-GCM，12 字节随机 IV，AAD = 逻辑键的 UTF-8；`crypto.rs` 的 `seal_bytes`）。
- **信封 v2**（只在机器空间用）：第 0 片在逻辑键本身，是提交点，`{"v":2,"kid","iv","z","n","d","c"}`，字段含义同 v1（`sync-protocol/src/envelope.rs:20-45`）；第 i 片（1 ≤ i < n）在 **`<逻辑键>.<d>.<i>`**，内容 `{"v":2,"d","i","c"}`。`d` = hex(SHA-256(完整密文)) 前 16 位。
  - 与 v1 的唯一区别是分片键带 `d`：竞争同一逻辑键的两个写者各写各的分片，不会互相覆盖（ADR §7.2）。
  - 写入：先写全部 `i ≥ 1` 的分片（CAS 0），最后写第 0 片（不可变对象 CAS 0；可变文档按修订号 CAS）。读取：读第 0 片 → 按它的 `d` 读分片；读不到或 `d` 不符 → `OBJECT_INCOMPLETE`，稍后重读。
  - 可变文档必须是单片（`n = 1`），不会有分片。不可变对象最多 `MAX_PARTS_OBJECT` 片，**以封装后的片数为准**，写入方封装后检查，超了按各对象的拆分规则拆小。
- 中继 `data` 上限 256 KiB（`apps/relay/src/limits.ts:31-32`），一片 160,000 字符的信封远在其下。

### 5.2 配对码 `atmd1:`

`atmd1:` + base64url(UTF-8(JSON))，字段按下面的顺序写（与手机的 `pairing.rs` 同一写法）：

```json
{
  "v": 1,
  "u": "https://relay.example.com",
  "a": "atm-desk",
  "t": "<中继 token>",
  "s": "<spaceId>",
  "k": "<b64url 空间密钥>",
  "n": "台式机",
  "x": 1765400000000
}
```

- `x` 是过期时间（Unix 毫秒，生成时 + `PAIRING_TTL`）。过期返回 `PAIRING_CODE_EXPIRED`；它只防误用旧码，不是安全边界（ADR §10）。
- **严格**：多出或缺少字段、`v ≠ 1` 一律 `PAIRING_CODE_INVALID`。电脑的手机入口只收 `atm1:`，多机入口只收 `atmd1:`，收到另一种时返回 `PAIRING_CODE_WRONG_PURPOSE`（界面写明「这是手机配对码」或反之）。旧手机解析器遇到 `atmd1:` 在前缀检查就拒绝（`packages/sync-protocol/src/pairing.ts:57`）。
- 中继地址规范化沿用 `normalize_relay_url`（`sync-protocol/src/pairing.rs:18-40`）。

### 5.3 名册 `<D>/roster`

可变，单片，严格 CAS。

```json
{
  "v": 1,
  "k": "roster",
  "level": 1,
  "nextSite": 3,
  "sites": [
    {
      "site": 0,
      "dev": "pc-0123456789ab",
      "name": "台式机",
      "min": 1,
      "max": 1,
      "app": "3.4.0",
      "inc": "9f3c2a7b10e4d5c6",
      "joined": "2026-12-10T08:00:00.000Z"
    },
    {
      "site": 1,
      "dev": "pc-…",
      "name": "笔记本",
      "min": 1,
      "max": 1,
      "app": "3.4.0",
      "inc": "…",
      "joined": "…",
      "revoked": "2026-12-20T…"
    }
  ]
}
```

- `nextSite` 只增；新机器在一次 CAS 里取 `site = nextSite`、写 `nextSite + 1`、登记自己并按 §6.17 选定 `level`。`nextSite > MAX_SITE` 时拒绝加入（`ROSTER_FULL`）。
- `sites` 最多 `ROSTER_MAX_ENTRIES` 条（含已撤销的）。满了拒绝加入，提示换钥（换钥时新空间的名册只带未撤销的机器，§6.15）。
- `name` 1～32 个字符，同一名册里不区分大小写唯一（`assign_to` 按名字找机器，ADR §3.4）。
- `inc` 是该机器当前进程的化身；进程启动时 CAS 改写（克隆检测，§6.14.3）。

### 5.4 设备文档 `<D>/dev/<deviceId>`

可变，单片，只由该机器写，每 `DEVICE_DOC_EVERY` 写一次（内容没变也写，用中继 `updated_at` 判断在线）。

```json
{
  "v": 1,
  "k": "dev",
  "site": 1,
  "inc": "…",
  "applied": { "<P>": { "0000.9f3c…": 120, "0001.77ab…": 45 } },
  "want": [{ "p": "<P>", "u": "wic|\"01J…\"" }]
}
```

- `applied`：本机每个已订阅项目（知识库的键是 `kb`）每条流的**连续已应用前缀**（§6.9 回收判断用）。
- `want`：「请求补发」（ADR §2.3 人工出口 2）。任何在线机器看到自己持有的单元被请求，就把它的当前镜像作为一次闭包补发（rev 不变，§6.1.4）。请求方收到后从 `want` 删除。最多 100 条，多出的不登记并提示。

### 5.5 代码占位 `<D>/code/<C>`

不可变（CAS 0）：`{"v":1,"k":"code","project":"<project_id>","code":"ATM"}`。发布项目时写；同代码已存在且 `project` 不同 → 合并或改名（ADR §5.2）。

### 5.6 项目清单 `<D>/p/<P>/m`

可变，单片：`{"v":1,"k":"m","id":"<project_id>","code":"ATM","home":0,"deleted":false}`。原机器 CAS 0 新建；之后只有「从云端删除项目」改 `deleted`。

### 5.7 检查点清单 `<D>/p/<P>/cm`（知识库：`<D>/kb/cm`）

可变，**单片**，严格 CAS。

```json
{
  "v": 1,
  "k": "cm",
  "gen": 42,
  "level": 1,
  "by": 1,
  "at": "2026-12-10T08:00:00.000Z",
  "cov": { "0000.9f3c2a7b10e4d5c6": { "p": 1200, "x": [1203, 1207] }, "0001.77ab…": { "p": 45 } },
  "parts": [{ "t": "wic", "pre": "", "a": "<A>", "h": "<sha256 明文 hex>", "n": 812, "b": 401233 }],
  "policy": { "gen": 3, "records": true, "sessions": false },
  "T": 1756684800000,
  "maxNo": { "0": { "work_item": 1290, "record": 77 }, "1": { "work_item": 14 } },
  "rekey": null
}
```

- `cov`：覆盖集合（§6.8 判断）。`x` 省略表示空；`x` 里的值严格大于 `p`、升序、不重复。
- `parts`：分区列表（§5.10），按 `(t, pre)` 排序且两两不重叠（一个前缀不得是另一个的前缀）。
- `policy`：范围策略与策略世代（ADR §8，N6）；知识库的 `cm` 没有这个字段。
- `T`：历史清理水位（Unix 毫秒，只前进，§6.11）。
- `maxNo`：各编号段已用的最大 `n`（键是十进制 site，值按计数器名），只增（§6.7）。
- `rekey`：换钥后新空间清单里的 B 引用（§5.12），切换完成后置 `null`。
- 大小：封装后必须是 1 片。写入方封装后发现超过 `MUTABLE_SOFT_RATIO`（12 万字符），下一次检查点优先做流退休（§6.9）；超过 1 片时拒绝发布并报 `CHECKPOINT_MANIFEST_FULL`（设置页提示，本机写入不受影响）。`rekey` 只放引用，B 本体不在清单里，所以 B 的大小不影响清单（R6-P2-03）。

### 5.8 事务记录与批 `<D>/p/<P>/b/<stream>/<q0>`

```json
{
  "v": 1,
  "k": "b",
  "s": "0001.77ab…",
  "from": 46,
  "to": 48,
  "txs": [
    {
      "q": 46,
      "hlc": "0193f5c2a1b20000",
      "ops": [
        {
          "t": "wic",
          "id": "01J…",
          "r": "<rev>",
          "b": "<rev>|null",
          "cr": "<rev>",
          "v": { "local_no": 2000012, "title": "…" }
        },
        { "t": "rel", "id": ["01A…", "01B…", "BLOCKS"], "r": "<rev>", "b": "<rev>", "d": 1 },
        { "t": "wia", "id": "01J…", "m": { "last_evidence_at": "2026-12-10T08:00:00.000Z" } },
        { "t": "pu", "id": "01K…", "a": { "work_item_id": "01J…", "summary": "…" } },
        { "t": "wic", "id": "01J…", "r": "<rev>", "b": null, "o": "<A>" }
      ],
      "ev": [
        {
          "id": "01K…",
          "type": "work.started",
          "actor_type": "AGENT",
          "actor_id": "codex",
          "session_id": "…",
          "aggregate_type": "WORK_ITEM",
          "aggregate_id": "01J…",
          "correlation_id": null,
          "payload": {},
          "created_at": "…",
          "op_id": "…"
        }
      ],
      "crit": [],
      "pv": 1
    }
  ]
}
```

- op 的形状由单元的合并方式决定：**L** 有 `r`、`b`，可编号单元有 `cr`，镜像在 `v`（或删除 `d: 1`，或大镜像引用 `o`，§5.11）；**M** 只有 `m`（列 → 值）；**A** 只有 `a`（整行）。
- `ev` 是本事务在写入方产生的 `events` 行，`id` 是写入方首次提交时生成的 ULID（`store/src/events.rs:88`、`:263-268`），重编进新化身的流时不变；`payload` 是解析后的 JSON，接收方写入时补 `"site"`。
- `pv`：写入方写这个事务时的空间协议等级；`crit`：这个事务用到的、高于等级 1 的必需能力名（等级 1 没有，恒为空）。
- 批的 `txs` 是同一条流里 `q` 连续的一段，`from`、`to` 是首尾。批**不可变**（CAS 0），封装后不超过 `MAX_PARTS_OBJECT` 片；一次上传的事务太多就拆成几个批。
- 单个事务封装后超过 `MAX_PARTS_OBJECT` 片：把其中最大的镜像外置成 `o/` 对象（§5.11），直到放得下；仍放不下（几千个单元的超大事务）就按单元拆成多个事务记录，**全部用同一个 `hlc`、连续的 `q`**，接收方照常各自应用，外键缺的暂存等其余部分。

### 5.9 段 `<D>/p/<P>/g/<stream>/<q0>-<q1>`

格式同批（`"k": "g"`），覆盖 `[q0, q1]` 且连续，由流的所属机器把若干批合并而成（§6.9）。明文目标 `SEGMENT_TARGET_BYTES`，上限同批。

### 5.10 检查点分区 `<D>/p/<P>/c/<A>`

不可变，内容寻址（`A` 见 §2.9）。

```json
{
  "v": 1,
  "k": "c",
  "t": "wic",
  "pre": "3",
  "heads": [{ "id": "01J…", "r": "<rev>", "b": "<rev>|null", "cr": "<rev>", "v": {} }],
  "acts": [{ "id": "01J…", "m": {} }],
  "rows": [{ "id": "01K…", "a": {} }],
  "conf": [
    {
      "cid": "…",
      "u": "wic|\"01J…\"",
      "lost": "<rev>",
      "won": "<rev>",
      "lv": {},
      "src": "MERGE",
      "at": 1765400000000
    }
  ],
  "vers": [{ "u": "wic|\"01J…\"", "r": "<rev>", "b": "<rev>|null" }],
  "hev": [{ "id": "01K…", "hlc": "…", "e": {} }]
}
```

- 一个分区只装一种东西：`t` 是单元类型（装 `heads` / `acts` / `rows`）或下列伪类型之一：`$conf`（冲突正文）、`$vers`（180 天内的版本元数据）、`$hev`（「会话与时间线」的历史事件）。
- **分区划分**：先按 `t` 分；每个 `t` 从 `pre = ""` 开始。分区明文超过 `PARTITION_TARGET_BYTES` 时，按「单元键的 SHA-256 hex」的下一位拆成 16 个子分区（`pre` 加一位），递归。分区明文小于目标的 1/8 且它的 16 个兄弟都存在时，下次换代合并回父分区。同一套规则在每台机器上得到相同的划分方式，但不要求不同机器的分区字节相同（内容寻址只为复用自己上一代的分区）。
- 冲突（`$conf`）、版本元数据（`$vers`）、历史事件（`$hev`）里早于清单 `T` 的条目在写分区时丢弃（§6.11）。
- 内容：每个单元的头版本（含墓碑）、活动时间的最大值、只增条目全集、冲突、180 天内版本元数据、历史事件。读取方加载分区等于把这些条目逐条应用（§6.8）。

### 5.11 大镜像 `<D>/p/<P>/o/<A>`

不可变，内容寻址。明文 `{"v":1,"k":"o","img": <镜像>}`。镜像明文超过 `LARGE_MIRROR_BYTES` 时，op 与分区里只放 `"o": "<A>"`，读取方再读这个对象。它被任一现存批、段、分区引用时不得删除；不再被引用的按分区的规则 7 天后删除。

### 5.12 B 对象（R6-P2-03）

B = 换钥发起方冻结时的已应用集合（§6.15.2），按项目分别存。

- 存放：新空间里每个项目一组**不可变的内容寻址对象** `<D'>/p/<P>/c/<A>`，明文 `{"v":1,"k":"B","cov":{ …同 §5.7 cov… }}`；一组里的对象按流 ID 升序切分，每个对象封装后不超过 `MAX_PARTS_OBJECT` 片。
- 引用：新空间该项目的清单 `rekey = {"from": "<旧 spaceId>", "revoked": 1, "parts": [ {"a": "<A>", "h": "<sha256>", "first": "<流 ID>", "last": "<流 ID>"} ]}`，`parts` 最多 `B_MAX_REFS` 个。
- **上限与预检**：B 的总上限 = `B_MAX_REFS × MAX_PARTS_OBJECT × PART_CHARS` 的封装后字符数（约 19.7 亿个字符，相当于数千万条流，实际不会到）。发起方在冻结事务之前先按封装后大小估算 B（流数 × 每条约 40 字节 + 例外数 × 8 字节，再加 10% 余量）；超过上限就拒绝开始撤销并提示 `REKEY_BOUNDARY_TOO_LARGE`，不做任何改动。**B 只能完整写出，不截断**；写出后读回校验摘要与条目数，不一致就重写。
- 生命周期：全部保留机器写了 `moved`、或满 `REKEY_OLD_KEEP` 后，任意一次检查点发布把 `rekey` 置空，这些对象随之按「不再被引用的分区」规则删除。
- B 不参与新空间的覆盖判断与回收（ADR §9.5 第 3 步）。

### 5.13 领取文档 `<D>/p/<P>/k/<E>`

可变，单片：`{"v":1,"k":"k","site":1,"inc":"…","session":"<session_id>","op":"<op_id>","hlc":"…"}`。有效性只看中继的 `updated_at`（§6.12）。

### 5.14 换钥标记

- `<D>/revoked`：`{"v":1,"k":"revoked","by":0,"site":1,"at":"…"}`，CAS 0，用旧密钥加密。它只是停止信号，内容不被信任（ADR §9.5 第 2 步）。
- `<D>/moved/<site>`：`{"v":1,"k":"moved","at":"…"}`，CAS 0。

## 6. 算法

伪代码里的 `tx` 都是一个 SQLite 写事务（`store/src/engine.rs:728-756` 的 `run_write`）；没有特别说明时用默认写预算（2 秒，`engine.rs:84`）。

### 6.1 本机写入：标脏、flush、投影、回执（R6-P2-01）

#### 6.1.1 事务内顺序

已订阅项目里的每个服务层写入，事务内的顺序固定为：

```text
① 业务 action 写业务行（含评审提交行等全部行）
② sync::flush(tx)            // 捕获 → 投影 → 进度重算，见 6.1.2
③ 读最终返回视图               // Work::view 等
④ 心跳续租（write.rs:549-551） → sync::flush(tx) 再一次
⑤ 序列化并保存幂等回执（write.rs:552-563）
⑥ 提交（engine.rs:756），commit_hook 兜底
```

- **读返回视图之前必须 flush**：`Work::view`（`service/src/work/core.rs:813`）及其他构造返回值的读取，先调 `sync::settle(tx)`（`sync_dirty` 非空就 flush，空就什么都不做）。所以只要 action 在读视图之后不再写业务行，③ 读到的就是投影后的最终值。
- 评审提交今天在 `finish()`（`review.rs:730`）之后才插入提交行（`:738`），并在插入之前读视图（`:733`）。WI-05 必须把提交行的插入移到读视图之前，或者在插入后重新 settle 并重读视图。
- **守卫**：④ 的第二次 flush 返回「投影或派生进度是否改变了任何行」。心跳只续租（`rebind.rs:251-256` 改 `claim_lease_until`），按 §6.5 不改变投影结果；如果第二次 flush 报告投影或进度有变化，说明 action 在读视图之后还写了会影响投影的行，**返回 `INTERNAL_ERROR` 并回滚**，不保存一份与提交状态不符的回执。这个守卫在所有构建里都开着；未订阅项目 `sync_dirty` 永远为空，不受影响。
- `commit_hook` 只兜底「忘了 flush」，不能用来改已经生成的回执。
- 未同步的项目照旧只走 `Work::finish()`（`core.rs:610-614`）的进度与搜索维护，不做投影。

#### 6.1.2 flush

```text
flush(tx):
  dirty = SELECT DISTINCT project_id, unit_type, unit_id FROM sync_dirty   // 含 §6.1.3 的事件标记
  if dirty 为空 且 本事务没有 touch: return Unchanged
  hlc = 本事务的 hlc（本事务第一次 flush 时按 §2.3 分配、写回 sync_space.hlc）
  rec = 本事务在 sync_outbox 里的那一行（第一次 flush 时插入，分配 stream 与 q；之后更新同一行）
  for (p, u, id) in dirty, 按 unit_key 排序:
    row = 本机该单元的当前行（读事务里的当前值，中间状态无关）
    case 合并方式(u):
      L: d = (row 不存在)                    // 只有 rel 会出现
         mirror = 复制列(row)
         dg = digest(u, id, d, mirror)        // §2.6
         head = sync_heads[p, unit_key]
         if head 存在 且 head.rev.digest == dg 且 单元没被 touch: continue   // 值没变
         rev = (hlc, site, dg); base = head?.rev; cr = head?.cr ?? (可编号(u) ? rev : null)
         op = {t: u, id, r: rev, b: base, cr?, v: mirror | d: 1}
         sync_heads ← (rev, base, cr, mirror 或删除)
         sync_versions ← (rev, base, now)
      M: op = {t: u, id, m: 非空的复制列}；sync_heads 的镜像按列取最大
      A: op = {t: u, id, a: 复制列(row)}
    rec.ops[unit_key] = op                    // 同一事务里同一单元，后一次 flush 覆盖前一次
    closure(rec, mirror)                      // §4 引用闭包，补发的 op 一并放进 rec
    sync_known ← unit_key
  rec.ev ∪= 本事务新插入的 events 行（§6.1.3）
  DELETE FROM sync_dirty; conn_flag = false
  changed = project(tx, 受影响的任务)          // §6.5，四步
  return changed       // 投影写入的值与本机行原值不同，或 computed_progress 变化
```

- 「被 touch」：`sync::touch(tx, unit)` 把单元记成本事务必须发出，即使值没变（ADR §2.5：评审 CHANGES_REQUESTED 时原样重写父检查项）。touch 的版本 `rev` 用本事务的 `hlc`，所以一定比旧头版本新。
- 本机写入后的原始头版本就是本机行的值。投影修正过的值一旦被本机写入，就成为新的原始值（ADR §2.6「之后的真实写入」）。
- `q` 在第一次 flush 时分配（流在本次运行里第一次有事务时创建，`sync_streams` 同时记它的 `applied_q`）：**本机事务一经提交就算在本机流里已应用**。所以检查点覆盖、换钥边界 B 都能把自己的事务算进去（§6.8、§6.15）。

#### 6.1.3 事件

`events` 表也有一个生成的触发器：`AFTER INSERT ON events`，条件同 §3.3（不在应用中、该项目 `base` 范围在捕获），插入 `sync_dirty(project_id, '$ev', NEW.id)`。flush 据此把这些行按 `seq` 顺序放进 `rec.ev`，载荷解析成 JSON。

#### 6.1.4 补发

「请求补发」（§5.4 `want`）与引用闭包的补发都是把**当前头版本原样**作为 op 放进一个新事务：`r`、`b`、`cr`、镜像都不变，不分配新 rev。接收方按 rev 去重。

### 6.2 应用：接收、暂存、重试

```text
receive(stream, txs):                      // 读到一个批或段
  for tx in txs:
    if covered(本机已加载的清单, stream, tx.q) 或 inbox 已有: continue   // §6.8
    INSERT sync_inbox(state = RECEIVED); 推进 received_q
  apply_ready()

apply_ready():
  repeat until 一轮没有任何事务被应用:
    for tx in sync_inbox where state IN (RECEIVED, STAGED) and 可以重试, order by (hlc, stream, q):
      try_apply(tx)

try_apply(tx):  一个写事务
  INSERT sync_applying
  reason = blocked(tx)
  if reason: 回滚; UPDATE inbox SET state = STAGED, stage_reason, missing_json; return
  for op in tx.ops: merge(op)                      // §6.3
  for e in tx.ev: INSERT events …（id 冲突跳过；seq 取本机项目序号；payload 补 "site"）
  hlc_last = max(hlc_last, tx.hlc)
  project(受影响的任务)                             // §6.5
  UPDATE inbox SET state = APPLIED; 推进 applied_q 或写 sync_applied_extra
  DELETE sync_applying; 提交
```

`blocked(tx)` 依次检查，第一个命中的就是原因：

| 原因       | 条件                                                                                                                       | 什么时候重试                                        |
| ---------- | -------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------- |
| `LEVEL`    | `tx.crit` 里有本机不认识的能力                                                                                             | 本机升级后                                          |
| `BASELINE` | 某个 L op 的 `b` 比本机该单元头版本新（`b > head.rev`，或本机没有头版本而 `b` 非空），且该事务首次接收不到 `BASELINE_WAIT` | 有新事务应用后；满 `BASELINE_WAIT` 后不再因为它暂存 |
| `FK`       | 事务里**任何一个** op 的镜像（不论它是否会胜出）按 §4 有数据库外键的引用指向的单元，本机业务表里没有，本事务里也没有       | 有新事务应用后（只重试缺的单元刚出现的那些）        |
| `NUMBER`   | 某个 L op 的镜像会胜出，它的 `local_no` 被本机另一单元（ID 不同、同类编号）占着                                            | 本机任何可编号单元的 `local_no` 变化后              |

- 外键检查对全部 op 做、不看是否胜出：外键目标一旦存在就不会消失（同步中的项目只有关系边会被硬删，它不被任何行引用），所以「哪些事务最终能应用」与到达顺序无关（§8 的不动点）。
- 暂存的事务不挡同一流后面的事务；这条流的 `applied_q` 停在它前面，后面已应用的进 `sync_applied_extra`。
- **提示**：`FK` 暂存超过 `STAGE_NOTICE`（1 小时）：设置页「等待中的数据」列出它，并主动重读一次全部流；超过 7 天，设置页提示一次。人工出口按 ADR §2.3（重新拉取、请求补发、重新同步、导出、补回目标、脱离同步、接手改号），**没有**「忽略并继续」。
- **异常时间提示**：应用的事务 `hlc` 物理部分比本机时钟与当前中继时间都超前 `CLOCK_ANOMALY` 以上，照常应用并吸收，设置页与 brief 加一行 `notice`（ADR §1.2 性质 2）。

### 6.3 合并

```text
merge(op):
  u = op.t; k = unit_key(u, op.id); h = sync_heads[k]
  case 合并方式(u):
    L:
      sync_versions ← (op.r, op.b, now)              // 已有就跳过
      if h 不存在 或 op.r > h.rev:
        detect_conflict(new = op, old = h)           // §6.4
        sync_heads[k] ← op
        materialize(u, op)                           // 写本机行；wis 写原始值，随后由投影覆盖
      elif op.r < h.rev:
        detect_conflict(new = h, old = op)
      // op.r == h.rev：同一版本，什么都不做
    M:
      for (c, val) in op.m: sync_heads[k].mirror[c] = max(旧, val)
      materialize_max(u, op.id)
    A:
      if 本机没有这个身份: 插入
  sync_known ← k
```

- **相同 rev**：诚实写入不会出现 rev 相同而内容不同；出现时（SHA-256 碰撞）保留先到的，记一条完整性日志（ADR §1.2）。
- **物化**：L 单元按 §4 写复制列；删除（只有 `rel`）是 `DELETE`；`wic` 新建行时状态组列取 `wis` 的头版本（两者必然同一事务到达，§4）；`rs` 换行见 §4；`kb` 追加修订见 §4；`ho`、`pup` 的本机序号列见 §4。物化全部在 `sync_applying` 下，触发器不标脏。
- `wia` 的 M 合并、`pu`/`rr`/`ack`/`ali` 的 A 合并都与顺序无关，不产生冲突。

### 6.4 冲突判定、保存与确认

尽力而为（不承诺 2）。在 §6.3 的两处调用：

```text
detect_conflict(new, old):                 // new 胜出，old 被比下去
  if old 不存在: return
  if new.r > old.r（new 是刚到的较新版本）:
     if new.b != old.r 且 镜像(new) != 镜像(old): 记冲突(lost = old, won = new)
  else（old 是刚到的较旧版本）:
     if 镜像(old) != 镜像(new) 且 不存在 v ∈ sync_versions(k) 使 v.base == old.r: 记冲突(lost = old, won = new)
记冲突: id = hex(SHA-256(JCS([unit_key, lost.rev])))；INSERT OR IGNORE sync_conflicts(lost 镜像, source = 'MERGE', detected_at, lost_hlc_ms)
```

- 冲突 ID 只由单元与被覆盖版本决定，各机器对同一事实得出同一 ID。
- **保留**：`sync_conflicts`、`sync_versions` 按 `CONFLICT_KEEP`、`VERSION_META_KEEP` 清理（以 `detected_at_ms`、`seen_at_ms` 计）；检查点只带清单 `T` 之后、180 天内的（§6.8、§6.11）。
- **确认**：USER「知道了」写一条 `ack` 单元。brief 列本项目 `detected_at` 在 `BRIEF_CONFLICT_DAYS` 内、没有 `ack` 的冲突，按单元去重、按发现时间倒序，最多 3 行，其余写「另有 N 条」；与投影修正（§6.5）共用这 3 行。
- **恢复这一版**：USER 把冲突里的 `lost_json` 作为一次新的本机写入（普通 flush），因果保证它胜出。

### 6.5 业务投影（四步，R5-P1-01）

输入只有原始头版本（`sync_heads`），不读别的任务的投影结果。

**受影响的任务**（ADR §2.6 触发表）：本次合并或本机写入中，下列任一单元的头版本（或 `wia` 以外的有效值）变了：

| 变化的单元                 | 受影响的任务                                                       |
| -------------------------- | ------------------------------------------------------------------ |
| `wis` T                    | T                                                                  |
| `ck` K                     | K.work_item_id                                                     |
| `blk` B                    | B.work_item_id（非空时）                                           |
| `ses` S（`closed_at`）     | 原始头版本里 `claimed_by_session_id = S` 的全部任务                |
| `rr` R 新增、`rs`（R）变化 | R.parent_checklist_id 所属的任务，**不论附带的 `ck` 版本是否胜出** |

```text
project(tx, tasks):
  INSERT sync_applying（本机写入时同样需要：投影写入不标脏）
  // ① 生效提交与「批准针对旧版本」
  for 受影响任务的每个检查项 K:
     eff = argmax_rev { rs 头版本 | rs.id ∈ 绑定到 K 的 rr }        // 每个 rr 至多一个 rs 头版本（§4）
     stale(K) = eff 存在 且 eff.verdict = 'APPROVED'
                且 rr(eff).parent_checklist_digest 非空 且 ≠ ck_digest(K 头版本)
  // ② 有效检查项（复用 gate.rs 的 W-091、W-092 谓词：gate.rs:133-155）
  ok(K) = (K.status = SKIPPED) 或 (K.status = DONE 且 (不要求证据 或 证据数 > 0)) ，并且 ¬stale(K)
  // ③ 任务投影
  for T in tasks:
     raw = wis 头版本(T)
     out = raw; flags = ∅
     if raw.status = DONE 且 (∃ K ∈ T 的检查项: ¬ok(K) 或 ∃ 活动 blocker(T)):     // W-094：gate.rs:169-177
        out.status = out.phase = VERIFYING; out.completed_at = null
        out.claimed_by_session_id = null; out.claim_lease_until = null           // assignee 保留（core.rs:196）
        flags += MERGED_INCOMPLETE（附原因清单）
     elif raw.status ∈ {DONE, CANCELLED} 且 raw.claimed_by_session_id 非空:
        out.claimed_by_session_id = null; out.claim_lease_until = null            // C-03
     elif raw.claimed_by_session_id = S 且 ses(S) 存在 且 ses(S).closed_at 非空:
        if raw.status = CLAIMED: out.status = out.phase = READY; out.assignee_agent_id = null
        out.claimed_by_session_id = null; out.claim_lease_until = null            // session.rs:1593-1601
     写本机行的状态组列 = out；记 flags 与「批准针对旧版本」标记（派生，不同步）
  // ④ 沿有效父子树重算派生进度（未完成父任务读子项投影后的进度，core.rs:677；DONE 固定 100，progress.rs:44；
  //    VERIFYING 上限 99，progress.rs:36）
  recompute_effective_tree(tasks 及其祖先)
  DELETE sync_applying
  return 本机行（状态组、computed_progress）是否有变化
```

- `ses(S)` 不存在（存根还没到）时按「会话未知」处理：不释放。`claimed_by_session_id` 没有数据库外键，不暂存。
- 带 `MERGED_INCOMPLETE` 的任务不进 `next`、`stale`，只进 brief `notice`（ADR §2.6）。原始头仍是 DONE 时，条件补齐后下一次投影自动回到 DONE。
- 每一步只读原始头版本与前面几步的结果，所以与计算顺序、到达顺序无关（§8 性质 P5）。

### 6.6 有效图

- **有效父子树**：每个任务至多一个父（`wic.parent_id`）。在原始父指针图里找环（每个连通块至多一个环）；每个环里 `wic` rev 最大的任务视为无父。有效深度不限，`recompute_all`（`core.rs:631-655`）改为沿有效树、带已访问集合。本机新写入的成环与深度校验（`service/src/work/graph.rs`）基于有效树。
- **有效依赖图**：现存的 `BLOCKS` 边按 `(rev, source_id, target_id)` 升序逐条加入，会成环的跳过。
- 被跳过的父指针与依赖边在相关任务上标「结构冲突」，进 brief `notice`。

### 6.7 编号

#### 6.7.1 分配与前置条件

- 发布或订阅前检查该项目七类编号（§2.10 的七个计数器）的 `local_no` 都 `< NO_SEGMENT`，否则不能同步（界面说明，`SYNC_PROJECT_NOT_ELIGIBLE`）。
- 本机在项目 `p` 新建可编号条目：`site == home` 用原计数器，否则用 `<名>@s<site>`，`local_no = (site + 1) × NO_SEGMENT + n`。`n` 超过 `NO_MAX_IN_SEGMENT`：返回 `VALIDATION_ERROR`，`details.reason: "NUMBER_RANGE_EXHAUSTED"`。
- **推计数器**：每次读到清单，把本机各计数器推到 `max(本机, cm.maxNo[本机 site][名] + 1)`；收到 `ali`（合并对照）时，原机器把原计数器推到「合并前用过的最大号 + 1」（ADR §5.2 第 4 步）。

#### 6.7.2 相撞与改号（ADR §9）

```text
相撞: 两个不同身份的可编号单元 u1、u2（同类计数器），胜出镜像的 local_no 相同
保留: cr 较小的那个（cr 相同不可能：cr 含摘要与机器号）
改号方: owner = 这个编号所在段的机器号（local_no < NO_SEGMENT 时是 home）
owner 上任何一个进程（不论哪次启动）发现本段相撞:
   m = 较大那条的最新已知镜像（sync_heads，或暂存事务里该单元 rev 最大的那个 op）
   m.local_no = 本段下一个号（用本机计数器分配）
   作为一个独立事务写出: op = {t, id, r: 新 rev, b: m 的 rev, cr: 不变, v: m}
   同事务写 ali 单元（old_key = 改号前的规范编号, entity = 较大那条的 ID, origin_site = owner）
接手（owner 已撤销或长期不出现，USER）: 同上，但新号取**本机**的编号段
```

- 改号事务自带完整镜像，所以在任何机器上都能独立落库；之后重试暂存事务时，那个单元按「取较新」只落改号后的镜像，**不会再用旧编号插入**（R5-P2-03）。
- 两台机器同时接手：两次改号是同一单元的两个版本，取较新；败方分配掉的号空着不再用。
- **改号产生的旧编号不进歧义集合**（澄清 ADR §5.3 与 §9）：§5.3 的「对照表里的旧编号写入一律 `KEY_AMBIGUOUS`」只针对 D4 合并产生的对照（`ali` 的来源是合并）。相撞改号产生的对照只用于显示与搜索（`atm_task_get` 的「曾用编号」），裸编号始终解析为当前持有这个号的条目，即保留编号的那一条。理由：相撞只来自克隆或从旧备份恢复，保留方的编号在别的机器上一直正常使用，如果把它列为歧义，保留方的任务就再也没有可以直接写入的编号（它没有第二种写法）。代价写进不承诺：照抄改号前的旧编号可能写到保留方；改号时本机 brief 与写入回执各给一行 `notice`（「ATM-S1-T-0012 已改号为 ATM-S1-T-0013（编号相撞）」）。`ali` 单元因此带 `"src": "MERGE" | "RENUMBER"`。

#### 6.7.3 解析

`ProjectKeys::parse(input, project 上下文)`，输入先 trim、转大写（`domain/src/keys.rs:14-17`）：

```text
CODE-S<s>-<类>-<n>:  s == home → local_no = n；否则 local_no = (s+1)·NO_SEGMENT + n
CODE-<类>-<n>:       old = 合并来源的 ali 里 old_key == 规范(CODE-<类>-<n>) 的条目
                     old 为空 → local_no = n
                     写入 → KEY_AMBIGUOUS(reason RENUMBERED, candidates = [原机器 n 那条] ∪ old 的全部实体)
                     读取 → 原机器 n 那条 + notice
项目代码歧义（ADR §4）: 本机或空间里同时有项目 X 与 X-S<数字> 时 → KEY_AMBIGUOUS(reason PROJECT_CODE)
```

`candidates[]` 每项 `{key, site, siteName, title, version}`，`key` 是能直接写的规范编号。`fix` 给出按第一个候选重试的完整调用；原请求带 `expected_version` 的换成候选的当前版本。

#### 6.7.4 输出（N10 = B）

`ProjectKeys` 持有项目代码、`home_site`、合并来源 `ali` 的旧编号集合：

```text
format(类, local_no):
  (s, n) = 拆分(local_no)
  if s == home: 规范(CODE-<类>-<n>) ∈ 合并旧编号集合 ? "CODE-S<home>-<类>-<n>" : "CODE-<类>-<n>"
  else: "CODE-S<s>-<类>-<n>"
```

补零沿用 `keys.rs` 现有位数（任务 4 位、记录 3 位）。**结构化编号一律按条目 ID 现算**，不读存下来的字符串；历史正文、事件 payload 文字、幂等重放的原回执不改写（ADR §5.3 通道清单，WI-01/08/13）。

### 6.8 检查点：发布与覆盖判断

**覆盖判断**（统一一处实现，ADR §7.3）：

```text
covered(cm, s, q) = s ∈ cm.cov 且 (q ≤ cm.cov[s].p 或 q ∈ cm.cov[s].x)
```

不在 `cov` 里的流（从未见过的、已退休的）一律未覆盖，从 `q = 1` 读。

**发布**：

```text
publish(p):
  触发: 某流未覆盖日志封装后 > CHECKPOINT_LOG_BYTES，或距 cm.at 满 CHECKPOINT_EVERY，或换代以让流退休（§5.7 软上限）
  base = 读 cm（记下中继修订号 R）
  A = 本机已应用集合 = { s: {p: applied_q, x: sync_applied_extra} } ∪ 本机自己的流
  可以发布 ⇔ A ⊇ cov(base)（逐流：p 不小，旧 x 都被新前缀或新 x 覆盖）
             对 base 里有、A 里没有的流 s：retirable(s) 成立（§6.9），新清单里删掉它
  内容 = 本机原始状态里属于 base.policy 范围的：
         heads（sync_heads，含墓碑）、acts、rows、ack、ali
         $conf = base 的冲突 ∪ 本机 sync_conflicts，去掉 detected_at 超过 180 天的与 lost_hlc_ms < base.T 的
         $vers = 180 天内且 hlc 物理部分 ≥ base.T 的版本元数据
         $hev  = policy.sessions 打开时，hlc 物理部分 ≥ base.T 的历史事件
  按 §5.10 划分分区；与 base.parts 里同 (t, pre) 且明文摘要 h 相同的直接复用，只写新的（CAS 0；409 且解密后相同 = 成功）
  新清单 = {gen: base.gen + 1, cov: A, parts, policy: base.policy, T: base.T, maxNo: max(base.maxNo, 本机), rekey: base.rekey, by, at}
  PUT cm expected_revision = R；409 → 从头再来
```

- 只复用**作为基础的那一代**清单引用的分区，不复用更早的，避免与清理（§6.9）竞争。
- 改范围（§6.13）与推进 `T`（§6.11）也是对清单的 CAS，规则相同：除了被改的那一项，其余字段由同一个 `base` 得出。
- 读取方加载清单：按分区逐条 `merge`（§6.3），然后把 `cov` 并入本机已应用集合（`applied_q = max`，例外并入 `sync_applied_extra`，前缀追上的例外删掉）。

### 6.9 批合并、回收与流退休

- **批合并成段**：流的所属机器每 `SEGMENT_EVERY`，把自己已上传的连续批合并成段（先写段，CAS 0），再删掉这些批。只动自己的。
- **回收日志**：所属机器删除自己流 `s` 的批或段 `[q0, q1]`，当且仅当 `q1 ≤ cm.cov[s].p`，并且（所有未撤销机器设备文档里的 `applied[s] ≥ q1`，或者当前清单已生效 `GC_GRACE`）。只看前缀，不看例外。
- **回收分区与大镜像**：任何已追平的机器可以删除 `c/`、`o/` 下满足以下全部条件的对象：不被当前清单（`parts` 与 `rekey`）引用；`o/` 不被任何现存的批、段、分区引用；中继 `updated_at` 早于 `GC_GRACE`。
- **流退休**（ADR §9）：`retirable(s)` ⇔ 名册里 `s` 的机器号已撤销、或它的 `inc` 已不是 `s` 的化身；`cm.cov[s].x` 为空；列 `b/<s>/`、`g/<s>/` 没有任何文档。满足时下一次发布清单删掉 `cov[s]`。本机 `sync_streams` 不删（B 取自本机，§6.15）。
- **发件表保留**：本机自有事务在 `covered_at` 之后满 30 天（清单已生效 30 天）才从 `sync_outbox` 删除（ADR §7.3）。

### 6.10 上传与读取

- **上传**：写入去抖 `UPLOAD_DEBOUNCE` 后，把每个项目 `PENDING` 的发件行按 `q` 组成批（§5.8），CAS 0 写入。成功或「409 且解密后逐字节相同」→ `UPLOADED`。409 且内容不同：这条流已被别的进程写过（只可能是克隆后同一 `inc`，概率可忽略）→ 本进程换新 `inc`，把未确认的发件行重编进新流，并按 §6.14.3 检查克隆。
- **读取**：首次订阅或游标过期：读清单（记修订号）→ 读分区 → 列 `b/`、`g/`，读每条流未覆盖的部分 → 应用。读分区 404、列出的批 404、某流出现 `q` 缺口、或清单修订号在读取期间变了 → 从读清单重新开始（ADR §7.4）。平时按变更流增量读；`atm-relay` 长轮询 `POLL_LONG`，AyanamiCloud 定时 `POLL`；另外每天对一次清单与自己的流水位。

### 6.11 满额自动清理（N4）

```text
用量 = max(字节 / 配额字节, 文档数 / 配额文档数)，按文档列表的 size_bytes 统计（中继按原文计，documents.ts:267）
用量 ≥ CLEAN_START，或收到 507 → clean(until 用量 < CLEAN_STOP)

clean():
  步骤 1（只删除，不占空间；GC_GRACE 缩短为 1 小时）:
     删除已被当前清单覆盖的日志（不等所有机器应用）；删除不被引用的分区与大镜像
  if 剩余空间 < MAINT_RESERVE: 暂停非用户上传（历史回填、检查点换代），用户与 Agent 的写入照常尝试上传
     if 步骤 1 后仍 < MAINT_RESERVE: 状态 SYNC_MAINT_SPACE_LOW，每 QUOTA_RETRY 重试，停止
  步骤 2（推进历史水位，一次一个分区）:
     T' = min(base.T + T_STEP, 刚好回到 CLEAN_STOP 所需的水位, 现在 − 1 天)
     for 含 $conf / $vers / $hev 的每个分区（按 t、pre 顺序）:
        写去掉 < T' 条目的新分区 → CAS 清单（parts 换这一个、T = T'）→ 删旧分区
  步骤 3: 不可清（当前头版本、只增条目、ack、ali、会话存根、未覆盖的日志）
  可清的都清完仍超额: 状态 SYNC_QUOTA_CURRENT_EXCEEDED，每 QUOTA_RETRY 重试
```

- 「已追平且看到用量越过水位」的任一机器都可以发起；清单 CAS 保证同一时刻只有一个结果生效，输的一方重读后发现已低于水位就停。
- 其他机器读到 `T` 前进：界面一条提示（ADR §7.5 原文），brief 不提示；之后任何机器写检查点都遵守 `T`。

### 6.12 领取文档

```text
online = 最近 ONLINE_WINDOW 内与中继有成功往返
claim(task, session, op):                         // start、claim、takeover_stale；已同步项目
  本地预检（状态机、may_modify、完成门）
  if ¬online: 本地落账; sync_claims ← UNCONFIRMED; return
  rev = sync_claims.doc_revision ?? 0
  for attempt in 0..=CLAIM_RETRIES:
    r = PUT k/<E> {site, inc, session, op, hlc} expected_revision = rev    // 超时 CLAIM_TIMEOUT
    成功 → sync_claims ← HELD(doc_revision); 本地落账; return
    409, current 有效（current.updated_at + CLAIM_LEASE > 当前中继时间）:
        current 属于本会话且同 op → 当作成功
        否则 → TASK_ALREADY_CLAIMED（details.site/siteName）
    409, current 过期 → rev = current.revision; 继续
    超时、网络错误、5xx、429 → 本地落账; UNCONFIRMED; return
  TASK_ALREADY_CLAIMED
续租: 上传包含该任务租约续期的事务时，用 doc_revision 重写领取文档（409 → 被接手，状态改 RELEASING，不再写）
删除: 完成、释放、取消后空闲时，用 doc_revision 删除（409 不删）；重启时删除本机写过、本机副本里已没有对应领取的文档
UNCONFIRMED 联网后: 文档空闲或过期 → 写上自己；有效且属于别人 → 两边都领了，不回滚，由 wis 的较新一次决定
```

### 6.13 范围开关（N6）

- 改范围是对 `cm.policy` 的 CAS：`policy.gen + 1`。各机器读到后更新 `sync_scope`（行存在 = 捕获）。
- **关闭**：本机把该范围每个单元的 `(rev, digest)` 写进 `sync_scope_baseline`，然后删 `sync_scope` 行。离线机器按旧策略继续上传的事务照常接收；检查点按发布时的 `policy` 决定是否包含。
- **打开**：插 `sync_scope` 行；对该范围每个本机单元：`digest(当前镜像) == baseline.digest` → 用 baseline 的原 rev 重新发布（补发，§6.1.4）；否则作为新写入（hlc 取打开时）。用完删 baseline。「会话与时间线」打开时把本机历史事件回填进 `sync_history_events` 并上传（`$hev`，确认框先显示条数与估计大小）。

### 6.14 生命周期

#### 6.14.1 发布、订阅、合并

- **发布**（原机器）：前置检查（§6.7.1）→ 写 `code/<C>`（CAS 0）→ `p/<P>/m`（CAS 0，`home` = 本机 site）→ 本机 `projects.home_site`、`sync_projects`、`sync_scope` → 把现有全部条目作为初始事务（按单元分批，每批一个事务）flush 并上传 → 发布第一代清单。
- **订阅**：读 `m` → 本地没有同 ID 项目：用同 ID、同代码建项目行（`lifecycle = ACTIVE`，其余 NOT NULL 列按新建项目的默认值），「待绑定路径」→ 按 §6.10 读取。
- **合并**（D4，同代码不同 ID）：ADR §5.2 的五步在一个本地事务里，`local_no += (site + 1) × NO_SEGMENT`；对照写成 `ali` 单元（`src: "MERGE"`）。合并后的全部行作为本机写入 flush。

#### 6.14.2 化身

宿主启动：生成新 `inc`，CAS 名册里本机号的 `inc`；`sync_outbox` 里 `state = PENDING` 的行清掉 `stream`、`q`，按 `seq` 顺序重新编进新流（`hlc`、rev、事件 ID 都不变）。

#### 6.14.3 克隆检测

运行中的进程读名册时，发现本机号的 `inc` 不是自己的：另一个进程在用同一机器号。本进程：注册为新机器（新 site），把本次启动以来自己新建的可编号条目改到新编号段（每条一次改号写入，`ali` 带 `src: "RENUMBER"`），界面提示一次（ADR §9）。

#### 6.14.4 退出与重新加入（N3）

ADR §9 的七步。实现要点：

- 切面、收尾的每一批都是默认预算的小事务（按单元分批，每批不超过 500 个单元）。
- 收尾的「不同」分支在**同一事务**里把本机行、`sync_heads`（rev、base、cr、镜像）换成云端头版本，并存 `sync_conflicts(source = 'REJOIN')`。
- 隔离的旧操作在 `sync_quarantine`，界面「未上传的旧修改」可查看、可「恢复这一版」（新写入）。

#### 6.14.5 从云端删除项目

USER_ONLY。`m.deleted = true`（CAS）→ 各机器看到后 `sync_projects.state = DETACHED`、删 `sync_scope` 行 → 发起方删除 `p/<P>/` 下全部文档与 `code/<C>`。永久删除（`store/src/purge.rs:416`）在项目仍是 `ACTIVE` 或 `PAUSED` 同步状态时拒绝。

### 6.15 撤销与换钥（D5）

#### 6.15.1 发起方

`sync_rekey` 记每一步，中断后从断点继续。

```text
0 尽力追平（最多 REKEY_CATCHUP）: 读旧空间清单与日志并应用；读不到、暂存、仍在变化都不阻止
  确认框: 「旧空间最新检查点 <cm.at>，本机已应用到 <本机最新应用事务的 hlc 时间>，另有 N 条无法读取」；
          旧空间读不到时显示「最新差额未知，最后一次成功读取是 <时间>」，不把未知显示成零
  预检 B 的大小（§5.12），超限 → REKEY_BOUNDARY_TOO_LARGE，什么都不改
1 冻结（一个写事务）: 停止拉取与应用旧空间；B = 本机已应用集合（每个项目：sync_streams.applied_q + sync_applied_extra，
  含本机自己的流）；同事务导出全部已同步数据的快照（原始头版本、acts、rows、ack、ali、冲突、版本元数据、历史事件）到
  sync_rekey_snapshot，B 写进 sync_rekey.b_json；sync_space.state = REKEYING
2 写 <旧D>/revoked（尽力；失败记日志稍后重试，不挡后续步骤）
3 建新空间: 新 spaceId、新密钥；名册 = 旧名册里未撤销的机器（被撤销的号记进 nextSite 之前，不复用）；
  每个项目: 用快照写分区 → 写 B 对象（§5.12）→ 写清单 {gen: 1, cov: {}, parts, policy: 旧 policy, T: 旧 T, maxNo: 旧 maxNo, rekey: {…}}
4 本机切换到新空间（本机就是 B 的来源，不需要重建）：换新化身（§6.14.2），把冻结之后的本机事务重编进新流上传；
  新空间里所有流都从 q = 1 开始，读取方不会看到缺口；删除 sync_rekey_snapshot
5 生成新配对码（atmd1:）
6 满 REKEY_OLD_KEEP 或全部保留机器写了 moved: 删除旧空间文档（尽力）
```

#### 6.15.2 保留机器（R6-P2-02）

```text
粘贴新配对码后:
  切面（写事务）: 停止读写旧空间；sync_reconcile ← 每个单元的本机镜像；sync_projects.state = REKEY_CUT
  准备（事务外，可以很久）: 下载新空间清单、分区、B 对象；解密、解析；在内存或暂存表里算出
       new_heads = 新空间检查点的折叠
       own = 本机发件表里、不在 B 里的自有事务（covered(B, s, q) 为假），加上切面之后到现在本机提交的全部事务，按 (stream, q) 排序
  重建（一个写事务，store.submit_with(REBUILD_BUDGET)，engine.rs:523-542）:
       sync_heads、sync_versions、业务行 ← new_heads（在 sync_applying 下）
       逐个 own 事务按 §6.2 应用（缺外键的整事务进 sync_inbox STAGED，不当作已应用）
       投影与进度（§6.5）
       切面镜像与重建结果不同的单元 → sync_conflicts(source = 'REKEY')
       sync_projects.state = ACTIVE
  超出 REBUILD_BUDGET → 整体回滚，状态仍是 REKEY_CUT（可恢复）；本机照常写（新写入进发件表，下次重建时一并应用）；
       界面「正在切换到新空间，稍后自动重试」；按 1、2、4、8…分钟退避重试，最长 1 小时
  重建提交后才算切换完成；随后换新化身，own 里的事务重编进新流（新空间的流都从 q = 1 开始）并上传（事务外）；
  最后写 <旧D>/moved/<site>
```

- 准备阶段的工作量不计入写锁；写锁内只做落库。验收记录代表性大项目的持锁时长（WI-15）。
- 自有操作缺引用：整事务暂存，界面「已切换到新空间，有 N 条本机数据等待处理」，处置见 ADR §9.5 第 4 步。
- 判断「在不在 B 里」用 `covered(B, s, q)`，B 里没有的流当作全部不在 B 里；重复应用是幂等的。

### 6.16 中继丢数据或回滚

检测（任一触发核对）：410；清单修订号或 `cov` 比本机已知的旧；自己的批或段 404；每天一次的水位核对。补传：本机仍保留的自有事务里，云端缺的重新上传（同流同 `q`，内容相同）；清单落后的，由已追平的机器以本机状态重新发布一代（`gen` 取 `max(本机已知 gen, 云端 gen) + 1`）。更旧的备份造成的缺失按不承诺 6。

### 6.17 协议等级

- 名册 `level` 与每台机器的 `[min, max]`（§5.3）。加入：在同一次名册 CAS 里登记自己；当前 `level` 不在自己范围内、但全体有更高的公共等级时抬到满足全体的最小等级；交集为空拒绝加入（`SYNC_LEVEL_INCOMPATIBLE`，指出要升级哪一台）。升级：所有未撤销机器 `max ≥ 新等级` 时任一机器 CAS 抬高；不降级。本机 `max < level`：停止同步（本机照写，等于离线），状态 `SYNC_UPGRADE_REQUIRED`。
- 等级 1 = 本文。之后每个等级定义一组能力名；写入方只用 `≤ level` 的能力，事务里用到的高于 1 的能力写进 `crit`。
- 读到 `v` 不认识的文档：可变文档（名册、清单）→ 停止同步并提示升级；不可变对象（批、分区）→ 按 `LEVEL` 暂存（批）或停止使用这一代清单（分区），等升级。

## 7. 错误码目录

### 7.1 Agent 可见（`domain/src/error.rs`，写法同现有表 `代码 => HTTP, 可重试, fix 种类`）

只新增一个码，与 ADR §6「错误码 +1」一致；其余情形用现有码加 `details.reason`。

| 代码                          | 定义                   | 何时                                                                         | `details`                                            |
| ----------------------------- | ---------------------- | ---------------------------------------------------------------------------- | ---------------------------------------------------- |
| `KEY_AMBIGUOUS`（新）         | `409, false, Call`     | 合并旧编号写入（`RENUMBERED`）；项目代码与机器段两种解释（`PROJECT_CODE`）   | `reason`、`candidates[]`（§6.7.3）                   |
| `TASK_ALREADY_CLAIMED`        | 现有（`error.rs:151`） | 在线领取输了；领取已指派给别机的任务                                         | `site`、`siteName`；`reason: "ASSIGNED"`             |
| `CLAIM_NOT_OWNED`             | 现有（`error.rs:159`） | 写别机持有的任务；离线两边都领、合并后归另一台                               | `site`、`siteName`；`reason: "MERGED"`               |
| `INVALID_ARGUMENT`            | 现有                   | `assign_to` 不认识的值；未开启多机同步时带 `assign_to`                       | `problems[].allowed`；`reason: "SYNC_OFF"`           |
| `VALIDATION_ERROR`            | 现有                   | 编号段用尽；同步中改知识 slug                                                | `reason`: `NUMBER_RANGE_EXHAUSTED` / `SLUG_SYNCED`   |
| `INVALID_PROJECT_CODE`        | 现有（`error.rs:91`）  | 同步语境里新建、导入或改成与已同步项目 `X` 冲突的 `X-S<数字>` 代码（ADR §4） | `reason: "RESERVED_FOR_SYNC"`                        |
| `USER_AUTHORIZATION_REQUIRED` | 现有                   | Agent 凭证调用 ADR §11 的 USER_ONLY 写接口                                   | —                                                    |
| `INTERNAL_ERROR`              | 现有                   | §6.1.1 守卫：读视图之后又改变了投影                                          | `reason: "SYNC_FLUSH_ORDER"`（只在日志，不外显细节） |

`notice`（不是错误）：冲突、投影修正、结构冲突、改号、异常时间，统一在 brief 与写入回执的 `notice` 数组里，每项 `{code, text}`，`code` 取 `SYNC_CONFLICT`、`SYNC_MERGED_INCOMPLETE`、`SYNC_STRUCTURE_CONFLICT`、`SYNC_RENUMBERED`、`SYNC_CLOCK_ANOMALY`。

### 7.2 协议层（`sync-protocol` 的 `SyncErrorCode`，`sync-protocol/src/error.rs`）

现有八个码照用。新增：

| 代码                         | 含义                                          | 处置                                 |
| ---------------------------- | --------------------------------------------- | ------------------------------------ |
| `PAIRING_CODE_EXPIRED`       | `atmd1:` 的 `x` 已过                          | 在已加入的电脑上重新生成             |
| `PAIRING_CODE_WRONG_PURPOSE` | 多机入口收到 `atm1:`，或手机入口收到 `atmd1:` | 界面说明用途                         |
| `ROSTER_FULL`                | `nextSite > MAX_SITE` 或名册条目已满          | 换钥（新名册只带未撤销的机器）       |
| `STREAM_CONFLICT`            | CAS 0 遇 409 且解密后内容不同                 | 换 `inc` 重编（§6.10）并检查克隆     |
| `CHECKPOINT_MANIFEST_FULL`   | 清单封装后超过 1 片                           | 不发布这一代；先做流退休；设置页提示 |
| `REKEY_BOUNDARY_TOO_LARGE`   | B 超过 §5.12 上限                             | 拒绝开始撤销，什么都不改             |

### 7.3 连接器状态（设置页与托盘；REST `GET /sync/desk/status`）

| 状态                          | 含义                                     |
| ----------------------------- | ---------------------------------------- |
| `SYNC_OK`                     | 正常                                     |
| `SYNC_OFFLINE`                | 中继不可达；本机照写                     |
| `SYNC_PAUSED`                 | 用户暂停                                 |
| `SYNC_WAITING_DATA`           | 有长期暂存的事务（§6.2）                 |
| `SYNC_MAINT_SPACE_LOW`        | 维护余量不足，无法自动清理（§6.11）      |
| `SYNC_QUOTA_CURRENT_EXCEEDED` | 当前数据本身超过配额（§6.11）            |
| `SYNC_UPGRADE_REQUIRED`       | 空间等级高于本机（§6.17）                |
| `SYNC_LEVEL_INCOMPATIBLE`     | 加入时等级没有交集                       |
| `SYNC_REVOKED`                | 本机已被撤销或看到旧空间撤销标记         |
| `SYNC_REKEY_IN_PROGRESS`      | 换钥中（发起方或保留机器的重建等待重试） |
| `SYNC_PROJECT_NOT_ELIGIBLE`   | 项目编号 ≥ 1,000,000，不能同步           |
| `SYNC_RESTORE_REFUSED`        | 已同步的项目或知识库不能按范围恢复（N7） |

USER 界面的 REST 错误沿用桌面 REST 的错误信封；中继返回的原文不进状态与日志（mobile-sync.md §3 的白名单规则照用）。

## 8. 参考模型

一个与生产代码无关、纯函数式的模型，WI-00 之后先实现它（Rust，`sync-protocol/tests/model/` 或独立 crate `atm-sync-model`，不依赖 store 与 service），后续各 WI 的性质测试拿生产实现与它比较。

### 8.1 类型

```text
Rev      = (hlc: u64, site: u16, digest: [u8; 32])                     // 全序，§2.5
Unit     = (t: UnitType, id: Json)
Body     = Img(Map<Col, Value>) | Del
Ver      = { unit: Unit, rev: Rev, base: Option<Rev>, cr: Option<Rev>, body: Body }
Op       = L(Ver) | M(Unit, Map<Col, Value>) | A(Unit, Map<Col, Value>)
Tx       = { stream: (site, inc), q: u64, hlc: u64, ops: [Op], ev: [EventId] }
Raw      = { heads: Map<Unit, Ver>, acts: Map<Unit, Map<Col, Value>>, rows: Map<Unit, Map<Col, Value>>, events: Set<EventId> }
Cov      = Map<Stream, (p: u64, x: Set<u64>)>
```

### 8.2 合并

```text
apply_op(raw, L(v))    = raw.heads[v.unit] := max_by_rev(raw.heads[v.unit], v)
apply_op(raw, M(u, m)) = raw.acts[u][c] := max(raw.acts[u][c], m[c])  for c in m
apply_op(raw, A(u, r)) = raw.rows[u] := raw.rows[u] ?? r
apply_tx(raw, tx)      = fold(apply_op, raw, tx.ops) with events ∪= tx.ev
fold(txs)              = txs.fold(apply_tx, Raw::empty)
```

### 8.3 可应用集合（暂存的不动点）

```text
refs(op)               = op 镜像里按 §4 有数据库外键的引用（L 的删除没有引用）
exists(raw, u)         = u ∈ raw.heads 且 不是删除，或 u ∈ raw.rows
blocked_fk(tx, raw)    = ∃ op ∈ tx.ops, r ∈ refs(op): ¬exists(raw, r) 且 r 不是 tx 里某个 op 的单元
applicable(D)          = 最小的 S ⊆ D，使 ∀ tx ∈ D: ¬blocked_fk(tx, fold(S)) ⇒ tx ∈ S
```

`exists` 只增（同步中没有被引用的单元会被删除），所以 `applicable` 是单调算子的最小不动点，存在且唯一，与到达顺序无关。编号相撞（`NUMBER`）、等基线（`BASELINE`）、等升级（`LEVEL`）只推迟应用，不改变最终集合，模型里不建模；它们各自有确定性用例（ADR §14）。

### 8.4 投影

```text
eff(raw, K)        = argmax_rev { raw.heads[rs(R)] | R ∈ rows(rr), R.parent_checklist_id = K }
stale(raw, K)      = eff 存在 ∧ eff.verdict = APPROVED ∧ rr(eff).digest ≠ null ∧ rr(eff).digest ≠ ck_digest(raw.heads[ck K])
ok(raw, K)         = (status = SKIPPED ∨ (status = DONE ∧ (¬evidence_required ∨ |evidence| > 0))) ∧ ¬stale(raw, K)
project(raw, T)    = §6.5 第 ③ 步的三条规则，只读 raw
materialize(raw)   = { 每个单元的物化行；wis 换成 project(raw, T)；computed_progress 沿 effective_tree(raw) 重算 }
```

### 8.5 覆盖与边界

```text
covered(cov, s, q)       = s ∈ cov ∧ (q ≤ cov[s].p ∨ q ∈ cov[s].x)
superset(new, old, ret)  = ∀ s ∈ old: (s ∈ new ∧ new[s].p ≥ old[s].p ∧ ∀ q ∈ old[s].x: covered(new, s, q)) ∨ s ∈ ret
rekey_state(B, all, own) = fold(applicable({tx ∈ all | covered(B, tx.stream, tx.q)}) ∪ own)
                           // own = 保留机器自己的、不在 B 里的事务；其余 B 外事务不进入
```

### 8.6 性质（性质测试逐条检查）

| 编号 | 性质                                                                                                              |
| ---- | ----------------------------------------------------------------------------------------------------------------- |
| P1   | 收敛：同一个事务集合以任意顺序、任意重复交给 `fold ∘ applicable`，`materialize` 结果相同                          |
| P2   | 幂等：`fold(txs ++ txs) = fold(txs)`                                                                              |
| P3   | 因果：机器看过版本 v 后写的同单元版本 w，`w.rev > v.rev`（HLC 吸收，§2.3）                                        |
| P4   | 检查点等价：`fold(分区内容) ⊕ fold(未覆盖事务) = fold(全部事务)`                                                  |
| P5   | 投影确定：`materialize` 只依赖 `raw`；「先到检查项修改、后到审批」与反向、「先到领取、后到关闭」与反向结果相同    |
| P6   | 清单单调：任何被接受的清单 CAS 满足 `superset`                                                                    |
| P7   | 换钥边界：保留机器重建后的状态 = `rekey_state`；B 外别人的版本不出现在新空间的任何检查点里                        |
| P8   | 投影不引入非法组合：`materialize` 里没有「DONE 且自身验收项或活动阻塞不满足」「终态带领取」「领取指向已关闭会话」 |

生成器：自写、带种子（不加依赖），3 台机器随机操作（含离线段、删除边、评审提交、会话关闭、编号分配），随机顺序与重复交付；失败时打印种子与最小化后的操作序列。

## 9. R6-P2 的落点

| 编号     | 规则在哪                                                                                   | 验收在哪                                                           |
| -------- | ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------ |
| R6-P2-01 | §6.1.1：flush 在读返回视图之前，`Work::view` 先 settle；④ 的守卫；评审提交行前移           | WI-03、WI-05、WI-08（首次回执、同 `op_id` 重放、随后读取三者一致） |
| R6-P2-02 | §6.15.2：准备在写锁外，重建用 `submit_with(REBUILD_BUDGET)`，超时回到 `REKEY_CUT` 退避重试 | WI-09、WI-15（记录持锁时长）                                       |
| R6-P2-03 | §5.12：B 是内容寻址的多片对象，清单只放引用；上限与预检；不截断；§5.7 清单大小与 B 无关    | WI-00（向量）、WI-09                                               |

## 10. 规格自带的向量（WI-00 交付物的一部分）

放在 `apps/desktop/native/sync-protocol/tests/vectors/desk/`，Rust 测试逐个读取：

1. `jcs.json`：§2.6 列出的数字与字符串向量。
2. `rev.json`：hlc 进位、S10 与 S2、同 hlc 不同摘要的排序。
3. `digest.json`：每种单元类型一个镜像及其 `digest`；`ck_digest` 两例。
4. `keys.json`：§2.8 每种文档键的最长样例与字符集检查；§2.9 的哈希名（固定测试密钥）。
5. `envelope_v2.json`：单片与三片对象（固定 IV），含分片键带 `d`。
6. `pairing_atmd1.json`：合法、过期、多字段、错用途四例。
7. `numbers.json`：`local_no` 拆分、`ProjectKeys` 格式化与解析（含 `S<home>` 别名、合并歧义、改号不歧义）。
8. `coverage.json`：`covered`、`superset` 的正反例（含例外列表与退休）。

## 11. ADR 中被本文澄清的地方

| ADR 位置                        | 原文的问题                                                                                  | 本文的规则                                                                                                             |
| ------------------------------- | ------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| §1.1 `review_submissions`、§2.5 | 写成「只增集合、同一请求多条时 rev 较大的生效」，但表上有 `UNIQUE (project_id, request_id)` | §4：`rs` 以 `request_id` 为身份取较新，败方进冲突历史；不需要编号单元                                                  |
| §1.1 `agent_sessions`           | 「范围关闭时只发存根」与整行取较新是同一个单元，打开范围后的整行版本会与存根版本互相覆盖    | §4：拆成 `ses`、`sesx` 两个单元                                                                                        |
| §1.1 知识条目                   | 没说改 slug 怎么办；本机 ID 各机不同，Agent 照抄的 ID 用不了                                | §4：同步中拒绝改 slug；物化优先用 `origin_id`                                                                          |
| §5.3、§9 编号相撞               | 没说相撞改号产生的旧编号是否进入 `KEY_AMBIGUOUS`                                            | §6.7.2：只有合并来源的旧编号歧义；改号来源的不歧义，给 `notice`                                                        |
| §2.1 `sync_dirty`               | 写成带 `deleted` 列的四元组                                                                 | §3.1：不设唯一约束、不带删除标记，flush 读当前行判断                                                                   |
| §9.5 第 4 步                    | 没说切换后本机的流怎么编号                                                                  | §6.15、§6.14.2：切换到新空间时换新化身，未进 B 的自有事务重编进新流（新空间的流都从 `q = 1` 开始，读取方不会看到缺口） |
