/**
 * 数据根里用户看得到的业务内容，列成便于逐步对照的形状（掉电演练的证据）：
 *
 *   projects  `<代码> <名称>`
 *   records   `<代码> <类型>#<序号> <标题> [<状态>]`
 *
 * 只读打开（`readOnly`）`N\data\atm.sqlite`；库不在时返回 `null`。
 */
import { existsSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

export type Business = { projects: string[]; records: string[] };

type ProjectRow = { code: string; name: string };
type RecordRow = { code: string; kind: string; local_no: number; title: string; status: string };

export function v3Business(n: string): Business | null {
  const path = join(n, "data", "atm.sqlite");
  if (!existsSync(path)) return null;
  const db = new DatabaseSync(path, { readOnly: true });
  try {
    const projects = db
      .prepare("SELECT code, name FROM projects ORDER BY code")
      .all() as ProjectRow[];
    const rows = db
      .prepare(
        "SELECT p.code AS code, r.kind, r.local_no, r.title, r.status FROM records r JOIN projects p ON p.id = r.project_id ORDER BY p.code, r.local_no",
      )
      .all() as RecordRow[];
    return {
      projects: projects.map((p) => `${p.code} ${p.name}`),
      records: rows.map(
        (row) => `${row.code} ${row.kind}#${row.local_no} ${row.title} [${row.status}]`,
      ),
    };
  } finally {
    db.close();
  }
}

export const sameBusiness = (left: Business | null, right: Business | null): boolean =>
  JSON.stringify(left) === JSON.stringify(right);
