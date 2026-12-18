import crypto from "node:crypto";
import fs from "node:fs";
// Independent check of docs/secrets-vault.md §9: recomputes every expected value from inputs with Node crypto.
// Usage: node apps/desktop/native/vault/tests/vectors/verify.mjs [vectors.json]
const H = (b) => Buffer.from(b).toString("hex");
const B64U = (b) => Buffer.from(b).toString("base64url");
const u8 = (s) => Buffer.from(s, "utf8");
const lp = (...fs) =>
  Buffer.concat(
    fs.map((f) => {
      const b = Buffer.isBuffer(f) ? f : u8(String(f));
      const l = Buffer.alloc(4);
      l.writeUInt32BE(b.length);
      return Buffer.concat([l, b]);
    }),
  );
const hkdf = (ikm, salt, info, n = 32) =>
  Buffer.from(crypto.hkdfSync("sha256", ikm, salt, info, n));
const sha = (b) => crypto.createHash("sha256").update(b).digest();
const hmac = (k, b) => crypto.createHmac("sha256", k).update(b).digest();
function jcs(v) {
  if (v === null) return "null";
  if (typeof v === "number") return String(v);
  if (typeof v === "string") return JSON.stringify(v);
  if (Array.isArray(v)) return "[" + v.map(jcs).join(",") + "]";
  return (
    "{" +
    Object.keys(v)
      .sort()
      .map((k) => JSON.stringify(k) + ":" + jcs(v[k]))
      .join(",") +
    "}"
  );
}
function seal(key, nonce, aad, pt) {
  const c = crypto.createCipheriv("aes-256-gcm", key, nonce);
  c.setAAD(aad);
  const ct = Buffer.concat([c.update(pt), c.final()]);
  return Buffer.concat([ct, c.getAuthTag()]);
}
const P8 = Buffer.from("302e020100300506032b656e04220420", "hex");
const xpriv = (sk) =>
  crypto.createPrivateKey({ key: Buffer.concat([P8, sk]), format: "der", type: "pkcs8" });
const xpub = (sk) =>
  Buffer.from(crypto.createPublicKey(xpriv(sk)).export({ format: "jwk" }).x, "base64url");
const xdh = (sk, pk) =>
  crypto.diffieHellman({
    privateKey: xpriv(sk),
    publicKey: crypto.createPublicKey({
      key: { kty: "OKP", crv: "X25519", x: B64U(pk) },
      format: "jwk",
    }),
  });
const CROCK = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
function b32(buf) {
  let bits = 0,
    val = 0,
    out = "";
  for (const by of buf) {
    val = (val << 8) | by;
    bits += 8;
    while (bits >= 5) {
      out += CROCK[(val >>> (bits - 5)) & 31];
      bits -= 5;
    }
    val &= (1 << bits) - 1;
  }
  if (bits > 0) out += CROCK[(val << (5 - bits)) & 31];
  return out;
}
const file = process.argv[2] ?? new URL("./vectors.json", import.meta.url);
const doc = JSON.parse(fs.readFileSync(file, "utf8"));
const inputs = doc.inputs;
const I = inputs,
  b = (h) => Buffer.from(h, "hex");
const E = {};
const names = hkdf(b(I.space_key), "atm-desk/v1", "names");
E.names = H(names);
E.V = H(hmac(names, u8("vault:" + I.item_id))).slice(0, 20);
const vsalt = lp("atm-vault-sync/v1", I.space_id, I.epoch);
E.sync_salt = H(vsalt);
const kItem = hkdf(b(I.vk0), vsalt, "item"),
  kPtr = hkdf(b(I.vk0), vsalt, "ptr"),
  kMeta = hkdf(b(I.vk0), vsalt, "meta"),
  kLocal = hkdf(b(I.lk1), "atm-vault-local/v1", "item");
Object.assign(E, { k_item: H(kItem), k_ptr: H(kPtr), k_meta: H(kMeta), k_local: H(kLocal) });
const n = b(I.nonce);
const aadPtr = lp("vault-ptr/1", I.space_id, I.epoch, "v/i/" + E.V);
E.aad_ptr = H(aadPtr);
const aadMeta = lp("vault-meta/1", I.space_id, I.epoch, "v/m");
E.aad_meta = H(aadMeta);
const aadItem = lp("vault-item/1", I.space_id, I.epoch, I.item_id, I.vrev);
E.aad_item = H(aadItem);
const aadLocal = lp("vault-local-item/1", I.item_id, I.lk_ver, "env");
E.aad_local = H(aadLocal);
const vb = B64U(u8(I.value_utf8));
E.local_pt = jcs({ note: "", v: 1, value: vb });
E.local_ct = H(seal(kLocal, n, aadLocal, u8(E.local_pt)));
E.body_pt = jcs({ id: I.item_id, kind: "env", name: "DEPLOY_TOKEN", note: "", v: 1, value: vb });
const bodyCt = seal(kItem, n, aadItem, u8(E.body_pt));
E.body_ct = H(bodyCt);
E.body_addr = H(sha(Buffer.concat([n, bodyCt])));
E.ptr_pt = jcs({ b: E.body_addr, id: I.item_id, r: I.vrev, s: "active", v: 1 });
E.ptr_ct = H(seal(kPtr, n, aadPtr, u8(E.ptr_pt)));
E.tomb_pt = jcs({ b: null, id: I.item_id, r: I.vrev_tomb, s: "deleted", v: 1 });
E.tomb_ct = H(seal(kPtr, n, aadPtr, u8(E.tomb_pt)));
const pkA = xpub(b(I.sk_a)),
  pkB = xpub(b(I.sk_b)),
  pkE = xpub(b(I.sk_eph));
Object.assign(E, {
  pk_a: H(pkA),
  pk_b: H(pkB),
  pk_eph: H(pkE),
  vdid_a: "vd" + H(sha(pkA)).slice(0, 20),
  vdid_b: "vd" + H(sha(pkB)).slice(0, 20),
});
const sas = b32(sha(lp("atm-vault-sas/v1", I.level, I.space_id, I.jid, pkB, pkA)).subarray(0, 16));
E.sas = [
  sas.slice(0, 5),
  sas.slice(5, 10),
  sas.slice(10, 15),
  sas.slice(15, 20),
  sas.slice(20),
].join("-");
const shAB = xdh(b(I.sk_a), pkB);
E.x25519_ab = H(shAB);
const aadWM = lp("vault-wrap-member/1", I.space_id, I.epoch, pkA, pkB);
E.aad_wrap_member = H(aadWM);
const kWM = hkdf(shAB, "atm-vault-wrap/v1", aadWM);
E.k_wrap_member = H(kWM);
E.wrap_member_ct = H(seal(kWM, n, aadWM, b(I.vk0)));
const R = b(I.r);
const rsk = hkdf(R, "atm-vault-recovery/v1", "x25519");
const rpk = xpub(rsk);
Object.assign(E, {
  rsk: H(rsk),
  rpk: H(rpk),
  k_rauth: H(hkdf(R, "atm-vault-rauth/v1", I.space_id)),
  k_rauth_2: H(hkdf(R, "atm-vault-rauth/v1", I.space_id_2)),
});
const krauth = b(E.k_rauth);
const rc = b32(Buffer.concat([R, sha(Buffer.concat([u8("atmv1"), R])).subarray(0, 2)]));
E.recovery_code = "atmv1:" + rc.match(/.{1,5}/g).join("-");
const shER = xdh(b(I.sk_eph), rpk);
E.x25519_eph_r = H(shER);
const aadRV = lp("vault-wrap-recovery-vk/1", I.space_id, I.epoch, I.rv, pkE, rpk);
E.aad_wrap_rvk = H(aadRV);
const wRV = seal(hkdf(shER, "atm-vault-wrap/v1", aadRV), n, aadRV, b(I.vk0));
E.wrap_rvk_ct = H(wRV);
E.wrap_rvk_mac = H(hmac(krauth, lp("vault-rmac/1", aadRV, Buffer.concat([n, wRV]))));
const aadRL = lp("vault-wrap-recovery-lk/1", I.space_id, E.vdid_a, I.lk_ver, I.rv, pkE, rpk);
E.aad_wrap_rlk = H(aadRL);
const wRL = seal(hkdf(shER, "atm-vault-wrap/v1", aadRL), n, aadRL, b(I.lk1));
E.wrap_rlk_ct = H(wRL);
E.wrap_rlk_mac = H(hmac(krauth, lp("vault-rmac/1", aadRL, Buffer.concat([n, wRL]))));
E.def_jcs = jcs(I.grant);
E.def_digest = H(sha(u8(E.def_jcs)));
const v = u8(I.enc_value_utf8);
const enc = [];
const add = (s) => {
  if (!enc.includes(s) && s !== I.enc_value_utf8) enc.push(s);
};
for (const a of [0, 1, 2]) {
  const L = a + v.length;
  let s = Buffer.concat([Buffer.alloc(a), v])
    .toString("base64")
    .replace(/=+$/, "");
  s = s.slice([0, 2, 3][a]);
  if (L % 3 !== 0) s = s.slice(0, -1);
  add(s);
  add(s.replace(/\+/g, "-").replace(/\//g, "_"));
}
add(v.toString("hex"));
add(v.toString("hex").toUpperCase());
add(
  encodeURIComponent(v.toString("utf8")).replace(
    /[!'()*]/g,
    (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase(),
  ),
);
E.enc = enc;
E.lp_empty_zero = H(lp("", "0"));
// Key fingerprints (spec §3.2): first 32 hex of SHA-256(lp("atm-vault-fp/v1", key)).
E.fp_vk0 = H(sha(lp("atm-vault-fp/v1", b(I.vk0)))).slice(0, 32);
E.fp_k_rauth = H(sha(lp("atm-vault-fp/v1", krauth))).slice(0, 32);
// Additional checks (not expected values): three rejection/mismatch checks from spec §9.7 and one vrev ordering check from §9.10.
const open = (key, nonce, aad, sealed) => {
  const d = crypto.createDecipheriv("aes-256-gcm", key, nonce);
  d.setAAD(aad);
  d.setAuthTag(sealed.subarray(sealed.length - 16));
  return Buffer.concat([d.update(sealed.subarray(0, sealed.length - 16)), d.final()]);
};
const fails = (f) => {
  try {
    f();
    return false;
  } catch {
    return true;
  }
};
const neg = {
  swap_vk_wrap_under_lk_aad: fails(() =>
    open(hkdf(shER, "atm-vault-wrap/v1", aadRL), n, aadRL, wRV),
  ),
  lk_wrap_other_vdid: fails(() => {
    const a = lp("vault-wrap-recovery-lk/1", I.space_id, E.vdid_b, I.lk_ver, I.rv, pkE, rpk);
    return open(hkdf(shER, "atm-vault-wrap/v1", a), n, a, wRL);
  }),
  mac_with_other_space_rauth:
    H(hmac(b(E.k_rauth_2), lp("vault-rmac/1", aadRL, Buffer.concat([n, wRL])))) !== E.wrap_rlk_mac,
  vrev_site_order:
    "0194a3b2c1d00001.0000000a." + "0".repeat(32) > "0194a3b2c1d00001.00000002." + "0".repeat(32),
};
let bad = 0;
const flat = (o, p = "") =>
  Object.entries(o).flatMap(([k, v]) =>
    v && typeof v === "object" && !Array.isArray(v) ? flat(v, p + k + ".") : [[p + k, v]],
  );
for (const [k, v] of flat(doc.expected)) {
  const got = k.split(".").reduce((o, x) => o?.[x], E);
  if (JSON.stringify(got) !== JSON.stringify(v)) {
    bad++;
    console.error("MISMATCH " + k);
  }
}
for (const [k, ok] of Object.entries(neg))
  if (!ok) {
    bad++;
    console.error("NEGATIVE FAILED " + k);
  }
const nExpected = flat(doc.expected).length;
const nExtra = Object.keys(neg).length;
console.log(
  bad
    ? `${bad} failed (${nExpected} expected values + ${nExtra} additional checks)`
    : `all passed: ${nExpected} expected values + ${nExtra} additional checks`,
);
process.exit(bad ? 1 : 0);
