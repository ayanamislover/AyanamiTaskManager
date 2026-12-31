//! 幂等指纹（02 §9.3；10 R3）：规范化之后的业务字段按 RFC 8785（JCS）写出，再取 sha256。缺省的字段不出现，与显式 null
//! 不是同一个请求。回执行的 `fp_family` 是 `canon-v2`；2.x 转换来的行（`kernel-v1`、`knowledge-v1`）只留作记录，不再比对。

use serde_json::Value;
use sha2::{Digest, Sha256};

pub fn canon_v2(value: &Value) -> String {
    let text =
        atm_sync_protocol::jcs::to_string(value).expect("a JSON value has no NaN or infinity");
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
