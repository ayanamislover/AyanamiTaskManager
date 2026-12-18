-- 远端会话守卫（多台电脑同步评审 min-r3 R3-1、R3-3；规格 docs/multi-device-sync.md §12）。
-- 别的电脑同步过来的会话（origin_site 非空）在还在同步的项目里只读：只有应用器（持有 sync_applying）能改、能删。
-- 触发器文本与 atm_store::sync_schema::REMOTE_SESSION_GUARD 逐字一致（tests/sync_schema.rs 核对）。

CREATE TRIGGER sync_remote_session_bu BEFORE UPDATE ON agent_sessions
WHEN OLD.origin_site IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = OLD.project_id)
BEGIN SELECT RAISE(ABORT, 'SYNC_REMOTE_SESSION'); END;
CREATE TRIGGER sync_remote_session_bd BEFORE DELETE ON agent_sessions
WHEN OLD.origin_site IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = OLD.project_id)
BEGIN SELECT RAISE(ABORT, 'SYNC_REMOTE_SESSION'); END;
