//! `N\preferences.json`：宿主的外壳偏好（ADR-018 第 2 节）。不进数据库：库读不出、服务没起来时也要用，
//! 整库备份的恢复也不该回滚它。认不得的字段原样保留，读不懂的文件不覆盖（等用户下次在设置里选择时再重写）。

use crate::{Lang, Preference};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

pub const PREFERENCES_FILE: &str = "preferences.json";

/// 首次升级提示的持久记录（ADR-018 第 2 节）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageNotice {
    /// 第一次运行 3.3、还没进入过服务：资格待定。
    Undecided,
    /// 该提示，用户还没处理。
    Pending,
    /// 不该提示。
    None,
    /// 用户点过关闭或切换语言。
    Done,
}

impl LanguageNotice {
    pub const fn tag(self) -> &'static str {
        match self {
            LanguageNotice::Undecided => "undecided",
            LanguageNotice::Pending => "pending",
            LanguageNotice::None => "none",
            LanguageNotice::Done => "done",
        }
    }

    pub fn parse(tag: &str) -> Option<LanguageNotice> {
        Some(match tag {
            "undecided" => LanguageNotice::Undecided,
            "pending" => LanguageNotice::Pending,
            "none" => LanguageNotice::None,
            "done" => LanguageNotice::Done,
            _ => return None,
        })
    }
}

/// 偏好文件的内容（一个 JSON 对象，认不得的字段原样保留）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prefs(Map<String, Value>);

impl Prefs {
    pub fn from_value(value: Value) -> Option<Prefs> {
        match value {
            Value::Object(map) => Some(Prefs(map)),
            _ => None,
        }
    }

    pub fn into_value(self) -> Value {
        Value::Object(self.0)
    }

    /// `language` 不认识或缺失：跟随系统。
    pub fn preference(&self) -> Preference {
        self.0
            .get("language")
            .and_then(Value::as_str)
            .and_then(Preference::parse)
            .unwrap_or(Preference::System)
    }

    pub fn set_preference(&mut self, preference: Preference) {
        self.0
            .insert("language".into(), Value::String(preference.tag().into()));
    }

    pub fn notice(&self) -> Option<LanguageNotice> {
        self.0
            .get("languageNotice")
            .and_then(Value::as_str)
            .and_then(LanguageNotice::parse)
    }

    pub fn set_notice(&mut self, notice: LanguageNotice) {
        self.0
            .insert("languageNotice".into(), Value::String(notice.tag().into()));
    }

    pub fn had_data(&self) -> Option<bool> {
        self.0.get("hadData").and_then(Value::as_bool)
    }

    pub fn set_had_data(&mut self, had_data: bool) {
        self.0.insert("hadData".into(), Value::Bool(had_data));
    }

    /// 便于测试与日志：当前固定的语言（跟随系统时为 `None`）。
    pub fn fixed(&self) -> Option<Lang> {
        match self.preference() {
            Preference::Fixed(lang) => Some(lang),
            Preference::System => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PrefsRead {
    Missing,
    /// 读不出、不是 JSON、或不是对象：原因只给日志。
    Corrupt(String),
    Present(Prefs),
}

fn path(n: &Path) -> PathBuf {
    n.join(PREFERENCES_FILE)
}

pub fn read_prefs(n: &Path) -> PrefsRead {
    let text = match std::fs::read_to_string(path(n)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return PrefsRead::Missing,
        Err(e) => return PrefsRead::Corrupt(e.to_string()),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(value) => match Prefs::from_value(value) {
            Some(prefs) => PrefsRead::Present(prefs),
            None => PrefsRead::Corrupt("not a JSON object".into()),
        },
        Err(e) => PrefsRead::Corrupt(e.to_string()),
    }
}

/// 临时文件 + rename：读到的永远是完整的旧文件或完整的新文件。
pub fn write_prefs(n: &Path, prefs: &Prefs) -> io::Result<()> {
    std::fs::create_dir_all(n)?;
    let target = path(n);
    let temp = n.join(format!("{PREFERENCES_FILE}.{}.tmp", std::process::id()));
    let body = serde_json::to_vec_pretty(&prefs.0).map_err(io::Error::other)?;
    std::fs::write(&temp, body)?;
    std::fs::rename(&temp, &target).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// 读出来改一处再写回。文件读不懂时从空对象开始（只在用户明确操作时调用：那时重写是用户的意思）。
pub fn update_prefs(n: &Path, change: impl FnOnce(&mut Prefs)) -> io::Result<Prefs> {
    let mut prefs = match read_prefs(n) {
        PrefsRead::Present(prefs) => prefs,
        PrefsRead::Missing | PrefsRead::Corrupt(_) => Prefs::default(),
    };
    change(&mut prefs);
    write_prefs(n, &prefs)?;
    Ok(prefs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
            .join("locale-unit")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn missing_corrupt_and_present_are_told_apart() {
        let n = scratch("states");
        assert_eq!(read_prefs(&n), PrefsRead::Missing);
        std::fs::create_dir_all(&n).unwrap();
        std::fs::write(n.join(PREFERENCES_FILE), "{ not json").unwrap();
        assert!(matches!(read_prefs(&n), PrefsRead::Corrupt(_)));
        std::fs::write(n.join(PREFERENCES_FILE), "[1]").unwrap();
        assert!(matches!(read_prefs(&n), PrefsRead::Corrupt(_)));
        std::fs::write(n.join(PREFERENCES_FILE), r#"{"language":"en","other":1}"#).unwrap();
        let PrefsRead::Present(prefs) = read_prefs(&n) else {
            panic!("present")
        };
        assert_eq!(prefs.fixed(), Some(Lang::En));
    }

    #[test]
    fn updates_keep_unknown_fields_and_leave_no_temporary_file() {
        let n = scratch("update");
        std::fs::create_dir_all(&n).unwrap();
        std::fs::write(n.join(PREFERENCES_FILE), r#"{"future":{"x":1}}"#).unwrap();
        let prefs = update_prefs(&n, |p| {
            p.set_preference(Preference::Fixed(Lang::ZhCn));
            p.set_notice(LanguageNotice::Done);
            p.set_had_data(true);
        })
        .unwrap();
        assert_eq!(
            prefs.into_value(),
            json!({ "future": { "x": 1 }, "language": "zh-CN", "languageNotice": "done", "hadData": true })
        );
        let names: Vec<_> = std::fs::read_dir(&n)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec![PREFERENCES_FILE.to_owned()]);
    }
}
