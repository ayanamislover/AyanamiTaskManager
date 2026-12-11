// 机器空间（docs/multi-device-sync.md §10）的向量生成器：只用 Node 24 自带的 Number#toString、JSON、crypto、zlib
// 独立算出，不经过被测的 Rust。规格里写明的期望值在生成时逐条断言。
//
// 用法（仓库根，不需要安装任何依赖）：
//   node apps/desktop/native/sync-protocol/tests/vectors/desk/gen.mjs           核对：重新生成并与已提交的文件逐字节比较
//   node apps/desktop/native/sync-protocol/tests/vectors/desk/gen.mjs --write   重写向量文件
// 所有「随机」都来自固定种子（SHA-256 计数器），同一个 Node 版本下每次输出相同。
import { createCipheriv, createHash, createHmac, hkdfSync } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateRawSync } from "node:zlib";

const here = dirname(fileURLToPath(import.meta.url));
const writeMode = process.argv.includes("--write");
const stale = [];
const emit = (name, value) => {
  const text = JSON.stringify(value, null, 2) + "\n";
  const path = join(here, name);
  if (writeMode) {
    writeFileSync(path, text);
    return;
  }
  const old = existsSync(path) ? readFileSync(path, "utf8") : null;
  if (old !== text) stale.push(name);
};
const assert = (cond, msg) => {
  if (!cond) throw new Error("ASSERT " + msg);
};
const ch = (n) => String.fromCodePoint(n);
const sha = (b) => createHash("sha256").update(b).digest("hex");

// 固定种子的字节流：SHA-256("atm-desk-vectors/" + 用途 + "/" + 计数器)。
function stream(purpose) {
  let counter = 0;
  let pool = Buffer.alloc(0);
  return (n) => {
    while (pool.length < n) {
      pool = Buffer.concat([pool, createHash("sha256").update(`atm-desk-vectors/${purpose}/${counter++}`).digest()]);
    }
    const out = pool.subarray(0, n);
    pool = pool.subarray(n);
    return Buffer.from(out);
  };
}
const uniform = (bytes) => bytes(4).readUInt32BE(0) / 2 ** 32;

// ---- JCS ----
function jcs(v) {
  if (v === null || typeof v === "boolean") return JSON.stringify(v);
  if (typeof v === "number") {
    if (!Number.isFinite(v)) throw new Error("non-finite");
    return String(v);
  }
  if (typeof v === "string") return JSON.stringify(v);
  if (Array.isArray(v)) return "[" + v.map(jcs).join(",") + "]";
  const keys = Object.keys(v).sort(); // JS 字符串比较就是按 UTF-16 码元
  return "{" + keys.map((k) => JSON.stringify(k) + ":" + jcs(v[k])).join(",") + "}";
}
const bitsToNum = (hex) => Buffer.from(hex, "hex").readDoubleBE(0);

const numberTable = [
  ["0000000000000000", "0"], ["8000000000000000", "0"], ["0000000000000001", "5e-324"],
  ["8000000000000001", "-5e-324"], ["7fefffffffffffff", "1.7976931348623157e+308"],
  ["ffefffffffffffff", "-1.7976931348623157e+308"], ["4340000000000000", "9007199254740992"],
  ["c340000000000000", "-9007199254740992"], ["4430000000000000", "295147905179352830000"],
  ["44b52d02c7e14af5", "9.999999999999997e+22"], ["44b52d02c7e14af6", "1e+23"],
  ["44b52d02c7e14af7", "1.0000000000000001e+23"], ["3ff0000000000000", "1"],
  ["3e7ad7f29abcaf48", "1e-7"], ["444b1ae4d6e2ef4e", "999999999999999700000"],
  ["444b1ae4d6e2ef4f", "999999999999999900000"], ["444b1ae4d6e2ef50", "1e+21"],
  ["3eb0c6f7a0b5ed8c", "9.999999999999997e-7"], ["3eb0c6f7a0b5ed8d", "0.000001"],
  ["41b3de4355555553", "333333333.3333332"], ["41b3de4355555554", "333333333.33333325"],
  ["41b3de4355555555", "333333333.3333333"], ["41b3de4355555556", "333333333.3333334"],
  ["41b3de4355555557", "333333333.33333343"], ["becbf647612f3696", "-0.0000033333333333333333"],
  ["43143ff3c1cb0959", "1424953923781206.2"], ["3fb999999999999a", "0.1"],
  ["3ff4000000000000", "1.25"],
];
const numbers = numberTable.map(([bits, text]) => {
  const got = String(bitsToNum(bits));
  assert(got === text, `number ${bits}: ${got} vs ${text}`);
  return { bits, text };
});
const nonFinite = ["7fffffffffffffff", "7ff0000000000000", "fff0000000000000"];
for (const b of nonFinite) assert(!Number.isFinite(bitsToNum(b)), b);
// §2.6 列出的几例（按 JSON 文本给输入）。
const textCases = [
  ["1.0", "1"], ["0.1", "0.1"], ["-0.0", "0"], ["1e21", "1e+21"], ["1e-7", "1e-7"],
  ["123456789012345680000", "123456789012345680000"],
];
for (const [i, o] of textCases) assert(jcs(JSON.parse(i)) === o, i);
const sortInput = {
  "€": 1, [ch(13)]: 2, [ch(0xfb33)]: 3, "1": 4, [ch(0x1f600)]: 5, [ch(0x80)]: 6, "ö": 7,
  a: ch(0x2028) + ch(1) + '"' + "\\" + ch(9),
};
const sortOut = jcs(sortInput);
const bs = "\\";
const sortExpected =
  `{"${bs}r":2,"1":4,"a":"${ch(0x2028)}${bs}u0001${bs}"${bs}${bs}${bs}t","${ch(0x80)}":6,"ö":7,"€":1,"${ch(0x1f600)}":5,"${ch(0xfb33)}":3}`;
assert(sortOut === sortExpected, "sort example");
const strings = [ch(0x2028), ch(0x1f600), ch(0x7f) + ch(0) + ch(0x1f) + ch(8) + ch(12) + "\n\r\t", "汉"];
// 随机位模式（均匀取，覆盖各种量级与次正规数），再加一批「短十进制」（最容易出现两个同样短的候选）。
// 每项写成 "bits:text"。
const random = [];
const bitsRng = stream("doubles");
for (let i = 0; i < 3000; i++) {
  const b = bitsRng(8);
  const x = b.readDoubleBE(0);
  if (!Number.isFinite(x)) continue;
  random.push(b.toString("hex") + ":" + String(x));
}
const decRng = stream("decimals");
const buf = Buffer.alloc(8);
for (let i = 0; i < 1000; i++) {
  const digits = 1 + Math.floor(uniform(decRng) * 17);
  const mant = Math.floor(uniform(decRng) * 10 ** Math.min(digits, 15));
  const x = Number(`${mant}e${Math.floor(uniform(decRng) * 60) - 30}`) * (uniform(decRng) < 0.5 ? -1 : 1);
  if (!Number.isFinite(x)) continue;
  buf.writeDoubleBE(x, 0);
  random.push(buf.toString("hex") + ":" + String(x));
}
emit("jcs.json", {
  numbers,
  random,
  nonFinite,
  texts: textCases.map(([input, output]) => ({ input, output })),
  objects: [{ input: JSON.stringify(sortInput), output: sortOut }].concat(
    strings.map((s) => ({ input: JSON.stringify({ s }), output: jcs({ s }) })),
  ),
});

// ---- 摘要（§10.2）----
const digestRows = [
  ["wic", "01JFZ8M2Q4G7R5T6Y8V9W0X1Y2", { acceptance_json: "[]", local_no: 2000012, parent_id: null, title: "修登录页", weight: 1 }, "b61399b99d7453d805b354e25ae1b48b0bf2d7a78636c2cdc08195ca6d2dd757"],
  ["wis", "01JFZ8M2Q4G7R5T6Y8V9W0X1Y2", { assigned_site: null, phase: "IN_PROGRESS", reported_progress: 0.1, status: "IN_PROGRESS" }, "32e2471e2a12b3a9d0fee04775db2d402af3c6fc6a0e00688a8633622bd90486"],
  ["rel", ["01JFZ8M2Q4G7R5T6Y8V9W0X1Y2", "01JFZ8M2Q4G7R5T6Y8V9W0X1Y3", "BLOCKS"], null, "c5eb91ad42daca57fa212f3cad51727c071d10dc0791293ee4cbbd59f6a7621c"],
  ["kb", "rust-errors", { archived: 0, snapshot: { bodyMarkdown: "a\nb", origin_id: "01JFZ8M2Q4G7R5T6Y8V9W0X1Y4", title: "错误处理" } }, "8ad3589e470c2ed4479fe6cc8758fbdc8342fcb9288751a186c370227f36d90f"],
];
const digest = digestRows.map(([t, id, v, expect]) => {
  const text = jcs({ t, id, d: v === null ? 1 : 0, v });
  assert(sha(text) === expect, "digest " + t);
  return { t, id, mirror: v, jcs: text, sha256: expect };
});
const ckRows = [
  [1, "ACCEPTANCE", "单元测试通过", 1, "8e2e0f6da885286499913658b9cc24f9fc1b66c070326d613215def40c1086d5"],
  [0, "ACCEPTANCE", "Docs updated", 2.5, "da49c93191a859dd40dd608fdbc51548c31e6728e2840a0bbf43d059e2a3ab17"],
];
const ck = ckRows.map(([evidence_required, kind, title, weight, expect]) => {
  const text = jcs({ evidence_required, kind, title, weight });
  assert(sha(text) === expect, "ck " + title);
  return { evidence_required, kind, title, weight, jcs: text, sha256: expect };
});
emit("digest.json", { units: digest, checklist: ck });

// ---- 密钥与哈希名（§10.3）----
const secretBytes = Buffer.from([...Array(32).keys()]);
const secret = secretBytes.toString("base64url");
assert(secret === "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8", "secret");
const derive = (info, salt = "atm-desk/v1") => Buffer.from(hkdfSync("sha256", secretBytes, salt, info, 32));
const aead = derive("aead");
const names = derive("names");
const hmac = (m) => createHmac("sha256", names).update(m).digest("hex");
const project = "01JFZ8M2Q4G7R5T6Y8V9W0X1Z0";
const task = "01JFZ8M2Q4G7R5T6Y8V9W0X1Y2";
const keys = {
  secret,
  aead: aead.toString("hex"),
  names: names.toString("hex"),
  kid: hmac("kid").slice(0, 8),
  project: { id: project, P: hmac("project:" + project).slice(0, 20) },
  code: { code: "ATM", C: hmac("code:ATM").slice(0, 20) },
  item: { project, task, E: hmac(`item:${project}:${task}`).slice(0, 20) },
  // 同一串密钥在手机空间（salt atm-sync/v1）里的 kid：两种空间必须不同。
  phoneKid: createHmac("sha256", derive("names", "atm-sync/v1")).update("kid").digest("hex").slice(0, 8),
};
assert(keys.aead === "e5ec08fee7ff223c789f793dd966c50db51e9fcf875c0d49536803ea97a2fc68", "aead");
assert(keys.names === "17c5d7bf8a3518b41e04aa3b79e4f05ec097fd0e61065296305ae25ef82f57df", "names");
assert(keys.kid === "c9943660", "kid");
assert(keys.project.P === "f88e8c70446df724a856", "P");
assert(keys.code.C === "12de970f64e2f2d9dd09", "C");
assert(keys.item.E === "9a4f53d7dcf489735f84", "E");
emit("keys.json", keys);

// ---- 信封 v2（§10.4）----
const PART = 160000;
function seal(logicalKey, plaintext, iv) {
  const compressed = plaintext.length > 1024;
  const body = compressed ? deflateRawSync(plaintext, { level: 6 }) : plaintext;
  const c = createCipheriv("aes-256-gcm", aead, iv);
  c.setAAD(Buffer.from(logicalKey, "utf8"));
  const ct = Buffer.concat([c.update(body), c.final(), c.getAuthTag()]);
  const text = ct.toString("base64url");
  const d = sha(ct).slice(0, 16);
  const n = Math.max(1, Math.ceil(text.length / PART));
  const head = { key: logicalKey, data: { v: 2, kid: keys.kid, iv: iv.toString("base64url"), z: compressed ? 1 : 0, n, d, c: text.slice(0, PART) } };
  const shards = [];
  for (let i = 1; i < n; i++) shards.push({ key: `${logicalKey}.${d}.${i}`, data: { v: 2, d, i, c: text.slice(i * PART, (i + 1) * PART) } });
  return { head, shards };
}
const space = "0123456789abcdef01234567";
const mKey = `atm2/${space}/p/${keys.project.P}/m`;
const mPlain = '{"v":1,"k":"m","id":"01JFZ8M2Q4G7R5T6Y8V9W0X1Z0","code":"ATM","home":0,"deleted":false}';
const fixed = seal(mKey, Buffer.from(mPlain), Buffer.from("000102030405060708090a0b", "hex"));
assert(fixed.head.data.d === "d9585c5806722016", "fixed d");
assert(fixed.head.data.c === "6DgSJ9Ht7XeN0ToCAS7NM0G4hghiSjheSm4NNche-clNDyN9TKWt8MbFIKTAmi_XcNMhPAOZNc8AwS9oeBJ1te5Iz1B9WJNe3Y7I9VwoWTQf766k4hYbY8Y6dZ-FskA9TAOUicWfAA", "fixed c");
// 「解得开」向量：压缩单片（清单键），与压缩多片（分区键，明文不可压缩）。
const envRng = stream("envelope");
const big = JSON.stringify({ v: 1, k: "c", blob: envRng(90000).toString("base64url") + envRng(40000).toString("hex") });
const zKey = `atm2/${space}/p/${keys.project.P}/cm`;
const zPlain = JSON.stringify({ v: 1, k: "cm", text: "ATM ".repeat(3000) });
const cKey = `atm2/${space}/p/${keys.project.P}/c/00112233445566778899aabbccddeeff`;
const compressedSingle = seal(zKey, Buffer.from(zPlain), envRng(12));
const multi = seal(cKey, Buffer.from(big), envRng(12));
assert(compressedSingle.head.data.z === 1 && compressedSingle.head.data.n === 1, "z single");
assert(multi.head.data.n >= 2, "multi");
emit("envelope_v2.json", {
  secret,
  fixed: { logicalKey: mKey, iv: "000102030405060708090a0b", plaintext: mPlain, head: fixed.head.data },
  open: [
    { name: "compressed", logicalKey: zKey, plaintext: zPlain, ...compressedSingle },
    { name: "multiPart", logicalKey: cKey, plaintext: big, ...multi },
  ],
});

// ---- 配对码 atmd1:（§5.2）----
const pay = { v: 1, u: "https://relay.example.com", a: "atm-desk", t: "relay-token-0123456789", s: space, k: secret, n: "台式机", x: 1765400000000 };
const enc = (o, prefix = "atmd1:") => prefix + Buffer.from(JSON.stringify(o)).toString("base64url");
const noX = Object.fromEntries(Object.entries(pay).filter(([k]) => k !== "x"));
const phone = { v: 1, u: pay.u, a: "atm-sync", t: pay.t, s: space, k: secret, n: "台式机" };
emit("pairing_atmd1.json", {
  payload: pay,
  code: enc(pay),
  cases: [
    { name: "valid", code: enc(pay), now: pay.x - 1, ok: true },
    { name: "expired", code: enc(pay), now: pay.x, error: "PAIRING_CODE_EXPIRED" },
    { name: "phone code at desk entry", code: enc(phone, "atm1:"), now: 0, error: "PAIRING_CODE_WRONG_PURPOSE" },
    { name: "extra field", code: enc({ ...pay, extra: 1 }), now: 0, error: "PAIRING_CODE_INVALID" },
    { name: "missing x", code: enc(noX), now: 0, error: "PAIRING_CODE_INVALID" },
    { name: "v=2", code: enc({ ...pay, v: 2 }), now: 0, error: "PAIRING_CODE_INVALID" },
  ],
  phoneEntry: { code: enc(pay), error: "PAIRING_CODE_WRONG_PURPOSE" },
});

// ---- 覆盖（格式部分，§10.6）与 B 大小 ----
const S = "0000.0000000000000000";
const T = "0001.0000000000000000";
const R = "0002.0000000000000000";
emit("coverage.json", {
  covered: [
    { cov: { [S]: { p: 10, x: [12, 15] } }, s: S, q: 10, expect: true },
    { cov: { [S]: { p: 10, x: [12, 15] } }, s: S, q: 11, expect: false },
    { cov: { [S]: { p: 10, x: [12, 15] } }, s: S, q: 12, expect: true },
    { cov: { [S]: { p: 10, x: [12, 15] } }, s: S, q: 16, expect: false },
    { cov: { [S]: { p: 10, x: [12, 15] } }, s: T, q: 1, expect: false },
  ],
  superset: [
    { old: { [S]: { p: 10, x: [12] } }, new: { [S]: { p: 12 } }, ret: [], expect: true },
    { old: { [S]: { p: 10, x: [12] } }, new: { [S]: { p: 11 } }, ret: [], expect: false },
    { old: { [S]: { p: 10 }, [R]: { p: 5 } }, new: { [S]: { p: 10 } }, ret: [R], expect: true },
  ],
});
const MAXQ = 2 ** 53 - 1;
const bObj = (cov) => jcs({ cov, k: "B", v: 1 });
const many = {};
for (let i = 0; i < 1000; i++) many[`0000.${i.toString(16).padStart(16, "0")}`] = { p: MAXQ };
const bRows = [
  { name: "one stream p=1", cov: { [S]: { p: 1 } }, bytes: 55 },
  { name: "one stream p=max", cov: { [S]: { p: MAXQ } }, bytes: 70 },
  { name: "1000 streams p=max", cov: many, bytes: 47023 },
  { name: "with exceptions", cov: { [S]: { p: 10, x: [12, 15] } }, bytes: 68, text: '{"cov":{"0000.0000000000000000":{"p":10,"x":[12,15]}},"k":"B","v":1}' },
];
for (const r of bRows) {
  const text = bObj(r.cov);
  assert(Buffer.byteLength(text) === r.bytes, `b_size ${r.name}: ${Buffer.byteLength(text)}`);
  if (r.text) assert(text === r.text, "b text");
}
// 1000 条流的那一行不写出 cov，只写生成规则：流 ID 为 `0000.<i 的 16 位 hex>`，i = 0..count。
emit("b_size.json", bRows.map((r) => (r.cov === many ? { name: r.name, generated: { count: 1000, p: MAXQ }, bytes: r.bytes } : r)));

// ---- 外置块的 k 与 i（§5.11 勘误）：同一记录里两个外置镜像与一个外置事件 ----
// 块序号 k 在整条记录内按出现顺序（先 op、后事件）连续分配；块明文的 i 是这份镜像或载荷内的序号。
const CHUNK_RAW_MAX = 3145536;
const mirrors = [
  { rule: { field: "blob", fill: "a", count: CHUNK_RAW_MAX + 100 } }, // 两块：k 0、1，i 0、1
  { rule: { field: "blob", fill: "b", count: 200000 } }, // 一块：k 2，i 0
];
const payloadRule = { field: "e", fill: "c", count: 170000 }; // 一块：k 3，i 0
const build = (r) => Buffer.from(jcs({ [r.field]: r.fill.repeat(r.count) }));
const chunk = (text) => {
  const out = [];
  for (let off = 0, i = 0; off < Math.max(text.length, 1); off += CHUNK_RAW_MAX, i++) {
    out.push(jcs({ c: text.subarray(off, off + CHUNK_RAW_MAX).toString("base64url"), i, k: "o", v: 1 }));
  }
  return out;
};
const stream0 = "0001.77ab000000000000";
const q = 46;
let k = 0;
const blocks = [];
const external = (r) => {
  const text = build(r);
  assert(text.length > 160 * 1024, "外置阈值");
  const ks = [];
  chunk(text).forEach((pt, i) => {
    blocks.push({ k, i, key: `atm2/${space}/p/${keys.project.P}/o/${stream0}/${String(q).padStart(16, "0")}-${k}`, bytes: Buffer.byteLength(pt), sha256: sha(pt) });
    ks.push(k++);
  });
  return { o: ks, h: sha(text) };
};
const rev = `0193f5c2a1b20000.00000001.${"ab".repeat(32)}`;
const ops = mirrors.map((m, n) => {
  const { o, h } = external(m.rule);
  return { t: "wic", id: `01J${n}`, r: rev, b: null, cr: rev, o, h };
});
const pe = external(payloadRule);
const record = {
  q, hlc: "0193f5c2a1b20000", ltx: "cd".repeat(16), part: 0, parts: 1, ops,
  ev: [{ id: "01E", type: "progress.added", payload: null, po: pe.o, ph: pe.h }],
  crit: [], pv: 1,
};
assert(JSON.stringify(ops.map((o) => o.o)) === "[[0,1],[2]]" && JSON.stringify(pe.o) === "[3]", "k");
assert(JSON.stringify(blocks.map((b) => b.i)) === "[0,1,0,0]", "i");
emit("blocks.json", {
  space, scope: keys.project.P, stream: stream0, q,
  mirrors: mirrors.map((m) => m.rule), payload: payloadRule,
  record: JSON.stringify(record), blocks,
});

if (!writeMode) {
  if (stale.length) {
    console.error("向量与生成器不一致：" + stale.join(", ") + "（确认后用 --write 重写）");
    process.exit(1);
  }
  console.log("ok：全部向量与生成器一致");
} else {
  console.log("已重写", here);
}
