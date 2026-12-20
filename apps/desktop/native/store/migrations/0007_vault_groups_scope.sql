-- 密钥分组，与按项目限定可取用的密钥（用户决定 ATM-D-810；docs/secrets-vault.md §13）。
-- 分组只是条目上的一个名字（'' 是未分组），只在本机、不同步；它只方便挑选，不决定谁能取用。
ALTER TABLE vault_items ADD COLUMN grp TEXT NOT NULL DEFAULT '';

-- 关掉授权时留着行（enabled = 0），再打开还是原来的范围。已有的行都是「全部」。
ALTER TABLE vault_project_access ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1));
ALTER TABLE vault_project_access ADD COLUMN scope TEXT NOT NULL DEFAULT 'ALL' CHECK (scope IN ('ALL', 'SELECTED'));

-- scope = 'SELECTED' 时这个项目能取用的条目。条目删掉、授权行删掉时跟着删。
CREATE TABLE vault_project_items (
  project_id TEXT NOT NULL REFERENCES vault_project_access(project_id) ON DELETE CASCADE,
  item_id TEXT NOT NULL REFERENCES vault_items(id) ON DELETE CASCADE,
  PRIMARY KEY (project_id, item_id)
);
CREATE INDEX ix_vault_project_items_item ON vault_project_items(item_id);
