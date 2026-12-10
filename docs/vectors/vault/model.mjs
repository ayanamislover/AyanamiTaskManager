#!/usr/bin/env node
// 密钥库规格第 II 部分（同步与恢复码）的小范围穷举模型。Node ≥ 18，无依赖。
//
//   node docs/vectors/vault/model.mjs          新规则下全部场景全绿；每条旧规则在它的场景里变红（先验红）
//   node docs/vectors/vault/model.mjs --list   列出场景、不变量、旧规则与评审反例的对照
//   node docs/vectors/vault/model.mjs --trace  变红时打印最短反例路径
//   node docs/vectors/vault/model.mjs --deep   每个场景的崩溃与响应丢失各多 1 次（慢）
//
// 抽象（与规格 §II.1 一一对应）：
// - 钥匙是字符串名字；认证 = 手里有那把钥匙。成员封装的发送方由静态 DH 认证，所以封装的 from 不可伪造。
// - 云端每个空间：v/m（单份可变文档）、v/w/<e>/<id>、v/r/<e>.<rv>、一个条目的指针 v/i、加入申请 v/j。
// - CAS 有四种结果：成功、成功但响应丢失、409、网络失败（没写）。崩溃清掉内存状态，只留已提交的本机状态。
// - 读可以返回：当前版本；（--replay 场景）任意一份历史版本（中继回放）；（--fault 场景）读失败。
// - 一次「读 → 判定 → 本机事务」按一个动作建模：判定依据的都是不会撤回的事实（已认证的提交、已取消的占位），
//   读之后云端再变只会让下一轮判定看到更新的状态。
// - 正常路径 = 允许崩溃、响应丢失、并发的另一台机器、用户的正常操作；不允许攻击者。
// - 攻击者 R：被撤销的旧成员（有旧空间的一切），可能拿到新配对码（ADR-020:397 的假设），能往新空间写它自己的
//   封装与清单；不能冒充别人的身份私钥，不能让用户在核对码上点「一致」。

const clone = (x) => structuredClone(x);
const uniq = (a) => [...new Set(a.filter((x) => x != null))].sort();
const sk = (s) => JSON.stringify(s);

// ---------------------------------------------------------------------------------------------
// 旧规则开关：每个开关把对应的一条规则换回评审指出问题时的写法。新规则 = 全部关闭。
// ---------------------------------------------------------------------------------------------
const OLD = {
  R1_P1_01: ["换纪元补发：云端指针 r ≥ 本机就标 DONE，跨纪元也不替换", "CHG1", "INV-5"],
  R1_P1_02: ["上传：认证不过（含较新纪元读不开）就覆盖", "CHG1", "INV-3"],
  R1_P1_08: ["墓碑清理：不核对云端仍是同一份墓碑就删除", "TOMB", "INV-3"],
  R2_P1_01: ["换纪元：恢复时不认证，next.cid 不是本次就放弃", "CHG1", "INV-1"],
  R2_P1_02: ["CREATE 复用 CHANGE 判定：没有本次 next 就放弃", "CRT", "INV-1"],
  R2_P1_03: ["采用新纪元：待轮换 LK 只在内存里", "CHG1", "INV-5"],
  R3_P1_01: ["恢复封装冲突：要求解开对方的封装（成员没有 rsk）", "CRT", "INV-5"],
  R3_P1_02: ["换纪元：e = to_e 而是别人的 VK 判为不可能（等待）", "CHG2", "INV-5"],
  R3_P1_03: ["换空间：新空间准备钥匙不在保留集合，启动回收删掉", "RKC", "INV-1"],
  R4_P1_01: ["重开同步：认证不过也清停用引用、删钥匙", "REOPEN", "INV-1"],
  R5_P1_01: ["重开同步：不比高水位，旧清单不含本机就清引用", "REOPEN", "INV-1"],
  R5_P1_03: ["通则：旧纪元指针读不开（Unknown）就不许替换", "CHG1", "INV-5"],
  R5_P1_04: ["恢复加入：不持久化受信成员，JOINING 只认 vault_devices", "RECJ", "INV-5"],
  R5_P2_01: ["核对证据只绑定 rv", "RKC", "INV-8"],
  R6_P1_02: [
    "换空间保留方：按名册（site）自动接受发起方的封装（R5-P1-02、R6-P1-01 同一根因）",
    "RKX",
    "INV-2",
  ],
  R6_P1_03: ["§4.6：JOINING 的封装校验只认 vault_devices", "SASJ", "INV-5"],
  R6_P1_04: ["总表：ADVANCED 一律放弃本次并采用", "CHG1", "INV-1"],
  R6_P1_05: ["占位成功只记 step，不进高水位", "CHG1R", "INV-1"],
  R6_P1_06: ["rekey 重置：保留旧 vault_sync 走普通加入", "RKC", "INV-7"],
  R6_P2_03: ["恢复加入：完成时按重读到的 v/r 记核对证据", "RECJ", "INV-8"],
};
// 方案 C 下结构上不可达的反例：用 RKC 里的可达性断言证明它不会出现
const UNREACH = {
  R4_P1_02:
    "发起方建锚完成之前，新空间 v/m 不会被别人推进（没人能在它 ACTIVE 之前拿到新空间的 VK）；r4 的「重试遇到已推进的清单永久等待」因此不可达。RKC 每个状态断言：发起方在 JOINING 时，新空间 v/m 若用它登记的钥匙，ver 必为 1",
};
const INVS = {
  "INV-1":
    "没有已认证的证据不放弃、不删钥匙：放弃时操作在云端确实不会再生效；本机引用的钥匙都在；云端仍需要的钥匙不删（用户重置除外）",
  "INV-2": "被撤销者不进入新空间、新纪元的信任：诚实电脑在用或登记的新空间钥匙，攻击者都不知道",
  "INV-3":
    "已提交的事实不回退：操作步骤不倒退、不回到旧空间；云端指针的纪元不倒退；墓碑清理不删较新的状态",
  "INV-4": "高水位单调：同一空间里 (e, ver) 不减（ACTIVE、JOINING、停用引用各自的高水位）",
  "INV-5": "正常路径最终收敛：没有攻击者时，每个终止状态都达到场景目标",
  "INV-6": "每个等待态都有用户出口（重置或关闭同步）",
  "INV-7": "撤销边界：新空间里诚实电脑接受的状态只来自 BV ∪ 保留电脑的自有写入",
  "INV-8": "核对证据只指向本机用恢复码解开过的那份封装；显示「已核对」时它就是当前的恢复封装",
};

const DEEP = process.argv.includes("--deep"); // 崩溃与响应丢失各多 1 次
let F = {}; // 当前运行的旧规则开关
let CFG = {}; // 当前场景配置

// ---------------------------------------------------------------------------------------------
// 云端
// ---------------------------------------------------------------------------------------------
function writeVm(s, sp, vm) {
  const c = s.c[sp];
  if (CFG.replay && c.vm) c.hist.push(c.vm);
  c.vm = vm;
}

// observe：规格 §II.3「observe」。返回 {k:'absent'|'unknown'} 或 {k:'auth', vm, src, fresh}
function classify(s, id, ctx, vm) {
  if (!vm) return { k: "absent" };
  if (vm.garbage) return { k: "unknown" };
  let src = null;
  if (ctx.inuse && vm.key === ctx.inuse) src = "INUSE";
  else if (ctx.opk.includes(vm.key)) src = "OPKEY";
  else if (vm.e > ctx.hw.e) {
    const w = s.c[ctx.sp].vw[`${vm.e}/${id}`];
    if (w && ctx.T.includes(w.from) && w.key === vm.key) src = "WRAP";
  }
  if (!src) return { k: "unknown" };
  let fresh;
  if (vm.e < ctx.hw.e || (vm.e === ctx.hw.e && vm.ver < ctx.hw.ver)) fresh = "STALE";
  else if (vm.e === ctx.hw.e) fresh = "CURRENT";
  else if (vm.e <= vm.ehi && vm.mem.includes(id)) fresh = "ADVANCED";
  else return { k: "unknown" };
  return { k: "auth", vm, src, fresh };
}
function observeAll(s, id, ctx) {
  const c = s.c[ctx.sp];
  const cands = [c.vm, ...(CFG.replay ? c.hist : [])];
  const res = cands.map((vm) => classify(s, id, ctx, vm));
  if (CFG.fault) res.push({ k: "unknown" });
  const seen = new Set();
  return res.filter((r) => {
    const k = sk(r);
    if (seen.has(k)) return false;
    seen.add(k);
    return true;
  });
}

// 判定上下文：规格 §II.3 的表「ctx 由状态构造」
function ctxOf(p) {
  if (p.ss === "ACTIVE")
    return {
      sp: p.sp,
      hw: { e: p.e, ver: p.ver },
      inuse: p.vk,
      opk: p.op?.kt ? [p.op.kt] : [],
      T: p.dev,
    };
  if (p.ss === "JOINING") {
    const j = p.join;
    let T = j.T;
    if (F.R6_P1_03 && j.via === "SAS") T = p.dev;
    if (F.R5_P1_04 && j.via === "RECOVERY") T = p.dev;
    return { sp: j.sp, hw: { e: j.e, ver: j.ver }, inuse: null, opk: [j.k], T };
  }
  if (p.parked) {
    const pk = p.parked;
    const hw = F.R5_P1_01 ? { e: pk.e, ver: -1 } : { e: pk.e, ver: pk.ver };
    return { sp: pk.sp, hw, inuse: pk.vk, opk: [], T: pk.dev };
  }
  return null;
}

// ---------------------------------------------------------------------------------------------
// 本机
// ---------------------------------------------------------------------------------------------
function acceptVm(p, vm) {
  if (vm.e !== p.e) {
    p.e = vm.e;
    p.ver = vm.ver;
  } else p.ver = Math.max(p.ver, vm.ver);
  p.dev = uniq(vm.mem);
  p.rv = vm.rv;
  p.rpk = vm.rpk;
  p.rk = vm.rk;
  if (vm.rk) p.keys = uniq([...p.keys, vm.rk]);
}
function adopt(s, id, vm, key) {
  const m = s.m[id];
  const p = m.p;
  acceptVm(p, vm);
  p.vk = key;
  p.keys = uniq([...p.keys, key]);
  if (F.R2_P1_03) m.v.lk = true;
  else p.lkPend = true;
}
function refs(p, strict = false) {
  const r = [p.vk, p.rk, p.op?.kt, p.op?.rk, p.parked?.vk, p.parked?.rk];
  if (p.join && (strict || !(F.R3_P1_03 && p.rekey))) r.push(p.join.k);
  return uniq(r);
}
function gc(p) {
  const keep = new Set(refs(p));
  p.keys = p.keys.filter((k) => keep.has(k));
}
function startup(p) {
  if (p.op) return { nx: "decide" };
  if (p.ss === "JOINING") return { nx: "jdecide" };
  if (p.ss === "REKEYING" && p.rekey?.role === "I") return { nx: "anchorPrep" };
  return {};
}
function deadOp(s, sp, op) {
  const vm = s.c[sp].vm;
  if (!vm || vm.garbage) return false;
  if (op.kind === "CHANGE") {
    if (vm.e === op.t && vm.key === op.kt) return false;
    if (vm.next?.cid === op.cid) return false;
    if (
      op.step === "PREPARED" &&
      vm.e === op.from &&
      !vm.next &&
      vm.ehi === op.t - 1 &&
      vm.rv === op.rv0
    )
      return false;
    return true;
  }
  if (vm.rk === op.rk) return false;
  if (vm.e === op.e0 && vm.rv === 0 && !vm.rk) return false;
  return true;
}
function abandon(st, id) {
  const s = clone(st);
  const q = s.m[id].p;
  const op = q.op;
  if (!deadOp(s, q.sp, op))
    s.g.v.push(`INV-1 ${id} 放弃 ${op.kind}(${op.cid}) 时它在云端仍可能生效`);
  q.op = null;
  gc(q);
  s.m[id].v = {};
  return s;
}

// ---------------------------------------------------------------------------------------------
// CAS 的四种结果
// ---------------------------------------------------------------------------------------------
function cas(st, label, ok, apply, onOk, onUnk) {
  const out = [];
  if (ok) {
    const a = clone(st);
    apply(a);
    onOk(a);
    out.push([`${label}：成功`, a]);
    if (st.b.lost > 0) {
      const b = clone(st);
      apply(b);
      b.b.lost--;
      onUnk(b);
      out.push([`${label}：成功但响应丢失`, b]);
    }
  } else {
    const a = clone(st);
    onUnk(a);
    out.push([`${label}：409`, a]);
  }
  if (st.b.lost > 0) {
    const c = clone(st);
    c.b.lost--;
    onUnk(c);
    out.push([`${label}：网络失败`, c]);
  }
  return out;
}
const setV = (id, v) => (s) => {
  s.m[id].v = { ...v, lk: s.m[id].v.lk };
};

// ---------------------------------------------------------------------------------------------
// 流程：接收清单（ACTIVE，无进行中的操作）
// ---------------------------------------------------------------------------------------------
function recv(st, id) {
  const p = st.m[id].p;
  if (p.ss !== "ACTIVE" || p.op || !CFG.recv?.includes(id)) return [];
  const out = [];
  for (const r of observeAll(st, id, ctxOf(p))) {
    if (r.k !== "auth" || r.fresh === "STALE") continue;
    if (r.fresh === "CURRENT" && r.vm.ver > p.ver) {
      const s = clone(st);
      acceptVm(s.m[id].p, r.vm);
      out.push([`${id} 接收清单 ver ${r.vm.ver}`, s]);
    } else if (r.fresh === "ADVANCED") {
      const s = clone(st);
      const w = s.c[p.sp].vw[`${r.vm.e}/${id}`];
      adopt(s, id, r.vm, w.key);
      gc(s.m[id].p);
      out.push([`${id} 采用新纪元 ${r.vm.e}`, s]);
    }
  }
  return out;
}

// 待轮换 LK（采用之后）
function lkRotate(st, id) {
  const m = st.m[id];
  if (!(m.p.lkPend || m.v.lk)) return [];
  const s = clone(st);
  s.m[id].p.lkE = s.m[id].p.e;
  s.m[id].p.lkPend = false;
  s.m[id].v.lk = false;
  return [[`${id} 轮换 LK`, s]];
}

// 指针：接收与上传（含换纪元后的补发）
function ptr(st, id) {
  const p = st.m[id].p;
  if (!CFG.ptr || p.ss !== "ACTIVE" || !p.item) return [];
  const vi = st.c[p.sp].vi;
  const mine = p.item.vs;
  const out = [];
  const write = (label, nv) => {
    const s = clone(st);
    s.c[p.sp].vi = nv;
    out.push([label, s]);
  };
  if (!vi) write(`${id} 上传指针`, { e: p.e, r: mine, s: "act" });
  else if (vi.e === p.e) {
    if (vi.r > mine) {
      const s = clone(st);
      s.m[id].p.item.vs = vi.r;
      out.push([`${id} 接收指针 r${vi.r}`, s]);
    } else if (vi.r < mine) write(`${id} 覆盖较旧指针`, { e: p.e, r: mine, s: "act" });
  } else if (vi.e < p.e) {
    if (F.R5_P1_03) return out; // 旧：读不开 → Unknown → 不许写
    if (F.R1_P1_01 && vi.r >= mine) return out; // 旧：r ≥ 本机就不替换
    write(`${id} 旧纪元指针同 vrev 替换`, { e: p.e, r: mine, s: "act" });
  } else if (F.R1_P1_02) write(`${id} 旧规则：读不开就覆盖`, { e: p.e, r: mine, s: "act" });
  return out;
}

// ---------------------------------------------------------------------------------------------
// 流程：更换恢复码（CHANGE）。规格 §II.4.7
// ---------------------------------------------------------------------------------------------
function change(st, id) {
  const m = st.m[id];
  const p = m.p;
  const out = [];
  if (!p.op && p.ss === "ACTIVE" && CFG.chg?.includes(id) && !st.used["chg" + id]) {
    for (const r of observeAll(st, id, ctxOf(p))) {
      if (r.k !== "auth" || r.fresh !== "CURRENT" || r.vm.next || r.vm.rv < 1) continue;
      const s = clone(st);
      const q = s.m[id].p;
      s.used["chg" + id] = 1;
      acceptVm(q, r.vm); // 登记事务先按接收清单吸收读到的清单（高水位 ≥ 操作的起点）
      const t = r.vm.ehi + 1;
      q.op = {
        kind: "CHANGE",
        cid: "c" + id,
        step: "PREPARED",
        from: r.vm.e,
        t,
        kt: `K${p.sp}.${t}${id}`,
        rk: `RA${p.sp}.${id}`,
        rv0: r.vm.rv,
        rv1: r.vm.rv + 1,
        rpk: "rpk2" + id,
      };
      q.keys = uniq([...q.keys, q.op.kt, q.op.rk]);
      s.m[id].v = { nx: "claim" };
      out.push([`${id} 更换恢复码：登记（t=${t}）`, s]);
    }
  }
  const op = p.op;
  if (!op || op.kind !== "CHANGE") return out;
  const vm = st.c[p.sp].vm;
  const nx = m.v.nx;
  if (nx === "claim") {
    const ok =
      vm && !vm.garbage && vm.e === op.from && vm.ehi === op.t - 1 && vm.rv === op.rv0 && !vm.next;
    out.push(
      ...cas(
        st,
        `${id} 占位 CAS`,
        ok,
        (s) =>
          writeVm(s, p.sp, {
            ...vm,
            ver: vm.ver + 1,
            ehi: op.t,
            next: { cid: op.cid, e: op.t, by: id },
          }),
        setV(id, { nx: "claimAck", ver: ok ? vm.ver + 1 : 0 }),
        setV(id, { nx: "decide" }),
      ),
    );
  }
  if (nx === "claimAck") {
    const s = clone(st);
    const q = s.m[id].p;
    q.op.step = "CLAIMED";
    if (!F.R6_P1_05) q.ver = Math.max(q.ver, m.v.ver); // 确认成功的写入进高水位
    s.m[id].v = { nx: "wrap", lk: m.v.lk };
    out.push([`${id} 占位成功：记 CLAIMED`, s]);
  }
  if (nx === "wrap") {
    const s = clone(st);
    const cc = s.c[p.sp];
    for (const mem of uniq([...vm.mem, id])) {
      const k = `${op.t}/${mem}`;
      if (!cc.vw[k]) cc.vw[k] = { from: id, key: op.kt };
    }
    cc.vr[`${op.t}.${op.rv1}`] ??= { key: op.kt, rpk: op.rpk, mac: op.rk, doc: `d${id}${op.t}` };
    s.m[id].v = { nx: "switch", lk: m.v.lk };
    out.push([`${id} 上传本次封装`, s]);
  }
  if (nx === "switch") {
    const ok = vm && !vm.garbage && vm.next?.cid === op.cid;
    const nvm = ok
      ? {
          ...vm,
          e: op.t,
          key: op.kt,
          ver: vm.ver + 1,
          ehi: op.t,
          next: null,
          rv: op.rv1,
          rpk: op.rpk,
          rk: op.rk,
        }
      : null;
    out.push(
      ...cas(
        st,
        `${id} 切换 CAS`,
        ok,
        (s) => writeVm(s, p.sp, nvm),
        setV(id, { nx: "switchAck", vm: nvm }),
        setV(id, { nx: "decide" }),
      ),
    );
  }
  if (nx === "switchAck") {
    const s = clone(st);
    s.m[id].v = { lk: m.v.lk };
    adopt(s, id, m.v.vm, op.kt);
    s.m[id].p.op = null;
    gc(s.m[id].p);
    out.push([`${id} 切换成功：采用（删操作行）`, s]);
  }
  if (nx === "decide") {
    if (F.R2_P1_01 && op.step !== "PREPARED") {
      if (vm?.next?.cid === op.cid) {
        const s = clone(st);
        s.m[id].v = { nx: "wrap" };
        out.push([`${id} 旧：仍占位，继续`, s]);
      } else out.push([`${id} 旧 R2-P1-01：next 不是本次 → 放弃`, abandon(st, id)]);
      return out;
    }
    for (const r of observeAll(st, id, ctxOf(p))) {
      const d = decideChange(st, id, r);
      if (d) out.push(d);
    }
  }
  return out;
}
function decideChange(st, id, r) {
  const p = st.m[id].p;
  const op = p.op;
  if (r.k !== "auth" || r.fresh === "STALE") return null; // 等待
  const vm = r.vm;
  if (r.fresh === "CURRENT") {
    if (vm.next?.cid === op.cid) {
      const s = clone(st);
      const q = s.m[id].p;
      acceptVm(q, vm);
      q.op.step = "CLAIMED";
      s.m[id].v = { nx: "wrap", lk: st.m[id].v.lk };
      return [`${id} 判定：仍占位 → CLAIMED，继续发布`, s];
    }
    if (!vm.next && vm.ehi === op.t - 1 && vm.rv === op.rv0 && op.step === "PREPARED") {
      const s = clone(st);
      s.m[id].v = { nx: "claim", lk: st.m[id].v.lk };
      return [`${id} 判定：还没占到 → 重做占位`, s];
    }
    return [`${id} 判定：失去占位 → 放弃`, abandon(st, id)];
  }
  // ADVANCED：新鲜度与认证来源分开看
  if (r.src === "OPKEY" && !F.R6_P1_04) {
    if (vm.e !== op.t || vm.rpk !== op.rpk) return null; // 矛盾：等待并标完整性
    const s = clone(st);
    adopt(s, id, vm, op.kt);
    s.m[id].p.op = null;
    gc(s.m[id].p);
    s.m[id].v = { lk: s.m[id].v.lk };
    return [`${id} 判定：本次已提交 → 采用`, s];
  }
  if (!F.R6_P1_04 && op.step === "CLAIMED" && vm.e <= op.t) return null; // 矛盾
  if (F.R3_P1_02 && vm.e === op.t) return null; // 旧：判为不可能
  const s = abandon(st, id);
  const w = s.c[p.sp].vw[`${vm.e}/${id}`];
  if (w) {
    adopt(s, id, vm, w.key);
    gc(s.m[id].p);
  }
  return [`${id} 判定：别人的纪元 → 放弃并采用`, s];
}

// 取消占位（用户，任一成员）
function cancelClaim(st, id) {
  const p = st.m[id].p;
  if (!CFG.cancel?.includes(id) || st.used["cancel" + id] || p.ss !== "ACTIVE" || p.op) return [];
  const out = [];
  for (const r of observeAll(st, id, ctxOf(p))) {
    if (r.k !== "auth" || r.fresh !== "CURRENT" || !r.vm.next || r.vm.next.by === id) continue;
    const real = st.c[p.sp].vm;
    if (real.next?.cid !== r.vm.next.cid) continue;
    const s = clone(st);
    s.used["cancel" + id] = 1;
    writeVm(s, p.sp, { ...real, ver: real.ver + 1, next: null });
    acceptVm(s.m[id].p, s.c[p.sp].vm);
    out.push([`${id} 用户取消占位`, s]);
  }
  return out;
}

// ---------------------------------------------------------------------------------------------
// 流程：首次生成 / 补输入（CREATE / INPUT）。规格 §II.4.8
// ---------------------------------------------------------------------------------------------
function create(st, id) {
  const m = st.m[id];
  const p = m.p;
  const out = [];
  if (!p.op && p.ss === "ACTIVE" && CFG.create?.includes(id) && !st.used["crt" + id]) {
    for (const r of observeAll(st, id, ctxOf(p))) {
      if (r.k !== "auth" || r.fresh !== "CURRENT" || r.vm.next || r.vm.rv !== 0 || r.vm.rk)
        continue;
      const s = clone(st);
      const q = s.m[id].p;
      s.used["crt" + id] = 1;
      acceptVm(q, r.vm);
      q.op = {
        kind: "CREATE",
        cid: "r" + id,
        step: "PREPARED",
        e0: r.vm.e,
        rk: `RA${p.sp}${id}`,
        rpk: "rpk" + id,
      };
      q.keys = uniq([...q.keys, q.op.rk]);
      s.m[id].v = { nx: "cas" };
      out.push([`${id} 生成恢复码：登记`, s]);
    }
  }
  const op = p.op;
  if (!op || op.kind !== "CREATE") return out;
  const vm = st.c[p.sp].vm;
  const nx = m.v.nx;
  const commit = (s, v) => {
    const q = s.m[id].p;
    acceptVm(q, v);
    q.ob = { doc: "d" + id, e: op.e0, rk: op.rk };
    q.op = null;
    s.m[id].v = { lk: s.m[id].v.lk };
  };
  if (nx === "cas") {
    const ok = vm && !vm.garbage && vm.e === op.e0 && vm.rv === 0 && !vm.rk && !vm.next;
    const nvm = ok ? { ...vm, ver: vm.ver + 1, rv: 1, rpk: op.rpk, rk: op.rk } : null;
    out.push(
      ...cas(
        st,
        `${id} 清单 CAS`,
        ok,
        (s) => writeVm(s, p.sp, nvm),
        setV(id, { nx: "casAck", vm: nvm }),
        setV(id, { nx: "decide" }),
      ),
    );
  }
  if (nx === "casAck") {
    const s = clone(st);
    commit(s, m.v.vm);
    out.push([`${id} 清单写成：同一事务吸收清单、删操作行、放行 v/r`, s]);
  }
  if (nx === "decide") {
    for (const r of observeAll(st, id, ctxOf(p))) {
      if (r.k !== "auth" || r.fresh === "STALE") continue;
      const v = r.vm;
      if (r.fresh === "ADVANCED") {
        const s = abandon(st, id);
        const w = s.c[p.sp].vw[`${v.e}/${id}`];
        if (w) adopt(s, id, v, w.key);
        out.push([`${id} 判定：之后换过纪元 → 放弃并采用`, s]);
        continue;
      }
      if (F.R2_P1_02) {
        if (v.rv === 0 && !v.rk && !v.next) {
          const s = clone(st);
          s.m[id].v = { nx: "cas" };
          out.push([`${id} 旧：重做`, s]);
        } else out.push([`${id} 旧 R2-P1-02：没有本次 next → 放弃`, abandon(st, id)]);
        continue;
      }
      if (v.rk === op.rk && v.rpk === op.rpk) {
        const s = clone(st);
        commit(s, v);
        out.push([`${id} 判定：本次已提交`, s]);
      } else if (v.rv === 0 && !v.rk && !v.next) {
        const s = clone(st);
        s.m[id].v = { nx: "cas" };
        out.push([`${id} 判定：还没提交 → 重做`, s]);
      } else if (v.rv === 0 && !v.rk && v.next)
        continue; // 有换纪元占位：等待
      else out.push([`${id} 判定：别人先生成 → 放弃`, abandon(st, id)]);
    }
  }
  return out;
}
// 上传本次恢复封装（发件表里的一条）
function vrUpload(st, id) {
  const p = st.m[id].p;
  if (!p.ob || p.ss !== "ACTIVE") return [];
  const key = `${p.ob.e}.1`;
  const cur = st.c[p.sp].vr[key];
  const s = clone(st);
  const q = s.m[id].p;
  if (!cur || cur.doc === p.ob.doc) {
    s.c[p.sp].vr[key] = { key: p.vk, rpk: p.rpk, mac: p.ob.rk, doc: p.ob.doc };
    q.checked = { sp: p.sp, e: p.ob.e, rv: 1, doc: p.ob.doc };
    s.g.dec[id] = uniq([...(s.g.dec[id] || []), p.ob.doc]);
    q.ob = null;
    return [[`${id} 上传恢复封装`, s]];
  }
  if (F.R3_P1_01) return []; // 旧：解不开，停住
  if (cur.mac === p.rk) {
    q.ob = null;
    return [[`${id} 恢复封装冲突：MAC 通过 → 已有一份（不算已核对）`, s]];
  }
  return [];
}
function backfill(st, id) {
  const p = st.m[id].p;
  if (!CFG.backfill?.includes(id) || st.used["bf" + id] || p.ss !== "ACTIVE" || !p.rk || p.rv < 1)
    return [];
  const key = `${p.e}.${p.rv}`;
  if (st.c[p.sp].vr[key]) return [];
  const s = clone(st);
  s.used["bf" + id] = 1;
  s.c[p.sp].vr[key] = { key: p.vk, rpk: p.rpk, mac: p.rk, doc: "bf" + id };
  return [[`${id} 后台补写恢复封装`, s]];
}

// ---------------------------------------------------------------------------------------------
// 流程：重新打开同步（OFF + 停用引用）。规格 §II.4.9
// ---------------------------------------------------------------------------------------------
function reopen(st, id) {
  const p = st.m[id].p;
  if (!CFG.reopen?.includes(id) || p.ss !== "OFF" || !p.parked) return [];
  const out = [];
  for (const r of observeAll(st, id, ctxOf(p))) {
    const s = clone(st);
    const q = s.m[id].p;
    const clearRef = (label) => {
      q.parked = null;
      gc(q);
      out.push([label, s]);
    };
    if (r.k !== "auth") {
      if (F.R4_P1_01 && r.k === "unknown") clearRef(`${id} 旧 R4-P1-01：认证不过 → 清停用引用`);
      continue;
    }
    if (r.fresh === "STALE") continue;
    const inMem = r.vm.mem.includes(id);
    if (!inMem) {
      if (F.R5_P1_01) clearRef(`${id} 旧 R5-P1-01：清单不含本机 → 清停用引用`);
      continue; // 新：等待并标完整性
    }
    const pk = q.parked;
    q.parked = null;
    q.ss = "ACTIVE";
    q.sp = pk.sp;
    q.e = pk.e;
    q.ver = pk.ver;
    q.vk = pk.vk;
    q.dev = pk.dev;
    if (r.fresh === "CURRENT") acceptVm(q, r.vm);
    else adopt(s, id, r.vm, s.c[pk.sp].vw[`${r.vm.e}/${id}`].key);
    gc(q);
    out.push([`${id} 重新打开同步（${r.fresh}）`, s]);
  }
  return out;
}

// ---------------------------------------------------------------------------------------------
// 加入：SAS / 恢复码 / 建锚（含换空间发起方）/ 交接（换空间保留方，方案 B）。规格 §II.4.2～4.6
// ---------------------------------------------------------------------------------------------
function complete(s, id, vm, key) {
  const q = s.m[id].p;
  const j = q.join;
  const fromSp = q.syncSp;
  q.ss = "ACTIVE";
  q.sp = j.sp;
  q.e = -1;
  acceptVm(q, vm);
  q.vk = key;
  q.keys = uniq([...q.keys, key]);
  if (j.via === "RECOVERY") {
    const doc = F.R6_P2_03 ? s.c[j.sp].vr[`${j.e}.${j.rv}`]?.doc : j.rdoc;
    q.checked = { sp: j.sp, e: j.e, rv: j.rv, doc };
  }
  if (q.rekey) {
    if (q.rekey.role === "I") q.item = { vs: q.rekey.bv, own: null };
    else {
      const base = s.c[j.sp].vi?.r ?? -1;
      const own = q.item.own;
      const res = own != null && own > base ? own : base;
      q.item = { vs: res, own: res === own ? own : null, up: res === own };
    }
    q.rekey = null;
    q.syncSp = j.sp;
  } else if (fromSp && fromSp !== j.sp && !F.R6_P1_06) {
    q.item = q.item ? { vs: null, own: null, detached: true } : null; // 跨空间加入：本机同步状态全部脱离
    q.syncSp = j.sp;
  } else q.syncSp = j.sp;
  q.join = null;
  if (vm.e > j.e) q.lkPend = true;
  gc(q);
  s.m[id].v = {};
}
function joinDecide(st, id) {
  const m = st.m[id];
  const p = m.p;
  if (p.ss !== "JOINING" || m.v.nx !== "jdecide") return [];
  const j = p.join;
  const out = [];
  for (const r of observeAll(st, id, ctxOf(p))) {
    if (r.k === "absent") {
      if (j.via === "ANCHOR") {
        const s = clone(st);
        s.m[id].v = { nx: "anchorCas" };
        out.push([`${id} 判定：Absent → 重传建锚`, s]);
      }
      continue;
    }
    if (r.k !== "auth" || r.fresh === "STALE") continue;
    const vm = r.vm;
    if (j.via === "ANCHOR" && F.R4_P1_02 && vm.ver !== 1) continue; // 旧：要求等于初始清单
    if (!vm.mem.includes(id)) {
      if (j.via === "RECOVERY" && r.fresh === "CURRENT" && !vm.next) {
        const s = clone(st);
        s.m[id].v = { nx: "recMerge" };
        out.push([`${id} 判定：还不是成员 → 重做合并`, s]);
      }
      continue;
    }
    const s = clone(st);
    const key = r.src === "WRAP" ? s.c[j.sp].vw[`${vm.e}/${id}`].key : j.k;
    complete(s, id, vm, key);
    out.push([`${id} 加入完成（${r.fresh}/${r.src}）`, s]);
  }
  return out;
}
function joinFlows(st, id) {
  const m = st.m[id];
  const p = m.p;
  const out = [];
  const sp = CFG.joinSp;
  if (!sp) return out;
  // 换空间：冻结（发起方）与切面（保留方）
  if (CFG.initiator === id && p.ss === "ACTIVE" && !st.used.freeze) {
    const s = clone(st);
    const q = s.m[id].p;
    s.used.freeze = 1;
    q.ss = "REKEYING";
    q.rekey = { role: "I", nw: sp, bv: q.item.vs };
    q.op = null;
    s.m[id].v = { nx: "anchorPrep" };
    out.push([`${id} 撤销：冻结 BV`, s]);
  }
  if (
    CFG.retainers?.includes(id) &&
    p.ss === "ACTIVE" &&
    p.sp !== sp &&
    st.used.freeze &&
    !st.used["cut" + id]
  ) {
    const s = clone(st);
    const q = s.m[id].p;
    s.used["cut" + id] = 1;
    q.ss = "REKEYING";
    q.rekey = { role: "T", nw: sp };
    s.m[id].v = {};
    out.push([`${id} 保留方切面`, s]);
  }
  // 旧 R6-P1-06：保留方 rekey 重置 → OFF，保留旧 vault_sync
  if (F.R6_P1_06 && p.ss === "REKEYING" && p.rekey?.role === "T" && !st.used["rr" + id]) {
    const s = clone(st);
    const q = s.m[id].p;
    s.used["rr" + id] = 1;
    q.ss = "OFF";
    q.rekey = null;
    out.push([`${id} 旧 R6-P1-06：rekey 重置，保留旧 vault_sync`, s]);
  }
  // 建锚（发起方）
  if (m.v.nx === "anchorPrep" && p.ss === "REKEYING") {
    const s = clone(st);
    const q = s.m[id].p;
    const k = `K${sp}.0`;
    q.ss = "JOINING";
    q.join = { via: "ANCHOR", sp, e: 0, ver: 0, k, T: [] };
    q.keys = uniq([...q.keys, k]);
    s.m[id].v = { nx: "anchorCas" };
    out.push([`${id} 建锚：登记 VK'0`, s]);
  }
  if (m.v.nx === "anchorCas" && p.ss === "JOINING") {
    const j = p.join;
    const ok = !st.c[sp].vm;
    const nvm = {
      e: 0,
      key: j.k,
      ver: 1,
      ehi: 0,
      mem: uniq([id, ...j.T]),
      next: null,
      rv: CFG.keepRv ? 1 : 0,
      rpk: CFG.keepRv ? "rpkA" : null,
      rk: null,
    };
    out.push(
      ...cas(
        st,
        `${id} 建锚 CAS 0`,
        ok,
        (s) => {
          for (const t of j.T) s.c[sp].vw[`0/${t}`] ??= { from: id, key: j.k };
          writeVm(s, sp, nvm);
          s.c[sp].vi = { e: 0, r: p.rekey.bv, s: "act" };
        },
        setV(id, { nx: "anchorAck", vm: nvm }),
        setV(id, { nx: "jdecide" }),
      ),
    );
  }
  if (m.v.nx === "anchorAck") {
    const s = clone(st);
    complete(s, id, m.v.vm, p.join.k);
    out.push([`${id} 建锚成功 → ACTIVE`, s]);
  }
  // 保留方上传自有写入
  if (p.ss === "ACTIVE" && p.item?.up) {
    const s = clone(st);
    const vi = s.c[p.sp].vi;
    if (!vi || vi.r < p.item.own) s.c[p.sp].vi = { e: p.e, r: p.item.own, s: "act" };
    s.m[id].p.item.up = false;
    out.push([`${id} 上传自有写入`, s]);
  }
  // SAS：申请、批准、收到封装后用户确认
  if (
    CFG.sas?.includes(id) &&
    (p.ss === "OFF" || (p.ss === "REKEYING" && p.rekey?.role === "T")) &&
    !st.c[sp].vj[id]
  ) {
    const s = clone(st);
    s.c[sp].vj[id] = 1;
    out.push([`${id} 写加入申请`, s]);
  }
  if (CFG.approver === id && p.ss === "ACTIVE" && p.sp === sp && !p.op) {
    for (const a of Object.keys(st.c[sp].vj)) {
      const vm = st.c[sp].vm;
      if (st.used["ap" + a] || vm.next || vm.garbage || vm.key !== p.vk) continue;
      const s = clone(st);
      s.used["ap" + a] = 1;
      s.c[sp].vw[`${vm.e}/${a}`] ??= { from: id, key: p.vk };
      writeVm(s, sp, { ...vm, ver: vm.ver + 1, mem: uniq([...vm.mem, a]) });
      acceptVm(s.m[id].p, s.c[sp].vm);
      out.push([`${id} 核对一致，批准 ${a}`, s]);
    }
  }
  if (p.ss === "OFF" || (p.ss === "REKEYING" && p.rekey?.role === "T")) {
    for (const [k, w] of Object.entries(st.c[sp].vw)) {
      const [e, to] = k.split("/");
      if (to !== id) continue;
      const sas = CFG.sas?.includes(id) && st.c[sp].vj[id] && w.from === CFG.approver; // 用户只对诚实批准方点「一致」
      const roster = F.R6_P1_02 && CFG.retainers?.includes(id) && p.dev.includes(w.from); // 旧：名册自动接受
      if (!(sas || roster)) continue;
      const s = clone(st);
      const q = s.m[id].p;
      q.ss = "JOINING";
      q.join = { via: sas ? "SAS" : "ROSTER", sp, e: +e, ver: 0, k: w.key, T: [w.from] };
      q.keys = uniq([...q.keys, w.key]);
      s.m[id].v = { nx: "jdecide" };
      out.push([`${id} 收到 ${w.from} 的封装，登记（${q.join.via}）`, s]);
    }
  }
  // 恢复码加入
  if (CFG.recover === id && p.ss === "OFF" && !p.parked && !st.used["rec" + id]) {
    const vm = st.c[sp].vm;
    const d = vm && st.c[sp].vr[`${vm.e}.${vm.rv}`];
    if (
      d &&
      d.mac === CFG.code.rk &&
      d.rpk === CFG.code.rpk &&
      vm.key === d.key &&
      vm.rpk === CFG.code.rpk &&
      !vm.next
    ) {
      const s = clone(st);
      const q = s.m[id].p;
      s.used["rec" + id] = 1;
      q.ss = "JOINING";
      q.join = {
        via: "RECOVERY",
        sp,
        e: vm.e,
        ver: vm.ver,
        k: d.key,
        T: vm.mem,
        rv: vm.rv,
        rdoc: d.doc,
      };
      q.keys = uniq([...q.keys, d.key, vm.rk]);
      s.g.dec[id] = uniq([...(s.g.dec[id] || []), d.doc]);
      s.m[id].v = { nx: "recMerge" };
      out.push([`${id} 用恢复码选定 VK，登记（含受信成员与核对证据）`, s]);
    }
  }
  if (m.v.nx === "recMerge" && p.ss === "JOINING") {
    const vm = st.c[sp].vm;
    const ok = vm && !vm.garbage && vm.e === p.join.e && !vm.next;
    out.push(
      ...cas(
        st,
        `${id} 合并清单加入自己`,
        ok,
        (s) => writeVm(s, sp, { ...vm, ver: vm.ver + 1, mem: uniq([...vm.mem, id]) }),
        setV(id, { nx: "jdecide" }),
        setV(id, { nx: "jdecide" }),
      ),
    );
  }
  // 修复恢复封装（用户，持恢复码，写一份新的）
  if (CFG.repair === id && p.ss === "ACTIVE" && !st.used.repair) {
    const k = `${p.e}.${p.rv}`;
    if (st.c[p.sp].vr[k]) {
      const s = clone(st);
      s.used.repair = 1;
      s.c[p.sp].vr[k] = { ...s.c[p.sp].vr[k], doc: "rep" + id };
      s.g.dec[id] = uniq([...(s.g.dec[id] || []), "rep" + id]);
      out.push([`${id} 修复恢复封装（新写一份）`, s]);
    }
  }
  out.push(...joinDecide(st, id));
  return out;
}

// 攻击者：被撤销的 R 拿到新配对码，往新空间写自己的封装与清单
function attacker(st) {
  if (!CFG.attack) return [];
  const sp = CFG.joinSp;
  const out = [];
  if (!st.used.rw && st.used.freeze) {
    const s = clone(st);
    s.used.rw = 1;
    for (const t of CFG.retainers) s.c[sp].vw[`0/${t}`] ??= { from: "R", key: "KR" };
    out.push(["R 写给保留方的封装", s]);
  }
  if (!st.used.rm && !st.c[sp].vm && st.used.freeze) {
    const s = clone(st);
    s.used.rm = 1;
    writeVm(s, sp, {
      e: 0,
      key: "KR",
      ver: 1,
      ehi: 0,
      mem: uniq(["R", ...CFG.retainers]),
      next: null,
      rv: 0,
      rpk: null,
      rk: null,
    });
    s.c[sp].vi = { e: 0, r: 99, s: "act" };
    out.push(["R 抢先建新空间清单", s]);
  }
  return out;
}

// 墓碑清理（§6.13）
function purge(st, id) {
  const p = st.m[id].p;
  if (!p.purge) return [];
  const vi = st.c[p.sp].vi;
  const s = clone(st);
  s.m[id].p.purge = null;
  const same = vi && vi.r === p.purge.r && vi.s === "del";
  if (same || F.R1_P1_08) {
    if (vi && vi.r > p.purge.r) s.g.v.push(`INV-3 ${id} 清理墓碑删掉了较新的 r${vi.r}`);
    s.c[p.sp].vi = null;
    return [[`${id} 墓碑清理：删云端`, s]];
  }
  return [[`${id} 墓碑清理：云端已不是同一份 → 停止`, s]];
}
function restore(st, id) {
  if (CFG.restore !== id || st.used.restore) return [];
  const s = clone(st);
  s.used.restore = 1;
  const p = s.m[id].p;
  s.c[p.sp].vi = { e: p.e, r: 6, s: "act" };
  p.item.vs = 6;
  return [[`${id} 恢复已删除条目（r6）`, s]];
}

// ---------------------------------------------------------------------------------------------
// 不变量
// ---------------------------------------------------------------------------------------------
const HONEST = (s) => Object.keys(s.m);
function verified(p) {
  const c = p.checked;
  if (!c) return false;
  if (F.R5_P2_01) return c.rv === p.rv;
  return c.sp === p.sp && c.e === p.e && c.rv === p.rv;
}
function invState(s) {
  const v = [...s.g.v];
  for (const id of HONEST(s)) {
    const p = s.m[id].p;
    for (const k of refs(p, true))
      if (!p.keys.includes(k)) v.push(`INV-1 ${id} 引用的钥匙 ${k} 不在 keyring`);
    const need = s.g.need[id];
    if (need && !s.g.reset[id]) {
      const vm = s.c[need.sp].vm;
      if (
        vm &&
        !vm.garbage &&
        vm.key === need.key &&
        vm.mem.includes(id) &&
        !p.keys.includes(need.key)
      )
        v.push(`INV-1 ${id} 删掉了云端仍需要的 ${need.key}`);
    }
    const kk = [p.ss === "ACTIVE" && p.sp === CFG.joinSp ? p.vk : null, p.join?.k];
    for (const k of kk)
      if (k && s.R.known.includes(k)) v.push(`INV-2 ${id} 在新空间用了攻击者知道的 ${k}`);
    if (
      p.ss === "ACTIVE" &&
      p.sp === CFG.joinSp &&
      CFG.boundary &&
      p.item?.vs != null &&
      !CFG.boundary.includes(p.item.vs)
    )
      v.push(`INV-7 ${id} 在新空间接受了边界外的 r${p.item.vs}`);
    if (CFG.anchorAlone && id === CFG.initiator && p.ss === "JOINING") {
      const vm = s.c[p.join.sp].vm;
      if (vm && vm.key === p.join.k && vm.ver !== 1)
        v.push(`INV-3 发起方 ${id} 建锚完成前新空间清单已被推进（ver ${vm.ver}）`);
    }
    if (p.checked && !(s.g.dec[id] || []).includes(p.checked.doc))
      v.push(`INV-8 ${id} 核对证据指向没解开过的 ${p.checked.doc}`);
    if (verified(p) && p.ss === "ACTIVE" && (p.checked.sp !== p.sp || p.checked.e !== p.e))
      v.push(
        `INV-8 ${id} 显示已核对，但核对证据属于 (${p.checked.sp}, ${p.checked.e})，不是在用的 (${p.sp}, ${p.e})`,
      );
  }
  return v;
}
function hwOf(p) {
  if (p.ss === "ACTIVE" || p.ss === "REKEYING") return { sp: p.sp, e: p.e, ver: p.ver };
  if (p.ss === "JOINING") return { sp: p.join.sp + "/j", e: p.join.e, ver: p.join.ver };
  if (p.parked) return { sp: p.parked.sp + "/p", e: p.parked.e, ver: p.parked.ver };
  return null;
}
function invStep(a, b, label) {
  const v = [];
  for (const id of HONEST(a)) {
    const x = a.m[id].p;
    const y = b.m[id].p;
    const hx = hwOf(x);
    const hy = hwOf(y);
    if (hx && hy && hx.sp === hy.sp && (hy.e < hx.e || (hy.e === hx.e && hy.ver < hx.ver)))
      v.push(`INV-4 ${id} 高水位倒退 (${hx.e},${hx.ver}) → (${hy.e},${hy.ver})：${label}`);
    if (
      x.op &&
      y.op &&
      x.op.cid === y.op.cid &&
      x.op.step === "CLAIMED" &&
      y.op.step === "PREPARED"
    )
      v.push(`INV-3 ${id} 步骤倒退`);
    if (x.sp === CFG.joinSp && x.ss === "ACTIVE" && y.sp !== CFG.joinSp && !b.g.reset[id])
      v.push(`INV-3 ${id} 回到旧空间`);
  }
  for (const sp of Object.keys(a.c)) {
    const x = a.c[sp].vi;
    const y = b.c[sp].vi;
    if (x && y && y.e < x.e) v.push(`INV-3 空间 ${sp} 的指针纪元倒退 ${x.e} → ${y.e}：${label}`);
  }
  return v;
}
// 用户出口：每种等待态都有一个本机动作能离开（§II.3「用户出口」）
function exits(p) {
  if (p.op) return ["reset recovery_op"];
  if (p.ss === "JOINING") return ["reset join"];
  if (p.ss === "REKEYING") return ["加入新空间", "关闭同步"];
  if (p.ss === "OFF" && p.parked) return ["reset reopen"];
  return [];
}
function settled(p) {
  return (p.ss === "ACTIVE" && !p.op && !p.ob && !p.lkPend) || (p.ss === "OFF" && !p.parked);
}

// ---------------------------------------------------------------------------------------------
// 穷举
// ---------------------------------------------------------------------------------------------
function successors(st) {
  const out = [];
  for (const id of HONEST(st)) {
    const m = st.m[id];
    out.push(
      ...recv(st, id),
      ...lkRotate(st, id),
      ...ptr(st, id),
      ...change(st, id),
      ...cancelClaim(st, id),
      ...create(st, id),
      ...vrUpload(st, id),
      ...backfill(st, id),
      ...reopen(st, id),
      ...joinFlows(st, id),
      ...purge(st, id),
      ...restore(st, id),
    );
    if (st.b.crash > 0 && (m.v.nx || m.v.lk)) {
      const s = clone(st);
      s.b.crash--;
      s.m[id].v = startup(s.m[id].p);
      gc(s.m[id].p);
      out.push([`${id} 崩溃并重启`, s]);
    }
  }
  out.push(...attacker(st));
  return out;
}
function run(sc, flags = {}) {
  F = flags;
  CFG = sc.cfg;
  const init = sc.init();
  if (DEEP)
    for (const k of ["crash", "lost"])
      if (init.b[k] > 0 || sc.cfg.chg || sc.cfg.create) init.b[k] += 1;
  init.g = { v: [], dec: init.g?.dec || {}, need: init.g?.need || {}, reset: {} };
  init.used = {};
  init.R ??= { known: [] };
  const seen = new Map([[sk(init), null]]);
  const queue = [init];
  let n = 0;
  const viol = [];
  const trace = (k) => {
    const path = [];
    while (seen.get(k)) {
      const [pk, label] = seen.get(k);
      path.unshift(label);
      k = pk;
    }
    return path;
  };
  for (const s0 of [init]) for (const x of invState(s0)) viol.push({ x, path: [] });
  while (queue.length && viol.length === 0) {
    const st = queue.shift();
    const key = sk(st);
    n++;
    if (n > 3000000) throw new Error(`${sc.name}: 状态过多`);
    const succ = successors(st).filter(([, s]) => sk(s) !== key);
    if (succ.length === 0) {
      if (!sc.cfg.attack && !sc.goal(st))
        viol.push({ x: `INV-5 终止状态没达到目标：${sc.goalText}`, path: trace(key), st });
      for (const id of HONEST(st))
        if (!settled(st.m[id].p) && exits(st.m[id].p).length === 0)
          viol.push({ x: `INV-6 ${id} 停在没有出口的等待态`, path: trace(key) });
    }
    for (const [label, s] of succ) {
      const k = sk(s);
      const v = [...invStep(st, s, label), ...invState(s)];
      if (!seen.has(k)) {
        seen.set(k, [key, label]);
        queue.push(s);
      }
      if (v.length) {
        for (const x of v) viol.push({ x, path: trace(k) });
        break;
      }
    }
  }
  return { n, viol };
}

// ---------------------------------------------------------------------------------------------
// 场景
// ---------------------------------------------------------------------------------------------
const mk = (o) => ({
  ss: "ACTIVE",
  sp: "S1",
  e: 0,
  ver: 2,
  vk: "KS1.0",
  rk: "RA1",
  rpk: "rpkA",
  rv: 1,
  dev: ["A", "B"],
  keys: ["KS1.0", "RA1"],
  op: null,
  join: null,
  rekey: null,
  parked: null,
  item: { vs: 5, own: null },
  checked: null,
  lkE: 0,
  lkPend: false,
  ob: null,
  syncSp: "S1",
  purge: null,
  ...o,
});
const space = (o) => ({ vm: null, hist: [], vw: {}, vr: {}, vi: null, vj: {}, ...o });
const vm0 = (o) => ({
  e: 0,
  key: "KS1.0",
  ver: 2,
  ehi: 0,
  mem: ["A", "B"],
  next: null,
  rv: 1,
  rpk: "rpkA",
  rk: "RA1",
  ...o,
});
const machine = (p) => ({ p, v: {} });
const allActiveAt = (s, ids) => {
  const vm = s.c.S1.vm;
  return (
    ids.every((id) => {
      const p = s.m[id].p;
      return (
        p.ss === "ACTIVE" &&
        !p.op &&
        p.e === vm.e &&
        p.vk === vm.key &&
        p.lkE === p.e &&
        !p.lkPend &&
        !s.m[id].v.lk
      );
    }) && !vm.next
  );
};
const SC = [
  {
    name: "CHG1",
    text: "A 更换恢复码；B 接收、可取消占位；指针补发与 LK 轮换；含崩溃与响应丢失",
    cfg: { chg: ["A"], recv: ["B"], cancel: ["B"], ptr: true },
    init: () => ({
      c: { S1: space({ vm: vm0(), vi: { e: 0, r: 5, s: "act" } }) },
      m: { A: machine(mk({})), B: machine(mk({})) },
      b: { crash: 1, lost: 1 },
    }),
    goal: (s) => allActiveAt(s, ["A", "B"]) && s.c.S1.vi.e === s.c.S1.vm.e,
    goalText: "A、B 在同一纪元、无操作行、LK 已轮换、指针在当前纪元",
  },
  {
    name: "CHG1R",
    text: "同 CHG1，读可返回任意历史版本（中继回放）",
    cfg: { chg: ["A"], recv: ["B"], cancel: ["B"], replay: true },
    init: () => ({
      c: { S1: space({ vm: vm0() }) },
      m: { A: machine(mk({})), B: machine(mk({})) },
      b: { crash: 1, lost: 1 },
    }),
    goal: (s) => allActiveAt(s, ["A", "B"]),
    goalText: "A、B 在同一纪元、无操作行",
  },
  {
    name: "CHG2",
    text: "A、B 同时更换恢复码（同一个 t）；含崩溃与响应丢失",
    cfg: { chg: ["A", "B"], recv: ["A", "B"] },
    init: () => ({
      c: { S1: space({ vm: vm0() }) },
      m: { A: machine(mk({})), B: machine(mk({})) },
      b: { crash: 1, lost: 1 },
    }),
    goal: (s) => allActiveAt(s, ["A", "B"]) && s.c.S1.vm.e >= 1,
    goalText: "至少一次更换生效，两台都在同一纪元",
  },
  {
    name: "CRT",
    text: "A、B 同时首次生成恢复码；B 也可后台补写；含崩溃与响应丢失",
    cfg: { create: ["A", "B"], recv: ["A", "B"], backfill: ["A", "B"] },
    init: () => ({
      c: { S1: space({ vm: vm0({ rv: 0, rpk: null, rk: null }) }) },
      m: {
        A: machine(mk({ rv: 0, rpk: null, rk: null, keys: ["KS1.0"] })),
        B: machine(mk({ rv: 0, rpk: null, rk: null, keys: ["KS1.0"] })),
      },
      b: { crash: 1, lost: 1 },
    }),
    goal: (s) =>
      ["A", "B"].every((id) => {
        const p = s.m[id].p;
        return p.ss === "ACTIVE" && !p.op && !p.ob && p.rk === s.c.S1.vm.rk;
      }) &&
      !!s.c.S1.vm.rk &&
      !!s.c.S1.vr["0.1"],
    goalText: "清单有恢复认证钥，云端有恢复封装，两台无操作行与待传封装",
  },
  {
    name: "REOPEN",
    text: "B 关闭过同步（停用引用 ver 2）；读可回放加入前的清单、可读失败",
    cfg: { reopen: ["B"], replay: true, fault: true },
    init: () => ({
      c: { S1: space({ vm: vm0(), hist: [vm0({ ver: 1, mem: ["A"] })] }) },
      m: {
        B: machine(
          mk({
            ss: "OFF",
            vk: null,
            rk: null,
            parked: { sp: "S1", e: 0, ver: 2, vk: "KS1.0", rk: "RA1", dev: ["A", "B"] },
          }),
        ),
      },
      b: { crash: 0, lost: 0 },
      g: { need: { B: { sp: "S1", key: "KS1.0" } } },
    }),
    goal: (s) => s.m.B.p.ss === "ACTIVE",
    goalText: "B 重新打开",
  },
  {
    name: "SASJ",
    text: "J 经核对码加入（A 批准）；A 同时更换恢复码；含崩溃与响应丢失",
    cfg: { joinSp: "S1", sas: ["J"], approver: "A", chg: ["A"], recv: ["A", "J"] },
    init: () => ({
      c: { S1: space({ vm: vm0({ mem: ["A"] }) }) },
      m: {
        A: machine(mk({ dev: ["A"] })),
        J: machine(
          mk({
            ss: "OFF",
            sp: null,
            vk: null,
            rk: null,
            rpk: null,
            rv: 0,
            dev: [],
            keys: [],
            item: null,
            syncSp: null,
          }),
        ),
      },
      b: { crash: 1, lost: 1 },
    }),
    goal: (s) => {
      const vm = s.c.S1.vm;
      return (
        ["A", "J"].every(
          (id) => s.m[id].p.ss === "ACTIVE" && !s.m[id].p.op && s.m[id].p.vk === vm.key,
        ) && !vm.next
      );
    },
    goalText: "J 进入 ACTIVE，与 A 用同一把 VK",
  },
  {
    name: "RECJ",
    text: "N 用恢复码加入；A 同时更换恢复码；B 修复恢复封装；含崩溃与响应丢失",
    cfg: {
      joinSp: "S1",
      recover: "N",
      code: { rk: "RA1", rpk: "rpkA" },
      chg: ["A"],
      recv: ["B", "N"],
      repair: "B",
    },
    init: () => ({
      c: {
        S1: space({
          vm: vm0(),
          vr: { 0.1: { key: "KS1.0", rpk: "rpkA", mac: "RA1", doc: "dA0" } },
        }),
      },
      m: {
        A: machine(mk({})),
        B: machine(mk({})),
        N: machine(
          mk({
            ss: "OFF",
            sp: null,
            vk: null,
            rk: null,
            rpk: null,
            rv: 0,
            dev: [],
            keys: [],
            item: null,
            syncSp: null,
          }),
        ),
      },
      b: { crash: 1, lost: 1 },
    }),
    goal: (s) => {
      const vm = s.c.S1.vm;
      const n = s.m.N.p;
      const ok =
        ["A", "N"].every(
          (id) => s.m[id].p.ss === "ACTIVE" && !s.m[id].p.op && s.m[id].p.vk === vm.key,
        ) && !vm.next;
      const superseded =
        (n.ss === "JOINING" || n.ss === "OFF") &&
        !vm.mem.includes("N") &&
        vm.rpk !== "rpkA" &&
        !s.m.A.p.op; // 恢复码已被并发更换：没开始的得到 NOT_FOUND；已登记的等用户换新码（出口：reset join）
      return ok || superseded;
    },
    goalText: "N 进入 ACTIVE 并与 A 同钥；或恢复码已被并发更换、N 停在有出口的等待",
  },
  {
    name: "RKC",
    text: "撤销换空间：A 发起（BV r10）；B 切面后经核对码重新加入新空间并重建（自有 r20、他人 r30）；含崩溃与响应丢失",
    cfg: {
      joinSp: "S2",
      initiator: "A",
      retainers: ["B"],
      sas: ["B"],
      approver: "A",
      boundary: [10, 20],
      keepRv: true,
      anchorAlone: true,
      recv: ["A", "B"],
    },
    init: () => ({
      c: { S1: space({ vm: vm0({ mem: ["A", "B", "R"] }) }), S2: space({}) },
      m: {
        A: machine(
          mk({
            dev: ["A", "B", "R"],
            item: { vs: 10, own: null },
            checked: { sp: "S1", e: 0, rv: 1, doc: "dA0" },
          }),
        ),
        B: machine(mk({ dev: ["A", "B", "R"], item: { vs: 30, own: 20 } })),
      },
      b: { crash: 1, lost: 1 },
      g: { dec: { A: ["dA0"] } },
    }),
    goal: (s) => {
      const vm = s.c.S2.vm;
      return (
        !!vm &&
        ["A", "B"].every(
          (id) => s.m[id].p.ss === "ACTIVE" && s.m[id].p.sp === "S2" && s.m[id].p.vk === vm.key,
        ) &&
        s.m.B.p.item.vs === 20 &&
        s.c.S2.vi.r === 20
      );
    },
    goalText: "A、B 都在新空间、同一把 VK；B 的条目是自有 r20，云端也是 r20",
  },
  {
    name: "RKX",
    text: "撤销换空间，被撤销的 R 拿到新配对码，往新空间写给保留方的封装、抢建清单；含崩溃",
    cfg: {
      joinSp: "S2",
      initiator: "A",
      retainers: ["B"],
      sas: ["B"],
      approver: "A",
      attack: true,
    },
    init: () => ({
      c: { S1: space({ vm: vm0({ mem: ["A", "B", "R"] }) }), S2: space({}) },
      m: { A: machine(mk({ dev: ["A", "B", "R"] })), B: machine(mk({ dev: ["A", "B", "R"] })) },
      b: { crash: 1, lost: 0 },
      R: { known: ["KR"] },
    }),
    goal: () => true,
    goalText: "（攻击场景只查安全不变量与出口）",
  },
  {
    name: "TOMB",
    text: "B 清理旧墓碑 r5；A 同时把条目恢复成 r6",
    cfg: { restore: "A" },
    init: () => ({
      c: { S1: space({ vm: vm0(), vi: { e: 0, r: 5, s: "del" } }) },
      m: { A: machine(mk({})), B: machine(mk({ purge: { r: 5 } })) },
      b: { crash: 0, lost: 0 },
    }),
    goal: (s) => s.c.S1.vi?.r === 6,
    goalText: "云端是 r6",
  },
];

// ---------------------------------------------------------------------------------------------
// 单步用例：不涉及并发的反例（第 I 部分的 R1-P1-04 也在这里）
// ---------------------------------------------------------------------------------------------
const DET = [
  [
    "R1_P1_03",
    "首次收到墓碑、本机无行：只写 vault_sync，回放防线保留",
    (old) => {
      const items = {},
        sync = {};
      const recvTomb = (r) => {
        if (old) {
          if (!items.x) return;
        }
        sync.x = r;
      };
      recvTomb(5);
      const replay = (r) => !(sync.x != null && r <= sync.x);
      return replay(4) ? "INV-3 首次墓碑没记高水位，旧版本被重放接受" : null;
    },
  ],
  [
    "R1_P1_04",
    "keyring 里多一把未激活的 LK：在用的按 lk_active 选",
    (old) => {
      const keyring = [1, 2],
        lkActive = 1,
        rows = [1, 1];
      const use = old ? Math.max(...keyring) : lkActive;
      return rows.every((v) => v === use) ? null : "INV-1 选中的 LK 解不开库里的行";
    },
  ],
  [
    "R2_P1_04",
    "用恢复码打开备份后 keyring 只有 LK：OFF 只检查 LK",
    (old) => {
      const keyring = { lk: [1] },
        meta = old ? { ss: "OFF", vk: "K" } : { ss: "OFF", vk: null };
      const need = old ? [meta.vk] : [];
      return need.every((k) => keyring[k]) ? null : "INV-5 恢复后启动检查失败";
    },
  ],
  [
    "R3_P1_04",
    "OFF 时恢复已删条目的历史：新 ID 的 LOCAL 条目，不碰墓碑",
    (old) => {
      const sync = { x: "deleted" },
        items = {};
      if (old) items.x = "DETACHED";
      else items.y = "LOCAL";
      return sync.x === "deleted" && items.x ? "INV-3 I3 被破坏（墓碑与值行并存）" : null;
    },
  ],
  [
    "R6_P2_02",
    "重置请求带 gen：确认框之后又开了新操作，旧请求被拒",
    (old) => {
      let gen = 5;
      const opBefore = { cid: "a", gen };
      const token = { scope: "recovery_op", gen: opBefore.gen };
      gen = 7;
      const opNow = { cid: "b", gen };
      const applies = old ? token.scope === "recovery_op" : token.gen === gen;
      return applies && opNow.cid !== opBefore.cid ? "INV-6 重置作用到了用户没确认过的操作" : null;
    },
  ],
];

// ---------------------------------------------------------------------------------------------
// 主程序
// ---------------------------------------------------------------------------------------------
const args = new Set(process.argv.slice(2));
if (args.has("--list")) {
  console.log("场景：");
  for (const s of SC) console.log(`  ${s.name.padEnd(6)} ${s.text}`);
  console.log("不变量：");
  for (const [k, v] of Object.entries(INVS)) console.log(`  ${k} ${v}`);
  console.log("旧规则（先验红）：");
  for (const [k, [d, sc, inv]] of Object.entries(OLD))
    console.log(`  ${k.replace(/_/g, "-")} → ${sc} 应红 ${inv}：${d}`);
  for (const [k, d] of Object.entries(UNREACH))
    console.log(`  ${k.replace(/_/g, "-")} → 方案 C 下不可达：${d}`);
  for (const [k, d] of DET) console.log(`  ${k.replace(/_/g, "-")} → 单步用例：${d}`);
  process.exit(0);
}
let fail = 0;
let total = 0;
for (const sc of SC) {
  const r = run(sc, {});
  total += r.n;
  if (r.viol.length) {
    fail++;
    console.log(`✗ ${sc.name}（新规则）${r.viol[0].x}`);
    if (args.has("--trace")) console.log("    " + r.viol[0].path.join("\n    "));
  } else console.log(`✓ ${sc.name.padEnd(6)} ${String(r.n).padStart(6)} 个状态  ${sc.text}`);
}
for (const [flag, [desc, scn, inv]] of Object.entries(OLD)) {
  const sc = SC.find((x) => x.name === scn);
  const r = run(sc, { [flag]: true });
  const hit = r.viol.find((x) => x.x.startsWith(inv));
  if (hit) {
    console.log(`✓ 验红 ${flag.replace(/_/g, "-").padEnd(9)} ${scn.padEnd(6)} ${hit.x}`);
    if (args.has("--trace")) console.log("    " + hit.path.join("\n    "));
  } else {
    fail++;
    console.log(
      `✗ 验红 ${flag.replace(/_/g, "-")} 在 ${scn} 没有变红（期望 ${inv}；得到 ${r.viol[0]?.x ?? "全绿"}）`,
    );
  }
}
for (const [flag, desc, fn] of DET) {
  const a = fn(false);
  const b = fn(true);
  if (!a && b) console.log(`✓ 单步 ${flag.replace(/_/g, "-").padEnd(9)} 新规则通过；旧规则 ${b}`);
  else {
    fail++;
    console.log(`✗ 单步 ${flag}：新=${a} 旧=${b}`);
  }
}
for (const k of Object.keys(UNREACH))
  console.log(`✓ 不可达 ${k.replace(/_/g, "-").padEnd(9)} RKC 的可达性断言在全部状态上成立`);
console.log(
  fail
    ? `FAILED: ${fail}`
    : `all passed: ${SC.length} 个场景（${total} 个状态）+ ${Object.keys(OLD).length} 条旧规则验红 + ${Object.keys(UNREACH).length} 条不可达 + ${DET.length} 个单步用例`,
);
process.exit(fail ? 1 : 0);
