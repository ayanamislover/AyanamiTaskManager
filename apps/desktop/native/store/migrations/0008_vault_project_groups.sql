-- 按分组授权（用户决定 ATM-D-811；docs/secrets-vault.md §13）：scope = 'SELECTED' 的项目还能取用这些分组里的全部条目，
-- 之后进组的也在内。按名字记：分组暂时空了也留着。
CREATE TABLE vault_project_groups (
  project_id TEXT NOT NULL REFERENCES vault_project_access(project_id) ON DELETE CASCADE,
  grp TEXT NOT NULL CHECK (grp <> ''),
  PRIMARY KEY (project_id, grp)
);
