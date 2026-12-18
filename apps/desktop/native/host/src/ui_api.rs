//! `runtimeRequest`（W5e，03 §2.1、10 R8）：WebView 发来的界面请求在进程内交给 [`atm_ui_bridge::Ui::dispatch`]，
//! 不再经 HTTP 转给 Node core。入参与应答的形状与 2.0 宿主（`runtime-request.ts`）一致，渲染端不改。
//!
//! 这里只做 JSON 层面的字段检查（类型、长度）。目标、方法、大小、路由的核对都在 ui-bridge 里，
//! 与 e2e 适配器走的是同一份（R8）。请求头只认 `accept` 与 `content-type`，而且都不影响分发：
//! 界面 API 只说 JSON。

use atm_ui_bridge::Reply;
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// 目标（路径加 query）的上限，与 2.0 宿主一致；ui-bridge 再核对一次。
const MAX_PATH_BYTES: usize = 4096;
/// body 的上限放到 ui-bridge 判（413 由它回，密钥库带值的写入另有上限）；这里只挡明显越界的消息（桥的单帧
/// 上限已经更早挡过）。
const MAX_BODY_BYTES: usize = atm_ui_bridge::MAX_ANY_BODY_BYTES + 1;

/// 一次界面请求。请求体可能带着密钥库的值（ADR-020 §2.3；评审 r1 P1-02）：从消息里原样移出（不复制），
/// 离开作用域清零，`Debug` 只给长度。
#[derive(Clone, PartialEq, Eq)]
pub struct UiCall {
    pub method: String,
    pub target: String,
    pub body: Option<Zeroizing<Vec<u8>>>,
}

impl std::fmt::Debug for UiCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiCall")
            .field("method", &self.method)
            .field("target", &self.target)
            .field("body_bytes", &self.body.as_ref().map(|b| b.len()))
            .finish()
    }
}

/// 渲染端的 `{path, method?, headers?, body?}`。不合格回 2.0 宿主同名的错误码。`body` 从 `value` 里移走。
pub fn parse(value: &mut Value) -> Result<UiCall, &'static str> {
    let body = match value.get_mut("body") {
        None => None,
        Some(Value::String(b)) if b.len() <= MAX_BODY_BYTES => {
            Some(Zeroizing::new(std::mem::take(b).into_bytes()))
        }
        Some(Value::String(_)) => return Err("ATM_RENDERER_BODY_TOO_LARGE"),
        Some(_) => return Err("ATM_RENDERER_BODY_REJECTED"),
    };
    let Some(record) = value.as_object() else {
        return Err("ATM_RENDERER_REQUEST_REJECTED");
    };
    let path = record
        .get("path")
        .and_then(Value::as_str)
        .filter(|p| p.len() <= MAX_PATH_BYTES)
        .ok_or("ATM_RENDERER_PATH_REJECTED")?;
    let method = match record.get("method") {
        None => "GET".to_owned(),
        Some(Value::String(m)) => m.to_ascii_uppercase(),
        Some(_) => return Err("ATM_RENDERER_METHOD_REJECTED"),
    };
    match record.get("headers") {
        None => {}
        Some(Value::Object(headers)) => {
            for (name, header) in headers {
                let name = name.to_ascii_lowercase();
                if (name == "accept" || name == "content-type")
                    && !header.as_str().is_some_and(|h| h.len() <= 256)
                {
                    return Err("ATM_RENDERER_HEADERS_REJECTED");
                }
            }
        }
        Some(_) => return Err("ATM_RENDERER_HEADERS_REJECTED"),
    }
    Ok(UiCall {
        method,
        target: path.to_owned(),
        body,
    })
}

/// 2.0 的 `RuntimeRequestOutput`：`{status, statusText, headers, body}`，body 是 JSON 文本。
pub fn response(reply: &Reply) -> Value {
    json!({
        "status": reply.status,
        "statusText": status_text(reply.status),
        "headers": { "content-type": "application/json; charset=utf-8" },
        "body": reply.body.to_string(),
    })
}

/// 烟测专用（只在 smoke 构建里）：`/__smoke/hold?ms=<n>&marker=<s>` 不进 ui-bridge，在工作线程上停 n 毫秒，
/// 然后回 `{"held": <s>}`。导航竞态与在途上限的烟测靠它让一条请求确定地晚回来（3.0 没有可以挂起的 core 进程）。
#[cfg(feature = "smoke")]
pub fn smoke_hold(target: &str) -> Option<(std::time::Duration, String)> {
    let query = target.strip_prefix("/__smoke/hold?")?;
    let (mut ms, mut marker) = (None, None);
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("ms", v)) => ms = v.parse::<u64>().ok().filter(|ms| *ms <= 30_000),
            Some(("marker", v)) if v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') => {
                marker = Some(v.to_owned())
            }
            _ => return None,
        }
    }
    Some((std::time::Duration::from_millis(ms?), marker?))
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        423 => "Locked",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_requests_are_parsed_like_the_2_0_host() {
        assert_eq!(
            parse(&mut json!({ "path": "/api/v1/overview" })),
            Ok(UiCall {
                method: "GET".into(),
                target: "/api/v1/overview".into(),
                body: None
            })
        );
        let call = parse(&mut json!({
            "path": "/api/v1/projects", "method": "post", "body": "{\"name\":\"x\"}",
            "headers": { "Content-Type": "application/json", "authorization": "ignored" }
        }))
        .unwrap();
        assert_eq!(
            (
                call.method.as_str(),
                call.body.as_deref().map(Vec::as_slice)
            ),
            ("POST", Some(&b"{\"name\":\"x\"}"[..]))
        );
        for (bad, code) in [
            (json!([]), "ATM_RENDERER_REQUEST_REJECTED"),
            (json!({}), "ATM_RENDERER_PATH_REJECTED"),
            (json!({ "path": 1 }), "ATM_RENDERER_PATH_REJECTED"),
            (
                json!({ "path": format!("/api/v1/{}", "x".repeat(MAX_PATH_BYTES)) }),
                "ATM_RENDERER_PATH_REJECTED",
            ),
            (
                json!({ "path": "/api/v1/x", "method": 1 }),
                "ATM_RENDERER_METHOD_REJECTED",
            ),
            (
                json!({ "path": "/api/v1/x", "body": {} }),
                "ATM_RENDERER_BODY_REJECTED",
            ),
            (
                json!({ "path": "/api/v1/x", "body": "x".repeat(MAX_BODY_BYTES + 1) }),
                "ATM_RENDERER_BODY_TOO_LARGE",
            ),
            (
                json!({ "path": "/api/v1/x", "headers": [] }),
                "ATM_RENDERER_HEADERS_REJECTED",
            ),
            (
                json!({ "path": "/api/v1/x", "headers": { "accept": 1 } }),
                "ATM_RENDERER_HEADERS_REJECTED",
            ),
        ] {
            let shown = bad.to_string();
            let mut bad = bad;
            assert_eq!(parse(&mut bad), Err(code), "{shown}");
        }
    }

    /// 评审 r1 P1-02：请求体从消息里原样移出（同一块内存，不复制），`Debug` 不外显。
    #[test]
    fn the_body_is_moved_out_of_the_message_and_never_shown() {
        let mut message = json!({
            "path": "/api/v1/vault/items", "method": "POST",
            "body": "{\"valueBase64\":\"U0VOVElORUwtdmFsdWU\"}",
        });
        let before = message["body"].as_str().unwrap().as_ptr();
        let call = parse(&mut message).unwrap();
        assert_eq!(
            call.body.as_ref().unwrap().as_ptr(),
            before,
            "the body was copied"
        );
        assert_eq!(message["body"], "", "the message still holds the body");
        let shown = format!("{call:?}");
        assert!(
            !shown.contains("U0VOVElORUw") && shown.contains("body_bytes"),
            "{shown}"
        );
    }

    #[test]
    fn replies_keep_the_2_0_output_shape() {
        let out = response(&Reply {
            status: 404,
            body: json!({ "error": { "code": "NOT_FOUND" } }),
        });
        assert_eq!(out["status"], 404);
        assert_eq!(out["statusText"], "Not Found");
        assert_eq!(
            out["headers"]["content-type"],
            "application/json; charset=utf-8"
        );
        let body: Value = serde_json::from_str(out["body"].as_str().unwrap()).unwrap();
        assert_eq!(body["error"]["code"], "NOT_FOUND");
    }
}
