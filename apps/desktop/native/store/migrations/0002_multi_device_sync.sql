-- 多台电脑同步（机器空间 v1）的 schema（ADR-019；规格 docs/multi-device-sync.md §3；WI-02）。
-- 只加表、加可空列、加触发器，不改任何已有行的值（ADR-019「与既有 ADR 的关系」ADR-009 一条）。
-- 已有的 sync_state、sync_processed、sync_published 属于手机同步，不改、不复用。
-- 从未开启同步的库里 sync_space 没有行、sync_scope 没有行：触发器什么都不写，现有行为不变。

-- ===== 3.1 新表 =====

-- 本机在机器空间里的身份。没有加入任何空间时没有这一行。秘密（空间密钥、中继 token）不进库（DPAPI 文件，ADR-017）。
CREATE TABLE sync_space (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  space_id TEXT NOT NULL, device_id TEXT NOT NULL, site INTEGER NOT NULL,
  inc TEXT NOT NULL,                -- 本次运行的化身，启动与换钥切换时改写
  level INTEGER NOT NULL,
  hlc TEXT NOT NULL,                -- §2.3，16 hex；只有 §2.3.1 的 tx_hlc / absorb_hlc 读写
  state TEXT NOT NULL CHECK (state IN ('ACTIVE','PAUSED','REVOKED','REKEYING')),
  joined_at TEXT NOT NULL
);

-- 每个项目（project_id = '' 表示知识库）在空间里的状态。
CREATE TABLE sync_projects (
  project_id TEXT PRIMARY KEY,
  p_hash TEXT NOT NULL,             -- §2.9 P；知识库为 'kb'
  state TEXT NOT NULL CHECK (state IN ('ACTIVE','PAUSED','LEFT','RECONCILING','DETACHED','REKEY_CUT')),
  cm_revision INTEGER NOT NULL DEFAULT 0, cm_gen INTEGER NOT NULL DEFAULT 0,
  installed_space TEXT,             -- 基础证明（§6.8）：本机原始状态包含空间 installed_space 第 basis_gen 代清单的全部效果
  basis_gen INTEGER,                --   两列同时为 NULL = 还没有基础；只在安装、安装判断、自己发布、换钥切换的事务里写
  policy_gen INTEGER NOT NULL DEFAULT 0, history_floor_ms INTEGER NOT NULL DEFAULT 0,
  last_seen_relay_at TEXT
);

-- 触发器只看这张小表：行存在 = 该项目该范围正在捕获。
CREATE TABLE sync_scope (
  project_id TEXT NOT NULL, scope TEXT NOT NULL CHECK (scope IN ('base','records','kb','sessions')),
  PRIMARY KEY (project_id, scope)
) WITHOUT ROWID;

-- 应用远端数据、写投影时持有。必须在 main 库：触发器不能引用 temp 库的表。持有规则见 §6.1.5。
CREATE TABLE sync_applying (singleton INTEGER PRIMARY KEY CHECK (singleton = 1));

-- 触发器标脏。普通 rowid 表（update_hook 只对 rowid 表触发），不设唯一约束（触发器里不用 UPSERT），flush 自己去重。
CREATE TABLE sync_dirty (project_id TEXT NOT NULL, unit_type TEXT NOT NULL, unit_id TEXT NOT NULL);

-- 外部修改的证据（WI-03 评审 R7-P1-03）：有范围在捕获时，`sync_schema::WATCHED` 里任何一张表被改，这里至多留
-- 一行（已有就不加）。本连接留下的由 flush 收回；别的连接留下的让出站整体暂停，直到用户处理（WI-11）。
CREATE TABLE sync_touch (tbl TEXT NOT NULL);

-- 本机发布过或收到过的单元（引用闭包用）。
CREATE TABLE sync_known (project_id TEXT NOT NULL, unit_key TEXT NOT NULL, PRIMARY KEY (project_id, unit_key)) WITHOUT ROWID;

-- 发件表：一个 SQLite 写事务在每个项目（及知识库）各有一条或几条记录（§6.1.2），共用 ltx 与 hlc。
CREATE TABLE sync_outbox (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  ltx TEXT NOT NULL,                -- 本机事务 ID（16 随机字节 hex），同一 SQLite 事务的全部记录相同
  project_id TEXT NOT NULL, part INTEGER NOT NULL,   -- 一个项目的超大事务在 flush 时拆成几条记录，part 从 0 起
  hlc TEXT NOT NULL, time_source TEXT NOT NULL CHECK (time_source IN ('LOCAL','RELAY')),
  tx_json TEXT NOT NULL,            -- §5.8 事务记录
  stream TEXT NOT NULL, q INTEGER NOT NULL,          -- flush 时分配，提交后不再改变（换化身重编除外，§6.14.2）
  state TEXT NOT NULL CHECK (state IN ('PENDING','UPLOADED')),
  covered_at TEXT, created_at TEXT NOT NULL,
  UNIQUE (ltx, project_id, part), UNIQUE (project_id, stream, q)
);
CREATE INDEX ix_sync_outbox_pending ON sync_outbox(project_id, state, stream, q);

-- 收件：已接收的事务原文；暂存的留在这里。只属于当前空间（换钥切换时清空，§6.15.3）。
CREATE TABLE sync_inbox (
  project_id TEXT NOT NULL, stream TEXT NOT NULL, q INTEGER NOT NULL,
  hlc TEXT NOT NULL, tx_json TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('RECEIVED','STAGED','APPLIED')),
  stage_reason TEXT CHECK (stage_reason IN ('FK','BASELINE','LEVEL','NUMBER','INCOMPLETE','MISSING_BLOCK')),
  missing_json TEXT, first_seen TEXT NOT NULL, last_try TEXT,
  PRIMARY KEY (project_id, stream, q)
) WITHOUT ROWID;

-- 每条流的水位与例外。
CREATE TABLE sync_streams (
  project_id TEXT NOT NULL, stream TEXT NOT NULL,
  received_q INTEGER NOT NULL DEFAULT 0, applied_q INTEGER NOT NULL DEFAULT 0,
  ever_p INTEGER NOT NULL DEFAULT 0,   -- 本机在当前空间读到过的任何一代清单里 cov[stream].p 的最大值（§6.9 回收 o/ 块的依据）
  PRIMARY KEY (project_id, stream)
) WITHOUT ROWID;
CREATE TABLE sync_applied_extra (project_id TEXT NOT NULL, stream TEXT NOT NULL, q INTEGER NOT NULL,
  PRIMARY KEY (project_id, stream, q)) WITHOUT ROWID;

-- L 单元的原始头版本（投影的输入）。
CREATE TABLE sync_heads (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  rev TEXT NOT NULL, base TEXT, cr TEXT,
  deleted INTEGER NOT NULL DEFAULT 0, mirror_json TEXT,   -- 完整镜像的 JCS 文本（大镜像也存全文）；删除为 NULL
  o_ref TEXT,                       -- 大镜像在云端的块地址列表（JSON），只用于按引用沿用（§6.8）
  PRIMARY KEY (project_id, unit_key)
) WITHOUT ROWID;
-- M 单元（wia）每列的最大值。没有 rev。
CREATE TABLE sync_acts (project_id TEXT NOT NULL, unit_key TEXT NOT NULL, mirror_json TEXT NOT NULL,
  PRIMARY KEY (project_id, unit_key)) WITHOUT ROWID;
-- A 单元的全部事实（含没有物化进业务表的评审请求与提交，§4）。永不清理。
CREATE TABLE sync_rows (project_id TEXT NOT NULL, unit_key TEXT NOT NULL, r TEXT NOT NULL, row_json TEXT NOT NULL,
  PRIMARY KEY (project_id, unit_key)) WITHOUT ROWID;

-- 近 180 天见过的 L 版本元数据（冲突判定，§6.4）。
CREATE TABLE sync_versions (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL, rev TEXT NOT NULL, base TEXT, seen_at_ms INTEGER NOT NULL,
  PRIMARY KEY (project_id, unit_key, rev)
) WITHOUT ROWID;
CREATE INDEX ix_sync_versions_base ON sync_versions(project_id, unit_key, base);

CREATE TABLE sync_conflicts (
  id TEXT PRIMARY KEY,              -- §6.4 冲突 ID
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  lost_rev TEXT NOT NULL, won_rev TEXT NOT NULL, lost_json TEXT,
  source TEXT NOT NULL CHECK (source IN ('MERGE','REJOIN','REKEY','QUARANTINE')),
  publishable INTEGER NOT NULL CHECK (publishable = (source = 'MERGE')),   -- 只有合并冲突进检查点（R1-P1-11）
  detected_at_ms INTEGER NOT NULL, lost_hlc_ms INTEGER NOT NULL
);
CREATE INDEX ix_sync_conflicts_unit ON sync_conflicts(project_id, unit_key, detected_at_ms DESC);

-- A 单元 ack、ali 的本机物化（查询用；事实本身在 sync_rows）。
CREATE TABLE sync_conflict_acks (project_id TEXT NOT NULL, conflict_id TEXT NOT NULL, PRIMARY KEY (project_id, conflict_id)) WITHOUT ROWID;
CREATE TABLE sync_aliases (
  project_id TEXT NOT NULL, old_key TEXT NOT NULL, entity_type TEXT NOT NULL, entity_id TEXT NOT NULL,
  origin_site INTEGER NOT NULL, merged_at TEXT NOT NULL,
  src TEXT NOT NULL CHECK (src IN ('MERGE','RENUMBER')),
  PRIMARY KEY (project_id, old_key, entity_id)
) WITHOUT ROWID;

-- 重新加入与换钥的切面。
CREATE TABLE sync_reconcile (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  cut_json TEXT, cut_deleted INTEGER NOT NULL DEFAULT 0,
  cloud_rev TEXT, state TEXT NOT NULL CHECK (state IN ('PENDING','TOUCHED','DONE')),
  PRIMARY KEY (project_id, unit_key)
) WITHOUT ROWID;
CREATE TABLE sync_quarantine (project_id TEXT NOT NULL, outbox_seq INTEGER NOT NULL, tx_json TEXT NOT NULL,
  quarantined_at TEXT NOT NULL, PRIMARY KEY (project_id, outbox_seq)) WITHOUT ROWID;

-- 范围关闭时记下的同步基线（ADR §8），不受 180 天清理影响。
CREATE TABLE sync_scope_baseline (project_id TEXT NOT NULL, unit_key TEXT NOT NULL, rev TEXT NOT NULL, digest TEXT NOT NULL,
  PRIMARY KEY (project_id, unit_key)) WITHOUT ROWID;

-- 「会话与时间线」的历史事件，只供时间线展示，不进 events。
CREATE TABLE sync_history_events (project_id TEXT NOT NULL, event_id TEXT NOT NULL, hlc TEXT NOT NULL, event_json TEXT NOT NULL,
  PRIMARY KEY (project_id, event_id)) WITHOUT ROWID;
-- 换钥时不在 B 里、来自别人的事件：留在本机时间线，但任何发布路径都不得带出（§6.15.3）。
CREATE TABLE sync_excluded_events (project_id TEXT NOT NULL, event_id TEXT NOT NULL, PRIMARY KEY (project_id, event_id)) WITHOUT ROWID;

-- 本机写过的领取文档（§6.12）。只属于当前空间。
CREATE TABLE sync_claims (
  project_id TEXT NOT NULL, work_item_id TEXT NOT NULL, doc_revision INTEGER,
  state TEXT NOT NULL CHECK (state IN ('HELD','UNCONFIRMED','RELEASING')),
  session_id TEXT, op_id TEXT, updated_at TEXT NOT NULL,
  PRIMARY KEY (project_id, work_item_id)
) WITHOUT ROWID;

-- 换钥日志（§6.15）。
CREATE TABLE sync_rekey (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  role TEXT NOT NULL CHECK (role IN ('INITIATOR','RETAINED')),
  step TEXT NOT NULL, old_space_id TEXT NOT NULL, new_space_id TEXT,
  revoked_site INTEGER NOT NULL,
  b_json TEXT,                      -- 发起方：冻结时的 B
  prepared_seq INTEGER,             -- 保留机器：准备阶段读到的最大发件 seq（§6.15.2）
  started_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
-- 发起方冻结时的快照，写完新空间后删除。
CREATE TABLE sync_rekey_snapshot (
  project_id TEXT NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('head','act','row','conf','vers','hev')),
  key TEXT NOT NULL, json TEXT NOT NULL,
  PRIMARY KEY (project_id, kind, key)
) WITHOUT ROWID;

-- ===== 3.2 新列（全部可空、无默认值：已有行一律是 NULL，不改任何已有值）=====

-- 原机器号；NULL = 从未同步。
ALTER TABLE projects ADD COLUMN home_site INTEGER;
-- 指派到某台机器（ADR §3.4，状态组 wis）。
ALTER TABLE work_items ADD COLUMN assigned_site INTEGER;
-- 创建会话的机器；NULL = 本机（ADR §3.6）。
ALTER TABLE agent_sessions ADD COLUMN origin_site INTEGER;
-- §2.6 ck_digest；NULL 只出现在迁移前建的请求，按旧的本机 version 校验。
ALTER TABLE review_requests ADD COLUMN parent_checklist_digest TEXT;

-- ===== 3.3 捕获触发器（由 atm_store::sync_schema 生成，禁止手写）=====

-- BEGIN GENERATED: sync capture triggers (atm_store::sync_schema; do not edit by hand)
CREATE TRIGGER sync_prj_ai AFTER INSERT ON projects
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.id, 'prj', json_quote(NEW.id)); END;
CREATE TRIGGER sync_prj_au AFTER UPDATE OF name, description ON projects
WHEN (OLD.name IS NOT NEW.name OR OLD.description IS NOT NEW.description)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.id, 'prj', json_quote(NEW.id)); END;
CREATE TRIGGER sync_obj_ai AFTER INSERT ON objectives
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'obj', json_quote(NEW.id)); END;
CREATE TRIGGER sync_obj_au AFTER UPDATE OF local_no, title, description, definition_of_done_json, status, weight, created_at ON objectives
WHEN (OLD.local_no IS NOT NEW.local_no OR OLD.title IS NOT NEW.title OR OLD.description IS NOT NEW.description OR OLD.definition_of_done_json IS NOT NEW.definition_of_done_json OR OLD.status IS NOT NEW.status OR OLD.weight IS NOT NEW.weight OR OLD.created_at IS NOT NEW.created_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'obj', json_quote(NEW.id)); END;
CREATE TRIGGER sync_ms_ai AFTER INSERT ON milestones
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'ms', json_quote(NEW.id)); END;
CREATE TRIGGER sync_ms_au AFTER UPDATE OF local_no, objective_id, title, description, planned_start_date, target_date, status, weight, sort_key, created_at ON milestones
WHEN (OLD.local_no IS NOT NEW.local_no OR OLD.objective_id IS NOT NEW.objective_id OR OLD.title IS NOT NEW.title OR OLD.description IS NOT NEW.description OR OLD.planned_start_date IS NOT NEW.planned_start_date OR OLD.target_date IS NOT NEW.target_date OR OLD.status IS NOT NEW.status OR OLD.weight IS NOT NEW.weight OR OLD.sort_key IS NOT NEW.sort_key OR OLD.created_at IS NOT NEW.created_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'ms', json_quote(NEW.id)); END;
CREATE TRIGGER sync_wic_ai AFTER INSERT ON work_items
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'wic', json_quote(NEW.id)); END;
CREATE TRIGGER sync_wic_au AFTER UPDATE OF local_no, parent_id, objective_id, milestone_id, type, title, description, acceptance_json, priority, sort_key, target_date, weight, verification_required, created_by_agent_id, created_by_session_id, created_at ON work_items
WHEN (OLD.local_no IS NOT NEW.local_no OR OLD.parent_id IS NOT NEW.parent_id OR OLD.objective_id IS NOT NEW.objective_id OR OLD.milestone_id IS NOT NEW.milestone_id OR OLD.type IS NOT NEW.type OR OLD.title IS NOT NEW.title OR OLD.description IS NOT NEW.description OR OLD.acceptance_json IS NOT NEW.acceptance_json OR OLD.priority IS NOT NEW.priority OR OLD.sort_key IS NOT NEW.sort_key OR OLD.target_date IS NOT NEW.target_date OR OLD.weight IS NOT NEW.weight OR OLD.verification_required IS NOT NEW.verification_required OR OLD.created_by_agent_id IS NOT NEW.created_by_agent_id OR OLD.created_by_session_id IS NOT NEW.created_by_session_id OR OLD.created_at IS NOT NEW.created_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'wic', json_quote(NEW.id)); END;
CREATE TRIGGER sync_wis_ai AFTER INSERT ON work_items
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'wis', json_quote(NEW.id)); END;
CREATE TRIGGER sync_wis_au AFTER UPDATE OF status, phase, waiting_on, started_at, completed_at, assignee_agent_id, claimed_by_session_id, claim_lease_until, reported_progress, blocked_reason, waiting_for, cancel_reason, duplicate_of_id, superseded_by_id, assigned_site ON work_items
WHEN (OLD.status IS NOT NEW.status OR OLD.phase IS NOT NEW.phase OR OLD.waiting_on IS NOT NEW.waiting_on OR OLD.started_at IS NOT NEW.started_at OR OLD.completed_at IS NOT NEW.completed_at OR OLD.assignee_agent_id IS NOT NEW.assignee_agent_id OR OLD.claimed_by_session_id IS NOT NEW.claimed_by_session_id OR OLD.claim_lease_until IS NOT NEW.claim_lease_until OR OLD.reported_progress IS NOT NEW.reported_progress OR OLD.blocked_reason IS NOT NEW.blocked_reason OR OLD.waiting_for IS NOT NEW.waiting_for OR OLD.cancel_reason IS NOT NEW.cancel_reason OR OLD.duplicate_of_id IS NOT NEW.duplicate_of_id OR OLD.superseded_by_id IS NOT NEW.superseded_by_id OR OLD.assigned_site IS NOT NEW.assigned_site)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'wis', json_quote(NEW.id)); END;
CREATE TRIGGER sync_wia_ai AFTER INSERT ON work_items
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'wia', json_quote(NEW.id)); END;
CREATE TRIGGER sync_wia_au AFTER UPDATE OF ever_claimed_at, last_started_at, last_session_closed_at, last_evidence_at ON work_items
WHEN (OLD.ever_claimed_at IS NOT NEW.ever_claimed_at OR OLD.last_started_at IS NOT NEW.last_started_at OR OLD.last_session_closed_at IS NOT NEW.last_session_closed_at OR OLD.last_evidence_at IS NOT NEW.last_evidence_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'wia', json_quote(NEW.id)); END;
CREATE TRIGGER sync_ck_ai AFTER INSERT ON checklist_items
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'ck', json_quote(NEW.id)); END;
CREATE TRIGGER sync_ck_au AFTER UPDATE OF work_item_id, title, kind, status, weight, evidence_required, evidence_json, created_at ON checklist_items
WHEN (OLD.work_item_id IS NOT NEW.work_item_id OR OLD.title IS NOT NEW.title OR OLD.kind IS NOT NEW.kind OR OLD.status IS NOT NEW.status OR OLD.weight IS NOT NEW.weight OR OLD.evidence_required IS NOT NEW.evidence_required OR OLD.evidence_json IS NOT NEW.evidence_json OR OLD.created_at IS NOT NEW.created_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'ck', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rel_ai AFTER INSERT ON work_item_relations
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rel', json_array(NEW.source_id, NEW.target_id, NEW.relation_type)); END;
CREATE TRIGGER sync_rel_au AFTER UPDATE OF created_at ON work_item_relations
WHEN (OLD.created_at IS NOT NEW.created_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rel', json_array(NEW.source_id, NEW.target_id, NEW.relation_type)); END;
CREATE TRIGGER sync_rel_ad AFTER DELETE ON work_item_relations
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = OLD.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (OLD.project_id, 'rel', json_array(OLD.source_id, OLD.target_id, OLD.relation_type)); END;
CREATE TRIGGER sync_blk_ai AFTER INSERT ON blockers
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'blk', json_quote(NEW.id)); END;
CREATE TRIGGER sync_blk_au AFTER UPDATE OF local_no, work_item_id, severity, title, detail, waiting_for, status, actor, created_at, resolved_at ON blockers
WHEN (OLD.local_no IS NOT NEW.local_no OR OLD.work_item_id IS NOT NEW.work_item_id OR OLD.severity IS NOT NEW.severity OR OLD.title IS NOT NEW.title OR OLD.detail IS NOT NEW.detail OR OLD.waiting_for IS NOT NEW.waiting_for OR OLD.status IS NOT NEW.status OR OLD.actor IS NOT NEW.actor OR OLD.created_at IS NOT NEW.created_at OR OLD.resolved_at IS NOT NEW.resolved_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'blk', json_quote(NEW.id)); END;
CREATE TRIGGER sync_pu_ai AFTER INSERT ON progress_updates
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'pu', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rr_ai AFTER INSERT ON review_requests
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rr', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rrn_ai AFTER INSERT ON review_requests
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rrn', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rrn_au AFTER UPDATE OF local_no ON review_requests
WHEN (OLD.local_no IS NOT NEW.local_no)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rrn', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rs_ai AFTER INSERT ON review_submissions
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rs', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rsn_ai AFTER INSERT ON review_submissions
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rsn', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rsn_au AFTER UPDATE OF local_no ON review_submissions
WHEN (OLD.local_no IS NOT NEW.local_no)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rsn', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rec_ai AFTER INSERT ON records
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = CASE WHEN NEW.scope = 'REVIEW_AUDIT' THEN 'base' ELSE 'records' END)
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rec', json_quote(NEW.id)); END;
CREATE TRIGGER sync_rec_au AFTER UPDATE OF local_no, kind, title, summary, detail, importance, status, supersedes_id, scope, work_item_id, actor, created_at, source_type, source_actor_id, source_session_id, source_ref, topic, subject_key, op_id ON records
WHEN (OLD.local_no IS NOT NEW.local_no OR OLD.kind IS NOT NEW.kind OR OLD.title IS NOT NEW.title OR OLD.summary IS NOT NEW.summary OR OLD.detail IS NOT NEW.detail OR OLD.importance IS NOT NEW.importance OR OLD.status IS NOT NEW.status OR OLD.supersedes_id IS NOT NEW.supersedes_id OR OLD.scope IS NOT NEW.scope OR OLD.work_item_id IS NOT NEW.work_item_id OR OLD.actor IS NOT NEW.actor OR OLD.created_at IS NOT NEW.created_at OR OLD.source_type IS NOT NEW.source_type OR OLD.source_actor_id IS NOT NEW.source_actor_id OR OLD.source_session_id IS NOT NEW.source_session_id OR OLD.source_ref IS NOT NEW.source_ref OR OLD.topic IS NOT NEW.topic OR OLD.subject_key IS NOT NEW.subject_key OR OLD.op_id IS NOT NEW.op_id)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = CASE WHEN NEW.scope = 'REVIEW_AUDIT' THEN 'base' ELSE 'records' END)
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'rec', json_quote(NEW.id)); END;
CREATE TRIGGER sync_agt_ai AFTER INSERT ON agents
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'agt', json_quote(NEW.id)); END;
CREATE TRIGGER sync_agt_au AFTER UPDATE OF display_name, client_kind, capabilities_json, created_at ON agents
WHEN (OLD.display_name IS NOT NEW.display_name OR OLD.client_kind IS NOT NEW.client_kind OR OLD.capabilities_json IS NOT NEW.capabilities_json OR OLD.created_at IS NOT NEW.created_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'agt', json_quote(NEW.id)); END;
CREATE TRIGGER sync_ses_ai AFTER INSERT ON agent_sessions
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'ses', json_quote(NEW.id)); END;
CREATE TRIGGER sync_ses_au AFTER UPDATE OF agent_id, role, origin_site, started_at, closed_at ON agent_sessions
WHEN (OLD.agent_id IS NOT NEW.agent_id OR OLD.role IS NOT NEW.role OR OLD.origin_site IS NOT NEW.origin_site OR OLD.started_at IS NOT NEW.started_at OR OLD.closed_at IS NOT NEW.closed_at)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'ses', json_quote(NEW.id)); END;
CREATE TRIGGER sync_sesx_ai AFTER INSERT ON agent_sessions
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'sessions')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'sesx', json_quote(NEW.id)); END;
CREATE TRIGGER sync_sesx_au AFTER UPDATE OF parent_session_id, thread_id, cwd, git_branch, work_state, current_work_item_id, predecessor_session_id, retirement_reason, close_reason ON agent_sessions
WHEN (OLD.parent_session_id IS NOT NEW.parent_session_id OR OLD.thread_id IS NOT NEW.thread_id OR OLD.cwd IS NOT NEW.cwd OR OLD.git_branch IS NOT NEW.git_branch OR OLD.work_state IS NOT NEW.work_state OR OLD.current_work_item_id IS NOT NEW.current_work_item_id OR OLD.predecessor_session_id IS NOT NEW.predecessor_session_id OR OLD.retirement_reason IS NOT NEW.retirement_reason OR OLD.close_reason IS NOT NEW.close_reason)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'sessions')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'sesx', json_quote(NEW.id)); END;
CREATE TRIGGER sync_ho_ai AFTER INSERT ON handoffs
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'sessions')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'ho', json_quote(NEW.id)); END;
CREATE TRIGGER sync_ho_au AFTER UPDATE OF work_item_id, from_session_id, to_agent_id, to_session_id, summary, next_action, created_at, acknowledged_at, ack_by_session ON handoffs
WHEN (OLD.work_item_id IS NOT NEW.work_item_id OR OLD.from_session_id IS NOT NEW.from_session_id OR OLD.to_agent_id IS NOT NEW.to_agent_id OR OLD.to_session_id IS NOT NEW.to_session_id OR OLD.summary IS NOT NEW.summary OR OLD.next_action IS NOT NEW.next_action OR OLD.created_at IS NOT NEW.created_at OR OLD.acknowledged_at IS NOT NEW.acknowledged_at OR OLD.ack_by_session IS NOT NEW.ack_by_session)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'sessions')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'ho', json_quote(NEW.id)); END;
CREATE TRIGGER sync_pup_ai AFTER INSERT ON project_updates
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'sessions')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'pup', json_quote(NEW.id)); END;
CREATE TRIGGER sync_pup_au AFTER UPDATE OF health, summary, completed_json, risks_json, next_json, status, actor, published_at, created_at, op_id, evidence_json, session_id ON project_updates
WHEN (OLD.health IS NOT NEW.health OR OLD.summary IS NOT NEW.summary OR OLD.completed_json IS NOT NEW.completed_json OR OLD.risks_json IS NOT NEW.risks_json OR OLD.next_json IS NOT NEW.next_json OR OLD.status IS NOT NEW.status OR OLD.actor IS NOT NEW.actor OR OLD.published_at IS NOT NEW.published_at OR OLD.created_at IS NOT NEW.created_at OR OLD.op_id IS NOT NEW.op_id OR OLD.evidence_json IS NOT NEW.evidence_json OR OLD.session_id IS NOT NEW.session_id)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'sessions')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'pup', json_quote(NEW.id)); END;
CREATE TRIGGER sync_kb_ai AFTER INSERT ON knowledge_entries
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = '' AND s.scope = 'kb')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('', 'kb', json_quote(NEW.slug)); END;
CREATE TRIGGER sync_kb_au AFTER UPDATE OF head_revision, archived ON knowledge_entries
WHEN (OLD.head_revision IS NOT NEW.head_revision OR OLD.archived IS NOT NEW.archived)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = '' AND s.scope = 'kb')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('', 'kb', json_quote(NEW.slug)); END;
CREATE TRIGGER sync_ev_ai AFTER INSERT ON events
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, '$ev', json_quote(NEW.id)); END;
CREATE TRIGGER sync_touch_app_meta_ai AFTER INSERT ON app_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('app_meta'); END;
CREATE TRIGGER sync_touch_app_meta_au AFTER UPDATE ON app_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('app_meta'); END;
CREATE TRIGGER sync_touch_app_meta_ad AFTER DELETE ON app_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('app_meta'); END;
CREATE TRIGGER sync_touch_scope_generations_ai AFTER INSERT ON scope_generations
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('scope_generations'); END;
CREATE TRIGGER sync_touch_scope_generations_au AFTER UPDATE ON scope_generations
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('scope_generations'); END;
CREATE TRIGGER sync_touch_scope_generations_ad AFTER DELETE ON scope_generations
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('scope_generations'); END;
CREATE TRIGGER sync_touch_restore_guard_ai AFTER INSERT ON restore_guard
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('restore_guard'); END;
CREATE TRIGGER sync_touch_restore_guard_au AFTER UPDATE ON restore_guard
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('restore_guard'); END;
CREATE TRIGGER sync_touch_restore_guard_ad AFTER DELETE ON restore_guard
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('restore_guard'); END;
CREATE TRIGGER sync_touch_projects_ai AFTER INSERT ON projects
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('projects'); END;
CREATE TRIGGER sync_touch_projects_au AFTER UPDATE ON projects
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('projects'); END;
CREATE TRIGGER sync_touch_projects_ad AFTER DELETE ON projects
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('projects'); END;
CREATE TRIGGER sync_touch_project_paths_ai AFTER INSERT ON project_paths
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_paths'); END;
CREATE TRIGGER sync_touch_project_paths_au AFTER UPDATE ON project_paths
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_paths'); END;
CREATE TRIGGER sync_touch_project_paths_ad AFTER DELETE ON project_paths
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_paths'); END;
CREATE TRIGGER sync_touch_quick_tasks_ai AFTER INSERT ON quick_tasks
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('quick_tasks'); END;
CREATE TRIGGER sync_touch_quick_tasks_au AFTER UPDATE ON quick_tasks
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('quick_tasks'); END;
CREATE TRIGGER sync_touch_quick_tasks_ad AFTER DELETE ON quick_tasks
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('quick_tasks'); END;
CREATE TRIGGER sync_touch_quick_task_updates_ai AFTER INSERT ON quick_task_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('quick_task_updates'); END;
CREATE TRIGGER sync_touch_quick_task_updates_au AFTER UPDATE ON quick_task_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('quick_task_updates'); END;
CREATE TRIGGER sync_touch_quick_task_updates_ad AFTER DELETE ON quick_task_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('quick_task_updates'); END;
CREATE TRIGGER sync_touch_saved_views_ai AFTER INSERT ON saved_views
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('saved_views'); END;
CREATE TRIGGER sync_touch_saved_views_au AFTER UPDATE ON saved_views
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('saved_views'); END;
CREATE TRIGGER sync_touch_saved_views_ad AFTER DELETE ON saved_views
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('saved_views'); END;
CREATE TRIGGER sync_touch_settings_ai AFTER INSERT ON settings
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('settings'); END;
CREATE TRIGGER sync_touch_settings_au AFTER UPDATE ON settings
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('settings'); END;
CREATE TRIGGER sync_touch_settings_ad AFTER DELETE ON settings
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('settings'); END;
CREATE TRIGGER sync_touch_import_history_ai AFTER INSERT ON import_history
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('import_history'); END;
CREATE TRIGGER sync_touch_import_history_au AFTER UPDATE ON import_history
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('import_history'); END;
CREATE TRIGGER sync_touch_import_history_ad AFTER DELETE ON import_history
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('import_history'); END;
CREATE TRIGGER sync_touch_project_restore_requests_ai AFTER INSERT ON project_restore_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_restore_requests'); END;
CREATE TRIGGER sync_touch_project_restore_requests_au AFTER UPDATE ON project_restore_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_restore_requests'); END;
CREATE TRIGGER sync_touch_project_restore_requests_ad AFTER DELETE ON project_restore_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_restore_requests'); END;
CREATE TRIGGER sync_touch_global_feed_ai AFTER INSERT ON global_feed
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('global_feed'); END;
CREATE TRIGGER sync_touch_global_feed_au AFTER UPDATE ON global_feed
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('global_feed'); END;
CREATE TRIGGER sync_touch_global_feed_ad AFTER DELETE ON global_feed
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('global_feed'); END;
CREATE TRIGGER sync_touch_knowledge_meta_ai AFTER INSERT ON knowledge_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_meta'); END;
CREATE TRIGGER sync_touch_knowledge_meta_au AFTER UPDATE ON knowledge_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_meta'); END;
CREATE TRIGGER sync_touch_knowledge_meta_ad AFTER DELETE ON knowledge_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_meta'); END;
CREATE TRIGGER sync_touch_knowledge_entries_ai AFTER INSERT ON knowledge_entries
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_entries'); END;
CREATE TRIGGER sync_touch_knowledge_entries_au AFTER UPDATE ON knowledge_entries
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_entries'); END;
CREATE TRIGGER sync_touch_knowledge_entries_ad AFTER DELETE ON knowledge_entries
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_entries'); END;
CREATE TRIGGER sync_touch_knowledge_revisions_ai AFTER INSERT ON knowledge_revisions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_revisions'); END;
CREATE TRIGGER sync_touch_knowledge_revisions_au AFTER UPDATE ON knowledge_revisions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_revisions'); END;
CREATE TRIGGER sync_touch_knowledge_revisions_ad AFTER DELETE ON knowledge_revisions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('knowledge_revisions'); END;
CREATE TRIGGER sync_touch_counters_ai AFTER INSERT ON counters
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('counters'); END;
CREATE TRIGGER sync_touch_counters_au AFTER UPDATE ON counters
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('counters'); END;
CREATE TRIGGER sync_touch_counters_ad AFTER DELETE ON counters
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('counters'); END;
CREATE TRIGGER sync_touch_objectives_ai AFTER INSERT ON objectives
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('objectives'); END;
CREATE TRIGGER sync_touch_objectives_au AFTER UPDATE ON objectives
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('objectives'); END;
CREATE TRIGGER sync_touch_objectives_ad AFTER DELETE ON objectives
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('objectives'); END;
CREATE TRIGGER sync_touch_milestones_ai AFTER INSERT ON milestones
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('milestones'); END;
CREATE TRIGGER sync_touch_milestones_au AFTER UPDATE ON milestones
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('milestones'); END;
CREATE TRIGGER sync_touch_milestones_ad AFTER DELETE ON milestones
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('milestones'); END;
CREATE TRIGGER sync_touch_work_items_ai AFTER INSERT ON work_items
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_items'); END;
CREATE TRIGGER sync_touch_work_items_au AFTER UPDATE ON work_items
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_items'); END;
CREATE TRIGGER sync_touch_work_items_ad AFTER DELETE ON work_items
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_items'); END;
CREATE TRIGGER sync_touch_work_item_relations_ai AFTER INSERT ON work_item_relations
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_relations'); END;
CREATE TRIGGER sync_touch_work_item_relations_au AFTER UPDATE ON work_item_relations
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_relations'); END;
CREATE TRIGGER sync_touch_work_item_relations_ad AFTER DELETE ON work_item_relations
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_relations'); END;
CREATE TRIGGER sync_touch_checklist_items_ai AFTER INSERT ON checklist_items
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('checklist_items'); END;
CREATE TRIGGER sync_touch_checklist_items_au AFTER UPDATE ON checklist_items
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('checklist_items'); END;
CREATE TRIGGER sync_touch_checklist_items_ad AFTER DELETE ON checklist_items
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('checklist_items'); END;
CREATE TRIGGER sync_touch_progress_updates_ai AFTER INSERT ON progress_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('progress_updates'); END;
CREATE TRIGGER sync_touch_progress_updates_au AFTER UPDATE ON progress_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('progress_updates'); END;
CREATE TRIGGER sync_touch_progress_updates_ad AFTER DELETE ON progress_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('progress_updates'); END;
CREATE TRIGGER sync_touch_project_updates_ai AFTER INSERT ON project_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_updates'); END;
CREATE TRIGGER sync_touch_project_updates_au AFTER UPDATE ON project_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_updates'); END;
CREATE TRIGGER sync_touch_project_updates_ad AFTER DELETE ON project_updates
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('project_updates'); END;
CREATE TRIGGER sync_touch_blockers_ai AFTER INSERT ON blockers
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('blockers'); END;
CREATE TRIGGER sync_touch_blockers_au AFTER UPDATE ON blockers
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('blockers'); END;
CREATE TRIGGER sync_touch_blockers_ad AFTER DELETE ON blockers
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('blockers'); END;
CREATE TRIGGER sync_touch_records_ai AFTER INSERT ON records
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('records'); END;
CREATE TRIGGER sync_touch_records_au AFTER UPDATE ON records
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('records'); END;
CREATE TRIGGER sync_touch_records_ad AFTER DELETE ON records
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('records'); END;
CREATE TRIGGER sync_touch_artifacts_ai AFTER INSERT ON artifacts
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('artifacts'); END;
CREATE TRIGGER sync_touch_artifacts_au AFTER UPDATE ON artifacts
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('artifacts'); END;
CREATE TRIGGER sync_touch_artifacts_ad AFTER DELETE ON artifacts
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('artifacts'); END;
CREATE TRIGGER sync_touch_agents_ai AFTER INSERT ON agents
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('agents'); END;
CREATE TRIGGER sync_touch_agents_au AFTER UPDATE ON agents
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('agents'); END;
CREATE TRIGGER sync_touch_agents_ad AFTER DELETE ON agents
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('agents'); END;
CREATE TRIGGER sync_touch_agent_sessions_ai AFTER INSERT ON agent_sessions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('agent_sessions'); END;
CREATE TRIGGER sync_touch_agent_sessions_au AFTER UPDATE ON agent_sessions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('agent_sessions'); END;
CREATE TRIGGER sync_touch_agent_sessions_ad AFTER DELETE ON agent_sessions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('agent_sessions'); END;
CREATE TRIGGER sync_touch_handoffs_ai AFTER INSERT ON handoffs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('handoffs'); END;
CREATE TRIGGER sync_touch_handoffs_au AFTER UPDATE ON handoffs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('handoffs'); END;
CREATE TRIGGER sync_touch_handoffs_ad AFTER DELETE ON handoffs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('handoffs'); END;
CREATE TRIGGER sync_touch_events_ai AFTER INSERT ON events
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('events'); END;
CREATE TRIGGER sync_touch_events_au AFTER UPDATE ON events
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('events'); END;
CREATE TRIGGER sync_touch_events_ad AFTER DELETE ON events
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('events'); END;
CREATE TRIGGER sync_touch_review_requests_ai AFTER INSERT ON review_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('review_requests'); END;
CREATE TRIGGER sync_touch_review_requests_au AFTER UPDATE ON review_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('review_requests'); END;
CREATE TRIGGER sync_touch_review_requests_ad AFTER DELETE ON review_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('review_requests'); END;
CREATE TRIGGER sync_touch_review_submissions_ai AFTER INSERT ON review_submissions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('review_submissions'); END;
CREATE TRIGGER sync_touch_review_submissions_au AFTER UPDATE ON review_submissions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('review_submissions'); END;
CREATE TRIGGER sync_touch_review_submissions_ad AFTER DELETE ON review_submissions
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('review_submissions'); END;
CREATE TRIGGER sync_touch_engineering_project_metrics_ai AFTER INSERT ON engineering_project_metrics
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('engineering_project_metrics'); END;
CREATE TRIGGER sync_touch_engineering_project_metrics_au AFTER UPDATE ON engineering_project_metrics
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('engineering_project_metrics'); END;
CREATE TRIGGER sync_touch_engineering_project_metrics_ad AFTER DELETE ON engineering_project_metrics
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('engineering_project_metrics'); END;
CREATE TRIGGER sync_touch_engineering_work_item_metrics_ai AFTER INSERT ON engineering_work_item_metrics
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('engineering_work_item_metrics'); END;
CREATE TRIGGER sync_touch_engineering_work_item_metrics_au AFTER UPDATE ON engineering_work_item_metrics
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('engineering_work_item_metrics'); END;
CREATE TRIGGER sync_touch_engineering_work_item_metrics_ad AFTER DELETE ON engineering_work_item_metrics
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('engineering_work_item_metrics'); END;
CREATE TRIGGER sync_touch_idempotency_receipts_ai AFTER INSERT ON idempotency_receipts
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('idempotency_receipts'); END;
CREATE TRIGGER sync_touch_idempotency_receipts_au AFTER UPDATE ON idempotency_receipts
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('idempotency_receipts'); END;
CREATE TRIGGER sync_touch_idempotency_receipts_ad AFTER DELETE ON idempotency_receipts
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('idempotency_receipts'); END;
CREATE TRIGGER sync_touch_search_docs_ai AFTER INSERT ON search_docs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('search_docs'); END;
CREATE TRIGGER sync_touch_search_docs_au AFTER UPDATE ON search_docs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('search_docs'); END;
CREATE TRIGGER sync_touch_search_docs_ad AFTER DELETE ON search_docs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('search_docs'); END;
CREATE TRIGGER sync_touch_dispatch_config_ai AFTER INSERT ON dispatch_config
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_config'); END;
CREATE TRIGGER sync_touch_dispatch_config_au AFTER UPDATE ON dispatch_config
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_config'); END;
CREATE TRIGGER sync_touch_dispatch_config_ad AFTER DELETE ON dispatch_config
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_config'); END;
CREATE TRIGGER sync_touch_dispatch_meta_ai AFTER INSERT ON dispatch_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_meta'); END;
CREATE TRIGGER sync_touch_dispatch_meta_au AFTER UPDATE ON dispatch_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_meta'); END;
CREATE TRIGGER sync_touch_dispatch_meta_ad AFTER DELETE ON dispatch_meta
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_meta'); END;
CREATE TRIGGER sync_touch_dispatch_runs_ai AFTER INSERT ON dispatch_runs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_runs'); END;
CREATE TRIGGER sync_touch_dispatch_runs_au AFTER UPDATE ON dispatch_runs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_runs'); END;
CREATE TRIGGER sync_touch_dispatch_runs_ad AFTER DELETE ON dispatch_runs
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_runs'); END;
CREATE TRIGGER sync_touch_dispatch_requests_ai AFTER INSERT ON dispatch_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_requests'); END;
CREATE TRIGGER sync_touch_dispatch_requests_au AFTER UPDATE ON dispatch_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_requests'); END;
CREATE TRIGGER sync_touch_dispatch_requests_ad AFTER DELETE ON dispatch_requests
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('dispatch_requests'); END;
CREATE TRIGGER sync_touch_backups_ai AFTER INSERT ON backups
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('backups'); END;
CREATE TRIGGER sync_touch_backups_au AFTER UPDATE ON backups
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('backups'); END;
CREATE TRIGGER sync_touch_backups_ad AFTER DELETE ON backups
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('backups'); END;
CREATE TRIGGER sync_touch_legacy_backups_ai AFTER INSERT ON legacy_backups
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('legacy_backups'); END;
CREATE TRIGGER sync_touch_legacy_backups_au AFTER UPDATE ON legacy_backups
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('legacy_backups'); END;
CREATE TRIGGER sync_touch_legacy_backups_ad AFTER DELETE ON legacy_backups
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('legacy_backups'); END;
CREATE TRIGGER sync_kb_slug_bu BEFORE UPDATE OF slug ON knowledge_entries
WHEN OLD.slug IS NOT NEW.slug
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = '' AND s.scope = 'kb')
BEGIN SELECT RAISE(ABORT, 'SLUG_SYNCED'); END;
-- END GENERATED
