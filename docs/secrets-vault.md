# 密钥库规格（vault v1）

状态：WI-00（ATM-T-1264）r1 初稿，待评审。设计依据是 [ADR-020](./adr/ADR-020-secrets-vault.md)（r4 已通过评审）；后续各 WI 照本文写代码、写测试。本文把 ADR 精确到可以实现，**不改变 ADR「已定」里的任何决定**；与 ADR 文字不一致的地方以本文为准，差异列在 §11。

同步相关的编码一律引用 [多台电脑同步协议规格](./multi-device-sync.md)（下称「同步规格」，按 `multi-device` 分支 `6fa3e570` 的 r2，正在评审；节名不变时以它的最新版为准），本文不另写一套：HLC（同步规格 §2.3）、物理时间（§2.4）、机器号（§2.1）、规范化 JSON 与摘要（§2.6）、文档键前缀 `<D>`（§2.8）、哈希名的算法（§2.9）、密钥与信封 v2（§5.1）、协议等级（§6.17）、换钥流程（§6.15）。

`native/` 指 `apps/desktop/native/`，行号对应本分支 `ayanamislover/secrets-vault`。§9 的向量由两套与 Rust 无关的实现分别算出并逐项比对（见 §9.0）。

## 0. 约定

- **必须 / 不得**是实现要求，评审与守卫按它验收；**建议**可以不照做，但偏离要在代码注释里写原因。
- 「本机条目」指只在这台电脑上的条目；「同步条目」指参与 ADR-020 §5 同步的条目。「成员」指已批准使用同步密钥的电脑。
- 字节串在文中写成小写 hex；`b64url` 是 RFC 4648 §5 的 base64url **不带补位**；`b32c` 见 §2.5。
- 时间：本机库里的时间列沿用现有写法（RFC 3339 UTC 字符串，与 `0001_schema_v1.sql` 一致）；线上的时间是 Unix 毫秒整数；文中「天、小时」按本机单调时钟计算时长。
- JSON：参与摘要或 MAC 的 JSON 一律按同步规格 §2.6 规范化（JCS）；其余 JSON 只要求能被解析，读取方遇到同一 `v` 下不认识的字段**拒绝**（与同步规格「保留在 `x`」不同：密钥库文档里不允许有不认识的字段，理由见 §4.5）。

## 1. 常量总表

实现必须把下表定义成一个模块里的常量（Rust：`vault/src/limits.rs`，新 crate `atm-vault`，见 §10），测试引用常量而不是写死数字。所有「大小」按**明文字节**定义。

| 名称 | 值 | 用在哪 |
| --- | --- | --- |
| `VAULT_FORMAT` | 1 | 全部文档与 AAD 的版本 |
| `KEYRING_FILE` | `<数据目录>/vault/keyring.dpapi` | §3.2 |
| `KEYRING_ENTROPY` | `AyanamiTaskManager/secret-vault/v1` | §3.2 |
| `RUN_DIR` | `<数据目录>/vault/run/` | §6.7 |
| `ENV_MAX` | 65,536 字节，UTF-8，无 NUL | `env` 值 |
| `FILE_MAX` | 2,097,152 字节（2 MiB） | `file` 值 |
| `NAME_MAX` | 128 个字符，`[A-Za-z0-9_.-]` | 条目名 |
| `NOTE_MAX` | 2,048 字节 UTF-8 | 备注 |
| `ITEMS_LOCAL_MAX` | 1,000 | 本机未删除条目数 |
| `SYNC_ITEMS_MAX` | 500 | 同步条目数（`SYNCED`） |
| `SYNC_BYTES_MAX` | 33,554,432 字节（32 MiB） | 同步条目值的字节和 |
| `TOMB_SOFT_MAX` | 10,000 | 墓碑与脱离标记（软上限） |
| `TOMB_PURGE_AGE` | 365 天 | 超过才清 |
| `HISTORY_KEEP` | 30 天 | `vault_item_history` |
| `HISTORY_BYTES_MAX` | 67,108,864 字节（64 MiB） | `vault_item_history` 密文字节和 |
| `AUDIT_KEEP` | 365 天或 20,000 条，先到为准 | `vault_audit` |
| `REQUEST_PENDING_MAX` | 5（每项目） | §5.3 |
| `REQUEST_TTL` | 7 天 | §5.3 |
| `GRANT_NAME` | 1～64 个字符，`[a-z0-9][a-z0-9_-]*` | 授权命令名 |
| `ARGV_MAX` | 64 项，每项 ≤ 4,096 字节 | 固定参数 |
| `EXTRA_ARGS_MAX` | 32 项，每项 ≤ 4,096 字节 | 追加参数 |
| `BINDINGS_MAX` | 32 | 一条授权绑定的条目 |
| `PLAIN_ENV_MAX` | 32 个变量，每个值 ≤ 4,096 字节 | 普通环境变量 |
| `ENV_NAME` | `[A-Za-z_][A-Za-z0-9_]{0,127}` | 变量名 |
| `TIMEOUT_DEFAULT` / `TIMEOUT_MAX` | 600 秒 / 7,200 秒 | §6.7 |
| `RUN_CONCURRENCY` | 4（每台电脑） | §6.7 |
| `CONFIRM_WAIT` | 10 分钟 | 「每次确认」 |
| `PIPE_GRACE` | 5 秒 | 主进程退出后等后代释放管道 |
| `OUTPUT_RING` | 262,144 字节（256 KiB） | 每个运行的输出缓冲 |
| `OUTPUT_CHUNK` | 8,192 字节 | MCP 一次返回的最大输出 |
| `WAIT_MAX` | 50 秒 | MCP 一次调用最长等待 |
| `LINE_MAX` | 65,536 字节 | 遮罩的单行上限 |
| `MASK_MIN` | 6 字节 | 遮罩：编码形式与行片段的最短长度 |
| `GUARD_FULL_MIN` | 8 字节 | 写入防线：完整值 |
| `GUARD_LINE_MIN` | 16 字节 | 写入防线：行片段 |
| `GUARD_BYTES_MAX` | 4,194,304 字节（4 MiB） | 写入防线模式总字节 |
| `GUARD_PATTERNS_MAX` | 20,000 | 写入防线模式数 |
| `GUARD_OLD_KEEP` | 24 小时 | 旧值留在匹配器里的时长 |
| `REVEAL_SECONDS` | 30 秒 | 界面显示后自动遮回 |
| `CLIPBOARD_CLEAR` | 30 秒 | 剪贴板清除 |
| `BODY_GC` | 7 天 | 云端旧正文回收 |
| `MEMBERS_MAX` | 64 | 清单成员（含已撤销记录前的） |
| `JOIN_TTL` | 30 分钟 | 加入申请有效期 |
| `HINT_NAMES_MAX` | 8 | begin 回执提示里的命令名 |
| `KEY_BYTES` / `NONCE_BYTES` / `TAG_BYTES` | 32 / 12 / 16 | §4 |
| `SAS_BITS` | 128 | §4.7 |
| `RECOVERY_PREFIX` | `atmv1:` | §4.8 |

## 2. 标识与编码

### 2.1 引自同步规格的部分

| 东西 | 规则 | 出处 |
| --- | --- | --- |
| `hlc` | 64 位，高 48 位毫秒、低 16 位计数；16 位小写 hex；分配与吸收照同步规格 | 同步规格 §2.3、§2.4 |
| `site` | 机器号 0～9,999；8 位小写 hex | 同步规格 §2.1 |
| JCS | RFC 8785 | 同步规格 §2.6 |
| `<D>` | `atm2/<spaceId>`；键字符集 `^[A-Za-z0-9_./-]{1,200}$` | 同步规格 §2.8 |
| `names` 钥与哈希名算法 | `HMAC-SHA256(names, 输入)` 取 hex 前若干位 | 同步规格 §2.9、§5.1 |
| 外层信封 | 信封 v2，AAD = 逻辑键 UTF-8；可变文档单片、不可变对象 ≤ 48 片 | 同步规格 §5.1 |
| `MUTABLE_MAX_PLAINTEXT` / `OBJECT_MAX_PLAINTEXT` | 114,688 / 4,194,304 字节 | 同步规格 §1 |
| CAS 0 遇 409 | 解密后逐字节比较，相同算成功 | 同步规格 §5.1、ADR-019 §7.1 |

**HLC 的分配**：密钥库的每个本机写事务（§6.1）在提交前按同步规格 §2.3 分配一次 `hlc`，并在同一事务里写回 `sync_space.hlc`；接受一个远端版本时按同步规格 §2.3 吸收。没有加入机器空间时，密钥库不分配 `hlc`（本机条目没有 `vrev`）。

### 2.2 长度前缀编码 `lp`

AAD、HKDF 的 salt/info、MAC 输入、核对码输入都用同一种编码，保证无歧义：

```text
lp(f1, f2, …, fn) = u32be(len(f1)) ‖ f1 ‖ u32be(len(f2)) ‖ f2 ‖ … ‖ u32be(len(fn)) ‖ fn
```

- 字符串字段取 UTF-8 字节；整数字段取**十进制 ASCII**，无前导零、无符号（`0` 写成 `30`）；公钥字段取 X25519 原始 32 字节；摘要、ID 等文中写成 hex 的，取 hex 字符串的 ASCII（不是解码后的字节）。
- 每个用法的字段顺序见 §4.3。不得省略空字段（空字段编码为 `00000000`）。

### 2.3 版本号 `vrev`

- `vrev = (hlc, site, wid)`，按三元组数值比较；`wid` 是每次写入取的 16 个系统随机字节。
- 编码：`<hlc 16 hex>.<site 8 hex>.<wid 32 hex>`，共 58 个字符，小写，定宽，字符串字典序与数值序相同。
- 不含任何内容摘要（ADR-020 §5.5）。诚实写入下 `vrev` 相同即同一次写入；`vrev` 相同而正文不同按 §6.2 的完整性错误处理。

### 2.4 其他标识

| 标识 | 格式 | 说明 |
| --- | --- | --- |
| 条目 ID、授权 ID、申请 ID（本机）、运行 ID、使用记录 ID | 26 位 Crockford ULID（与现有 ID 同一生成器） | 本机库主键 |
| `vdid` | `vd` + hex(SHA-256(身份公钥)) 前 20 位，共 22 个字符 | 电脑的密钥库身份；只由公钥决定 |
| 加入申请 ID `jid` | 16 个系统随机字节的小写 hex（32 位） | `<D>/v/j/<jid>`（§4.5） |
| `V`（条目的文档名） | `HMAC-SHA256(names, "vault:" + 条目 ID)` 的 hex 前 20 位 | 与同步规格 §2.9 的 `E` 同一算法、不同前缀 |
| 正文地址 | hex(SHA-256(`nonce ‖ 密文`)) 64 位 | `<D>/v/c/<地址>`；密文含随机 nonce，所以每次写入的地址都不同 |

### 2.5 `b32c`

Crockford base32 字母表 `0123456789ABCDEFGHJKMNPQRSTVWXYZ`，按字节流从高位起每 5 位一个字符，末尾不足 5 位补 0 位；输出大写、不加补位。解码时先转大写，把 `O` 当 `0`、`I` `L` 当 `1`，去掉 `-` 与空白，然后要求长度正好。

## 3. 数据模型

### 3.1 迁移

全部新表在一个迁移里，文件名取同步迁移 `0002_multi_device_sync.sql`（同步规格 §3）之后的下一个号：`0003_secrets_vault.sql`。迁移只建表与索引，不改任何已有表。

```sql
-- 条目。值与备注只在 cipher 里（§4.4）。sstate 见 §5.1。
CREATE TABLE vault_items (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('env','file')),
  size INTEGER NOT NULL,                 -- 值的明文字节数；DELETED 为 0
  binary INTEGER NOT NULL DEFAULT 0,     -- file 值不是合法 UTF-8 时为 1（不进写入防线）
  sstate TEXT NOT NULL CHECK (sstate IN ('LOCAL','SYNCED','DETACHED','DELETED')),
  vrev TEXT,                             -- 已接受的最高版本（高水位，§2.3）；从未同步过为 NULL
  local_dirty INTEGER NOT NULL DEFAULT 0,-- DETACHED 之后本机又改过
  tomb_local INTEGER NOT NULL DEFAULT 0, -- DELETED 且这次删除只在本机（DETACHED 时删除）
  lk_ver INTEGER,                        -- 加密用的 LK 版本；DELETED 为 NULL
  nonce BLOB, cipher BLOB,               -- DELETED 为 NULL
  last_used_at TEXT,                     -- 写入防线装载顺序（§6.9）
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  CHECK ((sstate = 'DELETED') = (cipher IS NULL)),
  CHECK (sstate = 'LOCAL' OR vrev IS NOT NULL)
);
CREATE INDEX ix_vault_items_name ON vault_items(name) WHERE sstate <> 'DELETED';

-- 被覆盖、被删除、换钥时未纳入的旧值。
CREATE TABLE vault_item_history (
  id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,                 -- 不设外键：条目行可能已经不在
  name TEXT NOT NULL, kind TEXT NOT NULL,
  vrev TEXT,                             -- 这一版的版本号（本机条目为 NULL）
  reason TEXT NOT NULL CHECK (reason IN ('OVERWRITTEN','DELETED','DETACHED_LOCAL','REKEY','RECONCILE')),
  source_site INTEGER,                   -- 覆盖它的版本的 site（提示用）
  lk_ver INTEGER NOT NULL, nonce BLOB NOT NULL, cipher BLOB NOT NULL,
  bytes INTEGER NOT NULL,                -- length(cipher)，容量统计用
  pinned INTEGER NOT NULL DEFAULT 0,     -- 换钥进行中被自有写入记录引用（§6.13）
  created_at TEXT NOT NULL, expires_at TEXT NOT NULL
);
CREATE INDEX ix_vault_history_expiry ON vault_item_history(pinned, created_at);

-- 授权命令。字段即 §6.10 的权限字段。
CREATE TABLE vault_grants (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) DEFERRABLE INITIALLY DEFERRED,
  name TEXT NOT NULL,
  program TEXT NOT NULL,                 -- 绝对路径（§6.11）
  interpreter TEXT,                      -- .cmd/.bat 时是系统目录下 cmd.exe 的绝对路径，否则 NULL
  argv_json TEXT NOT NULL,               -- JSON 字符串数组（不含程序本身）
  cwd_rel TEXT NOT NULL,                 -- 相对绑定路径，'.' 表示根
  allow_extra_args INTEGER NOT NULL,
  env_json TEXT NOT NULL,                -- 普通环境变量 {名: 值}
  bindings_json TEXT NOT NULL,           -- [{item, env, as: 'env'|'file'}]
  confirm_each INTEGER NOT NULL,
  session_id TEXT,                       -- 限定会话
  expires_at TEXT,
  timeout_s INTEGER NOT NULL,
  def_digest TEXT NOT NULL,              -- §6.10，随定义自动重算
  approved_digest TEXT,                  -- 用户批准时的 def_digest；NULL = 从未批准
  status TEXT NOT NULL CHECK (status IN ('ACTIVE','REVOKED')),
  from_request TEXT,                     -- 来自哪条申请
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX ux_vault_grants_name ON vault_grants(project_id, name) WHERE status = 'ACTIVE';

-- Agent 的授权申请。
CREATE TABLE vault_requests (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) DEFERRABLE INITIALLY DEFERRED,
  session_id TEXT, agent_id TEXT,
  name TEXT NOT NULL, argv_json TEXT NOT NULL, cwd_rel TEXT NOT NULL,
  secrets_json TEXT NOT NULL,            -- 条目名数组（可以不存在）
  reason TEXT NOT NULL,                  -- ≤ 1,000 字符，过写入防线
  state TEXT NOT NULL CHECK (state IN ('PENDING','APPROVED','REJECTED','EXPIRED')),
  grant_id TEXT,
  created_at TEXT NOT NULL, decided_at TEXT, expires_at TEXT NOT NULL
);
CREATE INDEX ix_vault_requests_pending ON vault_requests(project_id, state);

-- 运行。不存输出与追加参数。
CREATE TABLE vault_runs (
  id TEXT PRIMARY KEY,
  grant_id TEXT NOT NULL, grant_digest TEXT NOT NULL,
  project_id TEXT NOT NULL, session_id TEXT, agent_id TEXT,
  state TEXT NOT NULL CHECK (state IN ('WAITING_USER','STARTING','RUNNING','EXITED','FAILED','TIMEOUT','CANCELLED','DENIED','INTERRUPTED')),
  fail_reason TEXT,                      -- §5.4
  dir_path TEXT,                         -- 私有目录（只在有 file 绑定时）
  dir_state TEXT NOT NULL CHECK (dir_state IN ('NONE','PLANNED','PRESENT','REMOVED','REMOVE_FAILED')),
  pid INTEGER, birth TEXT,               -- 出生标识，写法同派单（native/dispatch/src/process.rs）
  exit_code INTEGER, out_bytes INTEGER NOT NULL DEFAULT 0, extra_args INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, started_at TEXT, ended_at TEXT
);
CREATE INDEX ix_vault_runs_open ON vault_runs(state) WHERE state IN ('WAITING_USER','STARTING','RUNNING');
CREATE INDEX ix_vault_runs_dir ON vault_runs(dir_state) WHERE dir_state IN ('PLANNED','PRESENT','REMOVE_FAILED');

-- 使用记录：只有允许字段（§6.14）。
CREATE TABLE vault_audit (
  id TEXT PRIMARY KEY, at TEXT NOT NULL,
  principal TEXT NOT NULL CHECK (principal IN ('USER','AGENT','SYSTEM')),
  agent_id TEXT, session_id TEXT,
  action TEXT NOT NULL,                  -- §6.14 的动作表
  item_ids_json TEXT NOT NULL DEFAULT '[]',
  grant_id TEXT, grant_digest TEXT, run_id TEXT,
  extra_args INTEGER, result TEXT NOT NULL
);
CREATE INDEX ix_vault_audit_at ON vault_audit(at);

-- 同步：本机所知的成员。
CREATE TABLE vault_devices (
  vdid TEXT PRIMARY KEY, pk BLOB NOT NULL, name TEXT NOT NULL,
  trust TEXT NOT NULL CHECK (trust IN ('SELF','DIRECT','MANIFEST')),
  approved_by TEXT, via TEXT NOT NULL CHECK (via IN ('ANCHOR','SAS','RECOVERY')),
  joined_at TEXT NOT NULL, revoked_at TEXT
);

-- 同步：单行状态。
CREATE TABLE vault_meta (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  sstate TEXT NOT NULL CHECK (sstate IN ('OFF','JOINING','ACTIVE','REKEYING')),
  space_id TEXT, epoch INTEGER, manifest_ver INTEGER NOT NULL DEFAULT 0,
  jid TEXT, join_expires_at TEXT,
  rpk BLOB, rv INTEGER,                  -- 当前恢复公钥与版本
  rauth_pending INTEGER NOT NULL DEFAULT 0, -- 换空间后还没有 K_rauth(S)（§6.6）
  lk_wrap_json TEXT,                     -- 本机 LK 的恢复封装（§4.6），随整库备份
  updated_at TEXT NOT NULL
);

-- 同步：每个条目本机最近一次自有写入（ADR-020 §5.7）。
CREATE TABLE vault_own_writes (
  item_id TEXT PRIMARY KEY,
  vrev TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('active','deleted','detached')),
  history_id TEXT,                       -- active 且已被覆盖时，正文所在的历史行；仍是当前值时为 NULL
  uploaded INTEGER NOT NULL DEFAULT 0
);

-- 同步：待上传的文档。外层明文一次生成、原样重传（§6.3）。
CREATE TABLE vault_outbox (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  doc_key TEXT NOT NULL,                 -- 不含 <D> 的逻辑键，如 v/i/<V>
  space_id TEXT NOT NULL,
  mutable INTEGER NOT NULL,              -- 1：按修订号 CAS；0：CAS 0
  plaintext BLOB NOT NULL,               -- 外层信封里的明文（§4.5 的 JSON）
  item_id TEXT, vrev TEXT,
  state TEXT NOT NULL CHECK (state IN ('PENDING','DONE')),
  created_at TEXT NOT NULL
);
CREATE INDEX ix_vault_outbox_pending ON vault_outbox(state, seq);

-- 换钥：冻结时的快照（§6.5）。
CREATE TABLE vault_rekey (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  role TEXT NOT NULL CHECK (role IN ('INITIATOR','RETAINER')),
  step TEXT NOT NULL,
  old_space TEXT NOT NULL, new_space TEXT,
  bv_json TEXT NOT NULL,                 -- [{id, r, s}]，按 id 排序
  created_at TEXT NOT NULL
);
CREATE TABLE vault_rekey_items (         -- 冻结时 SYNCED/DELETED/DETACHED 行的拷贝
  id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, sstate TEXT NOT NULL,
  vrev TEXT NOT NULL, lk_ver INTEGER, nonce BLOB, cipher BLOB
);
```

### 3.2 `keyring.dpapi`

- 文件 = `CryptProtectData(明文, entropy = KEYRING_ENTROPY, 无提示, CRYPTPROTECT_UI_FORBIDDEN)` 的输出原样字节。DPAPI 入口改成显式传 entropy（`native/sync/src/dpapi.rs:7` 目前写死同步的 entropy，WI-01 改成参数；同步那一处传原值，密文不变）。
- 明文是 JCS 的 JSON：

```json
{
  "v": 1,
  "lk": [{ "ver": 1, "key": "<b64url 32 字节>" }],
  "id": { "sk": "<b64url 32 字节>", "pk": "<b64url 32 字节>" },
  "vk": [{ "space": "<spaceId>", "e": 0, "key": "<b64url 32 字节>" }],
  "rauth": [{ "space": "<spaceId>", "key": "<b64url 32 字节>" }]
}
```

- `lk`：**保留全部版本**（同一台电脑恢复旧备份要用旧 LK）；`ver` 从 1 递增；当前版本是最大的。
- `id`：密钥库身份，打开同步时生成；没打开过为 `null`。
- `vk`：只保留当前空间未退役的纪元；换纪元或换空间后，旧的在新状态提交之后删除。
- `rauth`：只保留当前空间的那一把（§6.6）；换空间后旧的删除。
- 写入：写 `keyring.dpapi.<pid>.tmp`，`FlushFileBuffers`，再 `MoveFileExW(…, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`；目录与文件设仅当前用户 + SYSTEM 的受保护 ACL（`D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;<用户 SID>)`，目录带继承标志，文件不带）。
- 打开时自检：对 16 个随机字节做一次 protect→unprotect 往返，且密文里不含这 16 个字节；失败 → 整个密钥库 `VAULT_UNAVAILABLE`。文件存在但解不开（换了 Windows 用户或电脑）→ 同样不可用，界面提示「用恢复码打开」（§6.6）。
- **与库的一致性**：钥匙变化（新 LK、新 VK、新 `rauth`）必须先写 keyring、再提交引用它的库事务；库事务失败时 keyring 里多出的钥匙无害（下次启动不清理，体积可忽略）。反过来的顺序不得出现（库里引用了 keyring 里没有的钥匙）。

### 3.3 不进的路径

这些表**不得**被下列路径读写，各有守卫（ADR-020 §2.2）：

| 路径 | 规则 | 守卫 |
| --- | --- | --- |
| `events`、`global_feed`、`search_docs` | 密钥库服务不调用 `store/src/events.rs`、`store/src/search.rs` 的写入函数 | 扫描 `vault` 模块与 `service/src/vault/` 的调用 |
| 项目导出 | 最终包里每张 `vault_*` 表零行（`package.rs:372` 建库会带空表） | 从有密钥库数据的源库导出，枚举包里全部 `vault_*` 表；阳性对照复制一行 |
| 按范围恢复 | `restore.rs:33` 的 `PROJECT_TABLES` 与知识恢复的表清单不含 `vault_` | 静态断言 |
| ADR-019 账本捕获 | 同步规格 §3.3 的触发器生成器的表清单不含 `vault_` | 静态断言 + 开同步后改条目，发件表无记录 |
| 项目永久删除 | 与现有写法一致（`store/src/purge.rs:597-602` 逐表 `DELETE`，库里不用 `ON DELETE CASCADE`）：同一事务删除该项目的 `vault_grants`、`vault_requests`、`vault_runs`；条目不属于项目，不动 | purge 用例断言三张表无残留 |
| settings 表、`daemon.json`、状态接口 | 不含任何钥匙或值 | 沿用 `native/sync/tests/connector.rs:139`、`:162` 的写法 |

## 4. 加密格式

### 4.1 密钥与派生

全部 HKDF 都是 HKDF-SHA256，输出 32 字节；`salt`、`info` 是字符串时取 UTF-8。

| 钥 | 输入 | salt | info |
| --- | --- | --- | --- |
| 本机条目钥 `K_local` | LK | `atm-vault-local/v1` | `item` |
| 同步子钥 `K_item` / `K_ptr` / `K_meta` | VK_e | `lp("atm-vault-sync/v1", spaceId, e)` | `item` / `ptr` / `meta` |
| 封装钥 `K_wrap` | X25519 共享秘密（32 字节） | `atm-vault-wrap/v1` | 该封装的 AAD 字节（§4.3） |
| 恢复私钥 `rsk` | R（32 字节） | `atm-vault-recovery/v1` | `x25519` |
| 恢复认证钥 `K_rauth(S)` | R | `atm-vault-rauth/v1` | spaceId `S`（24 位 hex 字符串） |

- LK、VK、身份私钥、R、`wid`、`jid`、nonce、临时私钥：一律取系统随机源（同 `sync-protocol/src/crypto.rs` 的 `random_bytes`），取不到就拒绝这次操作，不退回别的来源。
- X25519 私钥按 RFC 7748 使用（钳位由 X25519 函数完成，存的是原始 32 字节）。共享秘密全零（对方给的是低阶点）→ 拒绝。
- `names` 钥按同步规格 §5.1 由空间密钥派生，只用来算 `V`（§2.4）。

### 4.2 AEAD

- AES-256-GCM，nonce 12 字节（系统随机，每次加密新取），tag 16 字节。
- **密封值** `sealed = nonce ‖ ciphertext ‖ tag`。库里拆成 `nonce` 与 `cipher`（= `ciphertext ‖ tag`）两列；线上 JSON 用 `n` = b64url(nonce)、`c` = b64url(ciphertext ‖ tag)。
- 解密先取 AAD（§4.3，全部字段解密前可得），认证失败一律当作「没有这份文档」，不报给 Agent，只记诊断。

### 4.3 AAD 与 MAC 的字节编码

都是 `lp(…)`（§2.2）。第一个字段是标签，标签里带格式版本。

| 用途 | 字段（按顺序） | 解密前从哪来 |
| --- | --- | --- |
| 本机条目 | `"vault-local-item/1"`, 条目 ID, `lk_ver`, `kind` | 库里同一行 |
| 指针 | `"vault-ptr/1"`, spaceId, e, `"v/i/" + V` | 文档键与外层明文的 `e` |
| 清单 | `"vault-meta/1"`, spaceId, e, `"v/m"` | 同上 |
| 正文 | `"vault-item/1"`, spaceId, e, 条目 ID, `vrev` | 条目 ID 与 `vrev` 取自**已认证**的指针 |
| 成员封装 | `"vault-wrap-member/1"`, spaceId, e, 发送方公钥, 接收方公钥 | 发送方公钥在封装文档明文里；接收方是自己 |
| VK 的恢复封装 | `"vault-wrap-recovery-vk/1"`, spaceId, e, `rv`, 临时公钥, 恢复公钥 | 封装文档明文里 |
| LK 的恢复封装 | `"vault-wrap-recovery-lk/1"`, spaceId, `vdid`, `lk_ver`, `rv`, 临时公钥, 恢复公钥 | `vault_meta.lk_wrap_json` 明文里 |

**恢复 MAC**：`mac = HMAC-SHA256(K_rauth(S), lp("vault-rmac/1", AAD, nonce ‖ ciphertext ‖ tag))`，hex 64 位。VK 与 LK 的恢复封装都带；`S` 就是 AAD 里的 spaceId。验证用常量时间比较，**先验 MAC 再解封装**。

封装（三种）的明文是 32 字节原始钥匙，AEAD 钥 = `K_wrap`（HKDF info 就是这一行的 AAD 字节），AEAD 的 AAD 也是同一串字节。所以 `key_kind`（`vk` / `lk`）、空间、纪元或电脑与 `lk_ver` 同时绑在钥匙派生、AEAD 与 MAC 上，互换任何一项都解不开或验不过（§9.6 有互换向量）。

### 4.4 本机条目密文

- 明文 = JCS `{"note": 备注, "v": 1, "value": b64url(值字节)}`。
- `vault_items.nonce`、`cipher` = §4.2；钥 `K_local`（当前 LK 版本）；AAD = §4.3「本机条目」。
- 历史行（`vault_item_history`）与快照行（`vault_rekey_items`）用同一格式、同一 AAD（条目 ID 是原条目的 ID）。
- 轮换 LK：一个写事务里把 `vault_items`、`vault_item_history`、`vault_rekey_items` 全部行用新版本重新加密，`lk_ver` 改成新版本。

### 4.5 云端文档

全部在 `<D>/v/` 下，外层是同步规格 §5.1 的信封 v2。下表是**外层明文**（一律 JCS）。字段全部必需；同一 `v` 下出现不认识的字段**拒绝**这份文档（密钥库文档里出现多余字段只可能是伪造或版本错配，不值得保留）。

| 键 | 写法 | 外层明文 | 内层明文（AEAD 之后） |
| --- | --- | --- | --- |
| `v/m` | 可变，按修订号 CAS | `{"c","e","k":"vm","n","v":1}` | 清单，见下 |
| `v/j/<jid>` | CAS 0 | `{"at","jid","k":"vj","name","pk","v":1,"vdid"}` | — |
| `v/w/<e>/<vdid>` | CAS 0 | `{"c","e","fpk","from","k":"vw","n","to","v":1}` | 32 字节 VK_e |
| `v/r/<e>.<rv>` | CAS 0 | `{"c","e","epk","k":"vr","mac","n","rpk","rv","v":1}` | 32 字节 VK_e |
| `v/i/<V>` | 可变，按修订号 CAS | `{"c","e","k":"vi","n","v":1}` | 指针，见下 |
| `v/c/<地址>` | CAS 0 | `{"c","e","k":"vc","n","v":1}` | 正文，见下 |

- `pk`、`fpk`、`epk`、`rpk` 是 b64url 的 32 字节公钥；`at` 是 Unix 毫秒；`name` ≤ 64 个字符（电脑名）；`from`、`to`、`vdid` 是 §2.4 的 `vdid`，读取方必须核对 `vdid` 与对应公钥相符。
- **指针**内层：`{"b": 正文地址 | null, "id": 条目 ID, "r": vrev, "s": "active" | "deleted" | "detached", "v": 1}`；`s = "active"` 时 `b` 必须非空，其余必须为 `null`。
- **正文**内层：`{"id", "kind", "name", "note", "v": 1, "value": b64url(值字节)}`。
- **清单**内层：

```json
{
  "v": 1,
  "ver": 7,
  "level": 1,
  "members": [
    { "id": "vd…", "pk": "<b64url>", "name": "台式机", "by": null, "via": "anchor", "at": 1765400000000 },
    { "id": "vd…", "pk": "<b64url>", "name": "笔记本", "by": "vd…", "via": "sas", "at": 1765400100000 }
  ],
  "revoked": [],
  "rpk": "<b64url> | null",
  "rv": 1,
  "rauth": "<b64url 32 字节> | null"
}
```

  `members` 按 `id` 排序，最多 `MEMBERS_MAX`；`via` ∈ `anchor` / `sas` / `recovery`；`rauth` 是当前空间的 `K_rauth(S)`（§6.6），换空间后用户补输入恢复码之前为 `null`；`rpk` 与 `rv` 是当前恢复公钥与版本，没有恢复码时 `rpk = null`、`rv = 0`。
- **大小**：正文内层最大约 2,799,000 字节（值 2 MiB 经 b64url 2,796,203 字节，加名字 ≤ 512、备注 ≤ 2,048 与字段）；外层再经 b64url 约 3,732,000 字节，低于 `OBJECT_MAX_PLAINTEXT`（4,194,304）。指针外层约 400 字节；清单 64 个成员约 30 KB，低于 `MUTABLE_MAX_PLAINTEXT`。写入方按明文检查，不会在上传时才超限。

### 4.6 封装

| 封装 | 发送方私钥 | 接收方公钥 | 存在哪 |
| --- | --- | --- | --- |
| 成员封装 | 发送方的身份私钥（静态） | 接收方身份公钥 | `v/w/<e>/<vdid>` |
| VK 的恢复封装 | 每次新取的临时私钥 | 恢复公钥 | `v/r/<e>.<rv>`，带 `mac` |
| LK 的恢复封装 | 每次新取的临时私钥 | 恢复公钥 | `vault_meta.lk_wrap_json`，带 `mac` |

`lk_wrap_json` = JCS `{"c","epk","k":"lr","lk_ver","mac","n","rpk","rv","space","v":1,"vdid"}`。接收方解开成员封装时，要求 `fpk` 是本机 `vault_devices` 里未撤销的成员（`DIRECT` 或 `MANIFEST`）。

### 4.7 核对码

```text
sas = b32c( SHA-256( lp("atm-vault-sas/v1", level, spaceId, jid, 申请方公钥, 批准方公钥) )[0..16] )
```

16 字节 = 128 位，`b32c` 得 26 个字符，显示成 `5-5-5-5-6` 分组（例 `3ZY6Q-GEKJM-10XED-3H62E-FGDA6R`）。两边各自用自己算的结果显示，用户核对的是整串。

### 4.8 恢复码

```text
R = 32 个系统随机字节
check = SHA-256("atmv1" ‖ R)[0..2]
恢复码 = "atmv1:" + 每 5 个字符一组用 "-" 连接( b32c(R ‖ check) )
```

`R ‖ check` 是 34 字节 = 272 位，`b32c` 得 55 个字符（最后一个字符的低 3 位是补的 0），11 组。解析：去掉前缀，按 §2.5 解码成 34 字节，核对 `check`，不符 → `VAULT_RECOVERY_CODE_INVALID`（只说「恢复码有误，请检查」，不说哪一位）。

## 5. 状态机

### 5.1 条目（`vault_items.sstate`）

| 从 | 事件 | 到 | 同时做 |
| --- | --- | --- | --- |
| （无） | 新建，不同步 | `LOCAL` | — |
| （无） | 新建，勾选同步 | `SYNCED` | 新 `vrev`；自有写入记录；上传 |
| `LOCAL` | 改值 / 改名 / 改备注 | `LOCAL` | 旧值进历史 `OVERWRITTEN` |
| `LOCAL` | 勾选同步 | `SYNCED` | 新 `vrev`；上传 |
| `LOCAL` | 删除 | （行删除） | 值进历史 `DELETED` |
| `SYNCED` | 本机改 | `SYNCED` | 新 `vrev`；旧值进历史；上传 |
| `SYNCED` | 本机删除 | `DELETED` | 新 `vrev`；`deleted` 指针；值进历史 |
| `SYNCED` | 本机停止同步 | `DETACHED` | 新 `vrev`；`detached` 指针 |
| `SYNCED` | 收到较新 `active` | `SYNCED` | 吸收 HLC；本机旧值进历史（`OVERWRITTEN`，记 `source_site`） |
| `SYNCED` | 收到较新 `deleted` | `DELETED` | 值进历史 |
| `SYNCED` | 收到较新 `detached` | `DETACHED` | — |
| `DETACHED` | 本机改 | `DETACHED` | `local_dirty = 1`；不上传，不改 `vrev` |
| `DETACHED` | 本机「重新同步」 | `SYNCED` | 新 `vrev`；当前值作为 `active` 上传；`local_dirty = 0` |
| `DETACHED` | 收到较新 `active` | `SYNCED` | `local_dirty = 1` 时本机值进历史 `DETACHED_LOCAL`；提示 |
| `DETACHED` | 收到较新 `deleted` | `DELETED` | 值进历史 |
| `DETACHED` | 本机删除 | `DELETED` | `tomb_local = 1`；不上传；值进历史 |
| `DELETED` | 收到较新 `active` | `SYNCED` | `tomb_local = 0`；提示「已删除的条目被另一台电脑恢复」 |
| `DELETED` | 收到较新 `detached` | `DELETED` | 只推进 `vrev` |

- 「较新」= 指针的 `vrev` 大于本行 `vrev`；不大于的一律忽略（§6.2）。
- `DELETED` 行保留到 §6.13 的墓碑清理；它的 `vrev` 是回放防线。
- 本机写入都在一个写事务里完成（§6.1）。

### 5.2 授权命令

授权行只有两个持久状态：`ACTIVE`、`REVOKED`（终态）。能不能运行由下面的条件现算，`list` 与错误都给出第一条不满足的原因：

| 序 | 条件 | 不满足时的 `status` / 错误 `reason` |
| --- | --- | --- |
| 1 | `status = ACTIVE` | `REVOKED` |
| 2 | `approved_digest = def_digest` | `NEEDS_APPROVAL` |
| 3 | `expires_at` 为空或晚于现在 | `EXPIRED` |
| 4 | `session_id` 为空，或等于发起会话且会话未关闭 | `SESSION` |
| 5 | 每个绑定的条目存在且 `sstate ∈ {LOCAL, SYNCED, DETACHED}` | `MISSING_ITEM`（条目正在同步下载时 `SYNCING`） |
| 6 | `program`（以及 `interpreter`）文件存在 | `INVALID_PROGRAM` |
| 7 | 密钥库可用 | `VAULT_UNAVAILABLE` |

- 用户在界面上保存授权 = 同一个 USER 动作里写定义并令 `approved_digest = def_digest`；界面在保存前显示完整的程序、参数、目录、绑定。
- 批准 Agent 的申请：生成 `ACTIVE` 授权（`from_request` 指回申请），申请变 `APPROVED`。
- 任何不经用户的代码路径改了定义（迁移、格式升级），`def_digest` 重算后与 `approved_digest` 不等 → `NEEDS_APPROVAL`。

### 5.3 申请（`vault_requests.state`）

`PENDING` →（用户批准）`APPROVED` ｜（用户拒绝）`REJECTED` ｜（满 `REQUEST_TTL`）`EXPIRED`。每项目 `PENDING` 达到 `REQUEST_PENDING_MAX` 时新申请返回 `SECRET_REQUEST_LIMIT`。同一项目、同名、同 `argv`、同 `secrets` 的 `PENDING` 申请已存在时，返回那一条（幂等），不新建。

### 5.4 运行（`vault_runs.state`）

```text
           ┌──────────── 用户拒绝 / CONFIRM_WAIT 超时 ───────────► DENIED
WAITING_USER ── 用户点「运行」──┐
                                ▼
(无确认) ─────────────────► STARTING ── 起进程失败 ─────────────► FAILED
                                │
                                └─ 出生标识已提交 ─► RUNNING ─┬─ 退出 ─► EXITED（exit_code）
                                                              ├─ 超时 ─► TIMEOUT
                                                              └─ 取消 ─► CANCELLED
宿主启动时，凡是 WAITING_USER / STARTING / RUNNING ─────────────────► INTERRUPTED
```

`fail_reason` 取值：`GRANT_CHANGED`、`ITEM_MISSING`、`DIR_ACL`、`DIR_CREATE`、`JOB`、`CREATE_PROCESS`、`BIRTH_RECORD`、`CWD`。`dir_state` 独立推进：`NONE`（没有 file 绑定）或 `PLANNED` → `PRESENT` → `REMOVED`／`REMOVE_FAILED`（§6.7）。

### 5.5 密钥库同步（`vault_meta.sstate`）

| 从 | 事件 | 到 |
| --- | --- | --- |
| `OFF` | 本机是空间里第一台打开密钥库同步的（`v/m` 不存在） | `ACTIVE`（锚，§6.4） |
| `OFF` | `v/m` 已存在，用户点「使用同步的密钥」 | `JOINING` |
| `JOINING` | 收到给本机的成员封装、用户在本机确认核对码 | `ACTIVE` |
| `JOINING` | 满 `JOIN_TTL` 或用户取消 | `OFF` |
| `OFF` | 用恢复码加入（§6.6） | `ACTIVE` |
| `ACTIVE` | ADR-019 撤销第 1 步冻结（发起方）或粘贴新配对码切面（保留方） | `REKEYING` |
| `REKEYING` | §6.5 的切换事务提交 | `ACTIVE`（新空间） |
| `ACTIVE` | 用户关闭密钥库同步 | `OFF`（全部 `SYNCED` 条目改 `DETACHED`，不写云端；钥匙保留在 keyring） |

`rauth_pending` 是独立标志（§6.6）。`JOINING` 与 `OFF` 时不读写任何 `v/` 文档，只有 `JOINING` 读 `v/w/<e>/<自己的 vdid>` 与 `v/m`。
