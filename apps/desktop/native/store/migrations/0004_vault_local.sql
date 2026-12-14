-- 加密密钥库阶段 A：本机密钥库（ADR-020；规格 docs/secrets-vault.md §3.1，WI-01）。
-- 只建表与索引，不改任何已有表。表结构照抄规格 §3.1 的 `<n>_vault_local.sql`；编号按「合入时取下一个空号」取 0003
-- （0002 已被多台电脑同步占用）。阶段 B 的 `<m>_vault_sync.sql` 属于第 II 部分（WI-08）。
-- 为第 II 部分预留的列与枚举值（`mode` 的 SYNCED / DETACHED、`vrev`、历史的 `vrev`、`source_site` 与
-- 原因 DETACHED_LOCAL / REKEY / RECONCILE）按规格 §0.1 E7：阶段 A 只建列、不使用。
-- 这些表不产生事件、不进全局流与搜索、不进项目包、不被按范围恢复、不被 ADR-019 账本捕获（规格 §3.3）。

-- 本机钥匙状态（单行）。keyring 里有哪几把 LK 不决定哪一把在用；在用的只看 lk_active（§3.2）。
CREATE TABLE vault_local (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  lk_active INTEGER NOT NULL,            -- 全部密文行都用这一版（§4.4 的不变量）
  version_seq INTEGER NOT NULL DEFAULT 0, -- 用户可见版本号的来源，只增（§6.1「版本号」）
  updated_at TEXT NOT NULL
);

-- 条目的本机值。只有本机持有值的条目才有一行；同步状态在 vault_sync（阶段 B），两者的关系见下面的不变量。
CREATE TABLE vault_items (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('env','file')),
  size INTEGER NOT NULL,                 -- 值的明文字节数
  binary INTEGER NOT NULL DEFAULT 0,     -- file 值不是合法 UTF-8 时为 1（不进写入防线）
  mode TEXT NOT NULL CHECK (mode IN ('LOCAL','SYNCED','DETACHED')),
  vrev TEXT,                             -- 这份值是哪个同步版本的内容；本机自己的值（LOCAL，或脱离后本机改过）为 NULL
  lk_ver INTEGER NOT NULL, nonce BLOB NOT NULL, cipher BLOB NOT NULL,
  version INTEGER NOT NULL,              -- 用户路由的乐观并发（§8.3）；取值规则见 §6.1「版本号」
  last_used_at TEXT,                     -- 写入防线装载顺序（§6.9）
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  CHECK (mode <> 'LOCAL' OR vrev IS NULL),
  CHECK (mode <> 'SYNCED' OR vrev IS NOT NULL)
);
CREATE INDEX ix_vault_items_name ON vault_items(name);

-- 被覆盖、被删除、换钥时未纳入的旧值。
CREATE TABLE vault_item_history (
  id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,                 -- 不设外键：条目行可能已经不在
  name TEXT NOT NULL, kind TEXT NOT NULL,
  vrev TEXT,                             -- 这份值的同步版本（本机自己的值为 NULL）
  reason TEXT NOT NULL CHECK (reason IN ('OVERWRITTEN','DELETED','DETACHED_LOCAL','REKEY','RECONCILE')),
  source_site INTEGER,                   -- 覆盖它的版本的 site（提示用）
  lk_ver INTEGER NOT NULL, nonce BLOB NOT NULL, cipher BLOB NOT NULL,
  bytes INTEGER NOT NULL,                -- length(cipher)，容量统计用
  pinned INTEGER NOT NULL DEFAULT 0,     -- 暂不清理（§0.1 E5）：阶段 A 不置 1；撤销换空间期间被自有写入记录引用的置 1（§6.5）
  created_at TEXT NOT NULL, expires_at TEXT NOT NULL
);
CREATE INDEX ix_vault_history_expiry ON vault_item_history(pinned, created_at);
CREATE INDEX ix_vault_history_item ON vault_item_history(item_id, vrev);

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
  version INTEGER NOT NULL,              -- 同上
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

-- 运行。不存输出与追加参数。project_id 不设外键：项目永久删除后，目录还没清完的行要留下（§3.3）。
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
CREATE INDEX ix_vault_runs_project ON vault_runs(project_id, state);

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
