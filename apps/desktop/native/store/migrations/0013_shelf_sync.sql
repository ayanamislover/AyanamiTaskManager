-- 搁置随项目同步（迁移 0009 当时定的是只归本机）：第二台电脑接着干时，放到一边的任务不该又冒出来。
CREATE TRIGGER sync_shf_ai AFTER INSERT ON work_item_shelf
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'shf', json_quote(NEW.work_item_id)); END;
CREATE TRIGGER sync_shf_au AFTER UPDATE OF work_item_id, state, source, at, until ON work_item_shelf
WHEN (OLD.work_item_id IS NOT NEW.work_item_id OR OLD.state IS NOT NEW.state OR OLD.source IS NOT NEW.source OR OLD.at IS NOT NEW.at OR OLD.until IS NOT NEW.until)
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = NEW.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (NEW.project_id, 'shf', json_quote(NEW.work_item_id)); END;
CREATE TRIGGER sync_shf_ad AFTER DELETE ON work_item_shelf
WHEN NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = OLD.project_id AND s.scope = 'base')
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (OLD.project_id, 'shf', json_quote(OLD.work_item_id)); END;
-- 已经在同步的项目：现有的搁置补发一次。
INSERT INTO sync_dirty (project_id, unit_type, unit_id)
  SELECT sh.project_id, 'shf', json_quote(sh.work_item_id) FROM work_item_shelf sh
   WHERE EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = sh.project_id AND s.scope = 'base');
