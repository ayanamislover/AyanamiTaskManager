/**
 * 接力演练（scripts/desk-drill.ts）的目录与秘密处理。
 *
 * 目录：全在 `output/desk-drill/` 下，独占。
 *
 * `output/drill/` 是安装演练（scripts/install-drill.ts）、旧版本演练包（scripts/build-drill-package-20.ts）与发布组装
 * （scripts/assemble-release.ts 读它的 report.json）共用的，接力演练一个字节都不碰它（评审 sync-tail R1-1）。
 *
 *   output/desk-drill/
 *     run/           本轮的沙箱：A 的数据根与合成 home（a-data、a-home）、B 的数据根（b）、中继（relay）、日志。每轮清空
 *     NN-*.png       截图（配对码遮住）；fail-a.png、fail-b.png 是中断时的截图
 *     report.json    本轮的检查结果
 *     sync-drill.md  演练记录（手写，脚本不碰）
 */
import { existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { basename, isAbsolute, join, relative, resolve } from "node:path";

export const DESK_DRILL_DIR = "desk-drill";

export type DeskDrillLayout = {
  /** `output/desk-drill`。 */
  root: string;
  /** 本轮的沙箱，每轮清空。 */
  run: string;
  /** 给 `prepareSandbox` 的名字（相对 output/）：A 的数据根与合成 home 落在 `run/a-data`、`run/a-home`。 */
  sandboxName: string;
  b: string;
  relay: string;
  report: string;
  shot: (name: string) => string;
};

export function deskDrillLayout(outputRoot: string): DeskDrillLayout {
  const root = join(resolve(outputRoot), DESK_DRILL_DIR);
  const run = join(root, "run");
  return {
    root,
    run,
    sandboxName: `${DESK_DRILL_DIR}/run/a`,
    b: join(run, "b"),
    relay: join(run, "relay"),
    report: join(root, "report.json"),
    shot: (name) => join(root, name),
  };
}

/** 上一轮留下、这一轮要重写的产物：截图与报告。演练记录等别的文件不动。 */
const PRODUCED = /^(?:\d{2}-[\w-]+\.png|fail-[ab]\.png|report\.json)$/u;

function inside(parent: string, candidate: string): boolean {
  const path = relative(parent.toLowerCase(), candidate.toLowerCase());
  return path !== "" && !path.startsWith("..") && !isAbsolute(path);
}

/**
 * 每轮开始：清空 `run/`，删掉上一轮的截图与报告，再建出本轮要的目录。只碰 `output/desk-drill/` 里面，
 * 动手前核对每个要删的路径都在它里面。
 */
export function resetDeskDrill(layout: DeskDrillLayout): void {
  if (basename(layout.root) !== DESK_DRILL_DIR) throw new Error(`DESK_DRILL_ROOT: ${layout.root}`);
  for (const path of [layout.run, layout.b, layout.relay, layout.report]) {
    if (!inside(layout.root, path)) throw new Error(`DESK_DRILL_OUTSIDE: ${path}`);
  }
  rmSync(layout.run, { recursive: true, force: true, maxRetries: 3 });
  if (existsSync(layout.root)) {
    for (const name of readdirSync(layout.root)) {
      if (PRODUCED.test(name)) rmSync(join(layout.root, name), { force: true });
    }
  }
  mkdirSync(layout.b, { recursive: true });
  mkdirSync(layout.relay, { recursive: true });
}

/**
 * 打印前抹掉秘密（评审 sync-tail R1-2）：本轮已知的中继 token 与配对码原样替换，另外任何 `atm1:` / `atmd1:` 开头的码
 * （没来得及登记的、截断的）一律只留前缀。
 */
export function redactDrillSecrets(text: string, known: readonly string[]): string {
  let out = text;
  for (const secret of known) if (secret) out = out.split(secret).join("<已遮>");
  return out.replace(/atmd?1:[A-Za-z0-9_-]+/gu, (m) => `${m.slice(0, m.indexOf(":") + 1)}<已遮>`);
}
