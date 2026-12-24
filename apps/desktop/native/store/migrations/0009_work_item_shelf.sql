-- 搁置（ATM-T-1336）：任务先放一边，不进「等你处理」、brief 的 next / stale 与各处计数；原来的状态一字不改。
-- 本机的整理方式，不是项目的工作数据：不同步、不进项目包、按项目恢复时保留、随项目永久删除。
-- KEPT：用户把它拿了回来；从那时起再过一整个期限没动，才会再次自动搁置。
CREATE TABLE work_item_shelf (
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  work_item_id TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('SHELVED','KEPT')),
  source TEXT NOT NULL CHECK (source IN ('USER','AGENT','AUTO')),
  at TEXT NOT NULL,
  PRIMARY KEY (project_id, work_item_id)
);
-- 一动就回来。放在触发器里：改状态、记进展、别的电脑同步过来的改动，哪条写入路径都漏不掉。
-- 两种写入不算动：子任务结束带来的进度重算，和会话收工时放掉领取（CLAIMED 随之回到 READY）。
CREATE TRIGGER work_item_shelf_wake AFTER UPDATE OF updated_at ON work_items
WHEN OLD.updated_at IS NOT NEW.updated_at
  AND NOT (OLD.status IS NEW.status AND (OLD.computed_progress IS NOT NEW.computed_progress OR OLD.progress_source IS NOT NEW.progress_source))
  AND NOT (OLD.claimed_by_session_id IS NOT NULL AND NEW.claimed_by_session_id IS NULL
           AND (OLD.status IS NEW.status OR (OLD.status = 'CLAIMED' AND NEW.status = 'READY')))
BEGIN DELETE FROM work_item_shelf WHERE project_id = NEW.project_id AND work_item_id = NEW.id; END;
-- 按项目恢复会整表重插进展，那不是新的动静。
CREATE TRIGGER work_item_shelf_wake_progress AFTER INSERT ON progress_updates
WHEN NOT EXISTS (SELECT 1 FROM restore_guard)
BEGIN DELETE FROM work_item_shelf WHERE project_id = NEW.project_id AND work_item_id = NEW.work_item_id; END;
-- 下面有任务重新动起来或新加了任务，上面各层跟着回来；子任务结束不算。
CREATE TRIGGER work_item_shelf_wake_parent AFTER UPDATE OF updated_at, parent_id ON work_items
WHEN NEW.parent_id IS NOT NULL AND NEW.status NOT IN ('DONE','CANCELLED')
  AND (OLD.parent_id IS NOT NEW.parent_id OR (OLD.updated_at IS NOT NEW.updated_at
    AND NOT (OLD.status IS NEW.status AND (OLD.computed_progress IS NOT NEW.computed_progress OR OLD.progress_source IS NOT NEW.progress_source))
    AND NOT (OLD.claimed_by_session_id IS NOT NULL AND NEW.claimed_by_session_id IS NULL
             AND (OLD.status IS NEW.status OR (OLD.status = 'CLAIMED' AND NEW.status = 'READY')))))
BEGIN DELETE FROM work_item_shelf WHERE project_id = NEW.project_id AND work_item_id IN (
  WITH RECURSIVE up(id) AS (SELECT NEW.parent_id UNION SELECT p.parent_id FROM up JOIN work_items p ON p.project_id = NEW.project_id AND p.id = up.id)
  SELECT id FROM up); END;
-- 同步过来的新任务直接带着父任务插入，不经过上面的 UPDATE。
CREATE TRIGGER work_item_shelf_wake_child AFTER INSERT ON work_items
WHEN NEW.parent_id IS NOT NULL AND NEW.status NOT IN ('DONE','CANCELLED') AND NOT EXISTS (SELECT 1 FROM restore_guard)
BEGIN DELETE FROM work_item_shelf WHERE project_id = NEW.project_id AND work_item_id IN (
  WITH RECURSIVE up(id) AS (SELECT NEW.parent_id UNION SELECT p.parent_id FROM up JOIN work_items p ON p.project_id = NEW.project_id AND p.id = up.id)
  SELECT id FROM up); END;
-- 外部修改的证据（`sync_schema::WATCHED_LATER`；由 `later_triggers_sql` 生成，`tests/sync_schema.rs` 核对）。
CREATE TRIGGER sync_touch_work_item_shelf_ai AFTER INSERT ON work_item_shelf
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_shelf'); END;
CREATE TRIGGER sync_touch_work_item_shelf_au AFTER UPDATE ON work_item_shelf
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_shelf'); END;
CREATE TRIGGER sync_touch_work_item_shelf_ad AFTER DELETE ON work_item_shelf
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('work_item_shelf'); END;
