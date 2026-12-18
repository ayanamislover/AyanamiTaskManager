-- 密钥库经电脑同步通道上云的最小记账（用户决定 ATM-D-797；docs/secrets-vault.md §12）。
-- 只有条目 ID、版本号、是否删除、是否待传、来自哪台电脑：不存值，也不存任何密文。上传时才由密钥库服务用 LK 解开、
-- 用库同步钥 VK 重新加密，交给连接器。
CREATE TABLE vault_sync (
  item_id TEXT PRIMARY KEY,
  vrev TEXT NOT NULL,                                  -- 16 位 hex 的 HLC + '-' + 4 位 site；定长，按字符串比较
  deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
  pending INTEGER NOT NULL CHECK (pending IN (0, 1)),  -- 1 = 本机这一版还没传上去
  origin TEXT,                                         -- 这一版来自哪台电脑（对方写进对象的本机名）；本机写的为 NULL
  updated_at TEXT NOT NULL
);
CREATE INDEX ix_vault_sync_pending ON vault_sync(pending, updated_at);
