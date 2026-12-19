-- 哪些项目的 Agent 可以取用密钥库（用户决定 ATM-D-805：按项目授权一次，直到撤销；docs/secrets-vault.md §13）。
-- 有行就是授权了。只在本机：不同步、不进项目包、不随项目按范围恢复。
CREATE TABLE vault_project_access (
  project_id TEXT PRIMARY KEY REFERENCES projects(id) DEFERRABLE INITIALLY DEFERRED,
  granted_at TEXT NOT NULL
);
