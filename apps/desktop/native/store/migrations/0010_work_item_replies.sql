-- 用户在 ATM 里给 Agent 的回复（ATM-T-1338）。正文另有一条任务进展，随项目同步、备份、导出；
-- 这里只记「哪条还没有 Agent 看到」，是本机的投递状态：不同步、不进项目包、按项目恢复时保留、随项目永久删除。
CREATE TABLE work_item_replies (
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  id TEXT NOT NULL,
  work_item_id TEXT NOT NULL,
  question TEXT,
  reply TEXT NOT NULL CHECK (reply <> ''),
  at TEXT NOT NULL,
  seen_at TEXT,
  PRIMARY KEY (project_id, id)
);
CREATE INDEX ix_work_item_replies_unseen ON work_item_replies(project_id, work_item_id) WHERE seen_at IS NULL;
-- 外部修改的证据（`sync_schema::WATCHED_LATER`；由 `later_triggers_sql` 生成，`tests/sync_schema.rs` 核对）。
CREATE TRIGGER sync_touch_work_item_replies_ai AFTER INSERT ON work_item_replies
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_replies'); END;
CREATE TRIGGER sync_touch_work_item_replies_au AFTER UPDATE ON work_item_replies
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_replies'); END;
CREATE TRIGGER sync_touch_work_item_replies_ad AFTER DELETE ON work_item_replies
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_replies'); END;
