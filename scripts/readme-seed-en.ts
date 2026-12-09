/**
 * README 示例数据（`scripts/readme-seed.ts`）的英文版：英文界面的截图配英文数据，看到的才是英文用户的样子
 * （英文标题更长，侧栏、表头、徽章是否溢出要拿它来看）。
 *
 * 不复制一份灌数据的步骤，而是把同一份步骤经 {@link englishSeedIo} 跑一遍：写入的请求体里每一句中文按下表换成英文，
 * 读回来的应答再换回中文，种子里按标题回查 key 的那一步照样对得上。表里漏了哪一句，写入时直接报错，不会悄悄混进中文。
 */
import type { SeedIo } from "./readme-seed.js";

export const ENGLISH: Readonly<Record<string, string>> = {
  移动端地图重构: "Mobile map rebuild",
  本地语义检索: "Local semantic search",
  "跨 Agent 协作中继": "Cross-agent relay",
  "示例数据：结构取自真实项目，字面内容已全部重写。":
    "Sample data: the structure comes from a real project; every line was rewritten.",
  "示例数据。": "Sample data.",
  交付新版地图与场景编辑: "Ship the new map and scene editor",
  三档分辨率视觉验收通过: "Visual review passes at all three resolutions",
  真机离线验收通过: "Offline acceptance passes on a real device",
  "静止态 CPU 占用低于 10%": "Idle CPU stays below 10%",
  "M1 渲染与交互闭环": "M1 Rendering and interaction loop",
  "M2 真机验收与发布": "M2 Device acceptance and release",
  地图手势与场景质量整改: "Fix map gestures and scene quality",
  "建立工程基线、架构契约与构建链":
    "Set up the engineering baseline, architecture contracts and build chain",
  实现场景控制器与按需渲染: "Implement the scene controller and on-demand rendering",
  三档分辨率截图与视觉验收: "Screenshots at three resolutions and visual review",
  "补齐性能 Overlay 的帧率采样": "Add frame-rate sampling to the performance overlay",
  评估三种渲染后端的取舍: "Weigh up three rendering backends",
  重写等轴相机的拖拽与选中判定: "Rewrite drag and hit-testing for the isometric camera",
  底栏按钮在窄屏被压扁: "Bottom bar buttons get squashed on narrow screens",
  升级家具模组的轮廓与材质: "Upgrade outlines and materials for the furniture models",
  真机安装与离线验收: "Install on a real device and accept offline",
  确认发布渠道与应用包名: "Confirm the release channel and app package name",
  替换启动图标与启动屏: "Replace the launcher icon and splash screen",
  返回键二次确认退出: "Ask before exiting on the back key",
  抽取多语言文案: "Extract strings for translation",
  "唯一一台同分辨率测试机已借出，归还前无法复现底栏压扁，也无法验证修复。":
    "The only test phone with this resolution is on loan. Until it's back, the squashed bottom bar can't be reproduced or the fix verified.",
  "需要确认上架渠道与最终应用包名，签名配置随之确定。":
    "Confirm the store channel and the final app package name; the signing config depends on them.",
  渲染后端选定按需重绘而非常驻渲染循环:
    "Rendering backend: redraw on demand instead of a constant render loop",
  "常驻渲染循环在中端机上稳定占用一个大核，静止场景也不掉负载；改为按需重绘后静止态 CPU 回到个位数。":
    "A constant render loop kept one big core busy on mid-range phones even with a static scene. Redrawing on demand brought idle CPU down to single digits.",
  场景编辑的坐标换算只允许有一处实现: "Scene editing converts coordinates in exactly one place",
  "拖拽、选中判定、吸附三条路径各自换算过一次，导致同一手势在三处得到不同结果。统一到单一换算入口。":
    "Drag, hit-testing and snapping each converted coordinates on their own, so one gesture gave three different results. They now share a single conversion.",
  真机验收依赖唯一一台测试机: "Device acceptance depends on a single test phone",
  "该机型是目前唯一能复现底栏压扁的设备，归还前无法验证修复。需要补一台同分辨率替代机。":
    "It's the only device that reproduces the squashed bottom bar, so the fix can't be verified until it's returned. We need a second phone with the same resolution.",
  "视觉回归必须看渲染截图，用例绿不算验收":
    "Visual regressions need rendered screenshots; green tests aren't acceptance",
  "底栏压扁在三档分辨率用例里全绿——用例只断言了元素存在，没有断言可见尺寸。":
    "The squashed bottom bar passed at all three resolutions: the tests only checked that the element existed, not its visible size.",
  "静止场景 CPU 占用从 26% 降到 4%": "Idle-scene CPU dropped from 26% to 4%",
  "同一台中端机、同一场景、同一采样窗口下的对比数据，来自性能 Overlay 的帧率与占用采样。":
    "Same mid-range phone, same scene, same sampling window, measured with the performance overlay's frame-rate and load sampling.",
  "Codex 场景渲染": "Codex scene rendering",
  "Claude 视觉复核": "Claude visual review",
  发布流水线: "Release pipeline",
  "渲染与交互闭环收口，转入真机验收；底栏压扁与相机判定两条并行推进。":
    "The rendering and interaction loop is wrapped up and device acceptance is next. The bottom bar and camera hit-testing move in parallel.",
  按需重绘替换常驻渲染循环: "Replaced the constant render loop with on-demand redraw",
  合并坐标换算入口: "Merge the coordinate conversion entry points",
  补一台同分辨率替代测试机: "Get a second test phone with the same resolution",
  "拖拽与选中判定已合并到单一坐标换算入口，吸附路径待迁移。":
    "Drag and hit-testing now share one coordinate conversion; snapping still has to move over.",
  迁移吸附路径: "Move snapping over",
  补一组换算一致性用例: "Add conversion consistency tests",
  "已在窄屏复现压扁，定位到底栏用了固定高度而非最小高度。":
    "Reproduced on a narrow screen: the bottom bar uses a fixed height instead of a minimum height.",
  改为最小高度并补可见尺寸断言: "Switch to a minimum height and assert the visible size",
  "轮廓与材质已全量替换，三档分辨率截图已产出，等待视觉复核。":
    "Outlines and materials are fully replaced and screenshots at all three resolutions are ready for visual review.",
  等待复核结论: "Waiting for the review verdict",
  "渲染与交互两条子线收口，真机验收受测试机可用性制约。":
    "Rendering and interaction are done; device acceptance is held up by test phone availability.",
  解除测试机阻塞后重排真机验收: "Reschedule device acceptance once the test phone is back",
  // native-screens 的补充数据（工程统计、临时任务、知识库）。
  工程统计示例: "Engineering stats sample",
  "示例数据：工程统计。": "Sample data: engineering stats.",
  整理发布说明里的截图清单: "Tidy up the screenshot list in the release notes",
  "WAL 文件只涨不缩时先查长读事务": "When the WAL file only grows, look for long read transactions",
  "长读事务会挡住 checkpoint，WAL 文件只涨不缩；读完就结束事务。":
    "A long read transaction blocks checkpoints, so the WAL file only grows. End each transaction as soon as you're done reading.",
  "WAL 文件持续变大、磁盘占用异常时": "When the WAL file keeps growing and disk usage looks wrong",
  "## 现象\n\nWAL 文件持续变大。\n\n## 原因\n\n有读事务一直没结束，checkpoint 无法越过它。\n\n## 处理\n\n- 读完立即结束事务\n- 必要时手动 `PRAGMA wal_checkpoint(TRUNCATE)`\n":
    "## Symptom\n\nThe WAL file keeps growing.\n\n## Cause\n\nA read transaction never ended, and checkpoints can't get past it.\n\n## Fix\n\n- End transactions as soon as you finish reading\n- If needed, run `PRAGMA wal_checkpoint(TRUNCATE)` by hand\n",
};

const CJK = /[\p{Script=Han}\u3000-\u303F\uFF01-\uFF5E]/u;
const CHINESE: ReadonlyMap<string, string> = new Map(
  Object.entries(ENGLISH).map(([zh, en]) => [en, zh]),
);

/** 一句中文换成英文；表里没有就报错（种子里新加的中文必须同时补英文）。 */
export function english(text: string): string {
  const found = ENGLISH[text];
  if (found !== undefined) return found;
  if (CJK.test(text)) throw new Error(`readme-seed-en: no English for ${JSON.stringify(text)}`);
  return text;
}

/** 幂等键是标识，不是给人看的文字：原样保留（种子里有用记录标题前几个字拼的）。 */
const IDENTIFIERS = new Set(["opId", "operationId"]);

function deepMap(value: unknown, map: (text: string) => string): unknown {
  if (typeof value === "string") return map(value);
  if (Array.isArray(value)) return value.map((item) => deepMap(item, map));
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>).map(([key, item]) => [
        key,
        IDENTIFIERS.has(key) ? item : deepMap(item, map),
      ]),
    );
  return value;
}

/** 同一套灌数据的步骤，写进去的是英文；读回来的换回中文，让种子里按中文标题回查 key 的那一步照样对得上。 */
export function englishSeedIo(io: SeedIo): SeedIo {
  const back = (value: unknown) => deepMap(value, (text) => CHINESE.get(text) ?? text);
  return {
    uiGet: async (path) => back(await io.uiGet(path)),
    uiPost: async (path, body) =>
      back(await io.uiPost(path, deepMap(body, english))) as Record<string, unknown>,
    agentPost: async (path, body) =>
      back(await io.agentPost(path, deepMap(body, english))) as Record<string, unknown>,
  };
}
