// JS 数字格式的独立期望：由 node 生成，不经过本 crate 的任何代码。
//
// 用法：node numbers.mjs <输出目录>
// 输出 numbers.json：{ node, numbers: [[f64 的 16 位十六进制位模式, JSON.stringify(x)], ...] }
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];

// 数字：特殊值、10 的幂、2^53 附近、随机位模式、随机“好看”的小数。
const view = new DataView(new ArrayBuffer(8));
const bits = (x) => {
  view.setFloat64(0, x);
  return view.getBigUint64(0).toString(16).padStart(16, "0");
};
const numbers = new Map();
const add = (x) => {
  if (Number.isFinite(x)) numbers.set(bits(x), JSON.stringify(x));
};
[
  0,
  -0,
  1,
  -1,
  0.1,
  0.2,
  0.30000000000000004,
  1 / 3,
  2 / 3,
  Math.PI,
  Math.E,
  Number.MAX_VALUE,
  Number.MIN_VALUE,
  Number.EPSILON,
  Number.MAX_SAFE_INTEGER,
  Number.MAX_SAFE_INTEGER + 2,
  2 ** 53,
  2 ** 64,
  2 ** 32 - 1,
  2 ** 31,
  1e21,
  1e21 - 65536,
  999999999999999900000,
  1e-6,
  1e-7,
  1.5e-7,
  123456789,
  0.000001234,
  5e-324,
  2.2250738585072014e-308,
  2.225073858507201e-308,
].forEach(add);
for (let e = -330; e <= 310; e++) {
  add(Number(`1e${e}`));
  add(Number(`7.5e${e}`));
  add(-Number(`3.3333333333333335e${e}`));
}
// 固定种子（mulberry32），文件可复现。
let seed = 0x5eed2026;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const u32 = () => Math.floor(random() * 4294967296);
// 最短位数下两个候选与 x 等距（x 的精确十进制展开恰好多一位、末位是 5）时，JS 取末位为偶数的那个
// （W1 peer r4 P2-08）。二进制分数 a + b / 2^k 的精确展开短，这种情况多。
// eslint-disable-next-line no-loss-of-precision -- 这两个字面量就是要 JS 自己按最短位数取整的输入
[1951.0000610351562, -1951.0000610351562].forEach(add);
for (let i = 0; i < 4000; i++) {
  const k = 8 + Math.floor(random() * 40);
  const a = Math.floor(random() * 2 ** Math.floor(random() * 40));
  const b = Math.floor(random() * 2 ** Math.min(k, 30)) * 2 ** Math.max(0, k - 30) + 1;
  const x = (a + b / 2 ** k) * (random() < 0.5 ? 1 : -1) * 10 ** (Math.floor(random() * 9) - 4);
  add(x);
  add(a + b / 2 ** k);
}
for (let i = 0; numbers.size < 12000 && i < 100000; i++) {
  view.setUint32(0, u32());
  view.setUint32(4, u32());
  add(view.getFloat64(0));
  add(Math.round(random() * 1e6) / 10 ** Math.floor(random() * 12));
}
writeFileSync(
  join(dir, "numbers.json"),
  JSON.stringify({ node: process.version, numbers: [...numbers.entries()] }) + "\n",
);
console.log(numbers.size);
