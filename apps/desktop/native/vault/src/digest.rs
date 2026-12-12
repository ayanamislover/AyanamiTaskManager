//! 授权摘要 `def_digest = hex(SHA-256(JCS(D)))`（规格 §6.10，向量 §9.8）。`D` 是授权的全部权限字段：布尔一律
//! 0/1；`argv` 保持顺序；`bindings` 按 `env` 的大写形式排序；路径就是存储的字符串，不再规范化。不含 `status`、
//! `from_request`、时间戳、条目的名字与值。

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// 一个绑定（§6.10 `bindings` 的一项）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub item: String,
    pub env: String,
    /// `"env"` 或 `"file"`。
    pub as_: String,
}

/// `D` 的全部字段。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    pub project: String,
    pub name: String,
    pub program: String,
    pub interpreter: Option<String>,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub bindings: Vec<Binding>,
    pub allow_extra_args: bool,
    pub confirm: bool,
    pub session: Option<String>,
    pub expires_at: Option<String>,
    pub timeout_s: u32,
}

impl Definition {
    /// `D`（JSON 值；JCS 由 [`def_digest`] 做）。
    pub fn document(&self) -> Value {
        let mut bindings = self.bindings.clone();
        bindings.sort_by_key(|b| b.env.to_ascii_uppercase());
        let env: Map<String, Value> = self
            .env
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        json!({
            "v": 1,
            "project": self.project,
            "name": self.name,
            "program": self.program,
            "interpreter": self.interpreter,
            "argv": self.argv,
            "cwd": self.cwd,
            "env": env,
            "bindings": bindings
                .iter()
                .map(|b| json!({"item": b.item, "env": b.env, "as": b.as_}))
                .collect::<Vec<_>>(),
            "allow_extra_args": u8::from(self.allow_extra_args),
            "confirm": u8::from(self.confirm),
            "session": self.session,
            "expires_at": self.expires_at,
            "timeout_s": self.timeout_s,
        })
    }

    /// 规范化文本（JCS）。
    pub fn jcs(&self) -> String {
        atm_sync_protocol::jcs::to_string(&self.document()).unwrap_or_default()
    }

    pub fn def_digest(&self) -> String {
        let hash = Sha256::digest(self.jcs().as_bytes());
        hash.iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Definition {
        Definition {
            project: "01JFZ8M2Q4G7R5T6Y8V9W0X1Z0".into(),
            name: "deploy".into(),
            program: r"C:\Tools\deploy.cmd".into(),
            interpreter: Some(r"C:\Windows\System32\cmd.exe".into()),
            argv: vec!["deploy".into(), "--prod".into()],
            cwd: ".".into(),
            env: vec![("NODE_ENV".into(), "production".into())],
            bindings: vec![
                Binding {
                    item: "01JFZ8M2Q4G7R5T6Y8V9W0X1V1".into(),
                    env: "DEPLOY_TOKEN".into(),
                    as_: "env".into(),
                },
                Binding {
                    item: "01JFZ8M2Q4G7R5T6Y8V9W0X1V2".into(),
                    env: "KEY_FILE".into(),
                    as_: "file".into(),
                },
            ],
            allow_extra_args: false,
            confirm: false,
            session: None,
            expires_at: None,
            timeout_s: 600,
        }
    }

    /// §6.10 验收：`D` 的每个字段（含 `name`、`interpreter`、`bindings` 的每个子字段）单独改一次，摘要都变。
    #[test]
    fn every_field_changes_the_digest() {
        let d0 = base().def_digest();
        type Mutation = (&'static str, fn(&mut Definition));
        let mutations: Vec<Mutation> = vec![
            ("project", |d| d.project.push('X')),
            ("name", |d| d.name.push('x')),
            ("program", |d| d.program.push('x')),
            ("interpreter", |d| d.interpreter = None),
            ("argv order", |d| d.argv.reverse()),
            ("argv item", |d| d.argv[0].push('x')),
            ("argv added", |d| d.argv.push("x".into())),
            ("cwd", |d| d.cwd = "sub".into()),
            ("env name", |d| d.env[0].0.push('X')),
            ("env value", |d| d.env[0].1.push('x')),
            ("bindings.item", |d| d.bindings[0].item.push('X')),
            ("bindings.env", |d| d.bindings[0].env.push('X')),
            ("bindings.as", |d| d.bindings[0].as_ = "file".into()),
            ("bindings removed", |d| {
                d.bindings.pop();
            }),
            ("allow_extra_args", |d| d.allow_extra_args = true),
            ("confirm", |d| d.confirm = true),
            ("session", |d| d.session = Some("S1".into())),
            ("expires_at", |d| {
                d.expires_at = Some("2027-01-01T00:00:00.000Z".into())
            }),
            ("timeout_s", |d| d.timeout_s = 601),
        ];
        for (what, change) in mutations {
            let mut d = base();
            change(&mut d);
            assert_ne!(d.def_digest(), d0, "{what}");
        }
        // 绑定按 env 的大写形式排序：只换顺序不改摘要。
        let mut d = base();
        d.bindings.reverse();
        assert_eq!(d.def_digest(), d0);
    }
}
