-- 搁置到某天（ATM-T-1348）：本机日期 `YYYY-MM-DD`，到那天零点拿回来；NULL 是没定日子。
-- 拿回来之后（KEPT）留着它，表示「到日子刚回来、还没人动过」：brief 把这样的排在前面。有了动静整行就由
-- 迁移 0009 的触发器删掉。
ALTER TABLE work_item_shelf ADD COLUMN until TEXT;
