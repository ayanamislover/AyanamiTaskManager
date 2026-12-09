//! 界面语言（ADR-018 第 2 节）：解析顺序、宿主偏好文件、进程内的当前语言与中英成对的文字。
//!
//! - 解析只读 `N\preferences.json` 与 Windows 显示语言，不看 2.x 根、不看数据库：结果与有没有旧数据无关。
//! - 顺序：`ATM_LANG` → 偏好文件里的显式选择 → 系统显示语言（主语言是 `zh` 的用中文，含繁体；其余英文）。
//! - 文字用 [`Text`]：两种语言缺一个就编译不过，英文里混进中文、两个参数写反也编译不过。

mod notice;
mod prefs;
mod system;

pub use notice::{
    FirstRun, acknowledge_notice, current_notice, eligible, first_run, settle_notice,
};
pub use prefs::{
    LanguageNotice, PREFERENCES_FILE, Prefs, PrefsRead, read_prefs, update_prefs, write_prefs,
};
pub use system::system_language;

use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};

/// 生效语言。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    ZhCn,
    En,
}

impl Lang {
    /// BCP 47 标签：`zh-CN` / `en`（界面目录与 `document.lang` 用同一套）。
    pub const fn tag(self) -> &'static str {
        match self {
            Lang::ZhCn => "zh-CN",
            Lang::En => "en",
        }
    }

    /// 只认两个规范写法（`ATM_LANG`、偏好文件、桥参数都是这两个）。
    pub fn parse(tag: &str) -> Option<Lang> {
        match tag {
            "zh-CN" => Some(Lang::ZhCn),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    /// 系统语言标签 → 生效语言：主语言是 `zh` 的（`zh-CN`、`zh-TW`、`zh-Hans-SG`…）一律简体中文，其余英文。
    pub fn for_system_tag(tag: Option<&str>) -> Lang {
        match tag {
            Some(tag) if primary_is_zh(tag) => Lang::ZhCn,
            _ => Lang::En,
        }
    }
}

fn primary_is_zh(tag: &str) -> bool {
    let primary = tag.split(['-', '_']).next().unwrap_or_default();
    primary.eq_ignore_ascii_case("zh")
}

/// 用户的偏好：跟随系统，或固定一种语言。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preference {
    System,
    Fixed(Lang),
}

impl Preference {
    pub const fn tag(self) -> &'static str {
        match self {
            Preference::System => "system",
            Preference::Fixed(lang) => lang.tag(),
        }
    }

    pub fn parse(tag: &str) -> Option<Preference> {
        match tag {
            "system" => Some(Preference::System),
            other => Lang::parse(other).map(Preference::Fixed),
        }
    }
}

/// 生效语言从哪里来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `ATM_LANG` 钉住：设置里的选择照样保存，但不改变生效语言。
    Env,
    Preference,
    System,
}

impl Source {
    pub const fn tag(self) -> &'static str {
        match self {
            Source::Env => "env",
            Source::Preference => "preference",
            Source::System => "system",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub preference: Preference,
    pub lang: Lang,
    pub source: Source,
}

/// 环境变量名。
pub const ENV_VAR: &str = "ATM_LANG";

/// 解析一次：`n` 是 3.x 根（`ATM3_DATA_DIR` 可覆盖）。
pub fn resolve(n: &Path) -> Resolved {
    let env = std::env::var(ENV_VAR).ok();
    resolve_with(&read_prefs(n), env.as_deref(), system_language)
}

/// [`resolve`] 的纯函数版本：偏好文件的内容、`ATM_LANG` 的值与系统语言都由调用方给，测试不依赖机器语言。
/// `ATM_LANG` 的值不认识时当作没设（调用方记日志）；偏好文件读不懂时当作「跟随系统」，不覆盖它。
pub fn resolve_with(
    prefs: &PrefsRead,
    env: Option<&str>,
    system: impl FnOnce() -> Option<String>,
) -> Resolved {
    let preference = match prefs {
        PrefsRead::Present(p) => p.preference(),
        PrefsRead::Missing | PrefsRead::Corrupt(_) => Preference::System,
    };
    if let Some(lang) = env.and_then(Lang::parse) {
        return Resolved {
            preference,
            lang,
            source: Source::Env,
        };
    }
    match preference {
        Preference::Fixed(lang) => Resolved {
            preference,
            lang,
            source: Source::Preference,
        },
        Preference::System => Resolved {
            preference,
            lang: Lang::for_system_tag(system().as_deref()),
            source: Source::System,
        },
    }
}

// —— 进程内的当前语言 ——
// 0：没人设过（测试进程），按中文；1：中文；2：英文。托盘、Toast、对话框在用到时读它，通知观察器在后台线程也读。
static CURRENT: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static SCOPED: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// 当前语言：线程局部的 [`scoped`] 优先，其次进程级的 [`set_current`]，都没有就是中文（既有测试默认中文）。
pub fn current() -> Lang {
    if let Some(lang) = SCOPED.with(Cell::get) {
        return lang;
    }
    match CURRENT.load(Ordering::Relaxed) {
        2 => Lang::En,
        _ => Lang::ZhCn,
    }
}

/// 进程级：宿主启动时与用户切换时设。测试不要用它（同一进程里的测试并发跑，会互相干扰），用 [`scoped`]。
pub fn set_current(lang: Lang) {
    CURRENT.store(
        match lang {
            Lang::ZhCn => 1,
            Lang::En => 2,
        },
        Ordering::Relaxed,
    );
}

/// 在当前线程里临时换语言执行 `f`（测试用；离开时恢复，嵌套也成立）。
pub fn scoped<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Lang>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPED.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(SCOPED.with(|cell| cell.replace(Some(lang))));
    f()
}

/// 中英成对的一句话。`Text::new` 在常量求值里检查：两边非空、英文里没有中文（汉字与全角标点）、
/// 中文不是纯 ASCII（防止两个参数写反）。写成 `const` 时违反就是编译错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    zh: &'static str,
    en: &'static str,
}

impl Text {
    pub const fn new(zh: &'static str, en: &'static str) -> Text {
        assert!(!zh.is_empty(), "Text::new: the Chinese text is empty");
        assert!(!en.is_empty(), "Text::new: the English text is empty");
        assert!(
            !has_cjk(en.as_bytes()),
            "Text::new: the English text contains Chinese"
        );
        assert!(
            !is_ascii(zh.as_bytes()),
            "Text::new: the Chinese text is plain ASCII (arguments swapped?)"
        );
        Text { zh, en }
    }

    /// 按 [`current`] 取。
    pub fn get(self) -> &'static str {
        self.pick(current())
    }

    pub const fn pick(self, lang: Lang) -> &'static str {
        match lang {
            Lang::ZhCn => self.zh,
            Lang::En => self.en,
        }
    }
}

/// UTF-8 里的 CJK：U+3000～U+9FFF（首字节 E3～E9）与全角标点 U+FF01～U+FF5E（EF BC xx / EF BD xx）。
pub const fn has_cjk(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b >= 0xE3 && b <= 0xE9 {
            return true;
        }
        if b == 0xEF && i + 1 < bytes.len() && (bytes[i + 1] == 0xBC || bytes[i + 1] == 0xBD) {
            return true;
        }
        i += 1;
    }
    false
}

const fn is_ascii(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] >= 0x80 {
            return false;
        }
        i += 1;
    }
    true
}

/// 给参数化文字用：按 [`current`] 在两个闭包里选一个执行，只格式化用得上的那一种。
pub fn tr(zh: impl FnOnce() -> String, en: impl FnOnce() -> String) -> String {
    match current() {
        Lang::ZhCn => zh(),
        Lang::En => en(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn present(value: serde_json::Value) -> PrefsRead {
        PrefsRead::Present(Prefs::from_value(value).expect("an object"))
    }

    #[test]
    fn system_tags_map_chinese_variants_to_simplified_chinese() {
        for tag in [
            "zh-CN",
            "zh-TW",
            "zh-HK",
            "zh-MO",
            "zh-Hans-SG",
            "ZH",
            "zh_CN",
        ] {
            assert_eq!(Lang::for_system_tag(Some(tag)), Lang::ZhCn, "{tag}");
        }
        for tag in ["en-US", "ja-JP", "ko", "de-DE", "", "zhx"] {
            assert_eq!(Lang::for_system_tag(Some(tag)), Lang::En, "{tag}");
        }
        assert_eq!(Lang::for_system_tag(None), Lang::En, "both APIs failed");
    }

    #[test]
    fn the_environment_wins_then_the_explicit_choice_then_the_system() {
        let zh = || Some("zh-CN".to_owned());
        let en = || Some("en-US".to_owned());
        let r = resolve_with(&PrefsRead::Missing, None, zh);
        assert_eq!(
            (r.lang, r.source, r.preference),
            (Lang::ZhCn, Source::System, Preference::System)
        );
        let r = resolve_with(&PrefsRead::Missing, None, en);
        assert_eq!((r.lang, r.source), (Lang::En, Source::System));
        let fixed = present(json!({ "language": "en" }));
        let r = resolve_with(&fixed, None, zh);
        assert_eq!((r.lang, r.source), (Lang::En, Source::Preference));
        let r = resolve_with(&fixed, Some("zh-CN"), en);
        assert_eq!(
            (r.lang, r.source, r.preference),
            (Lang::ZhCn, Source::Env, Preference::Fixed(Lang::En))
        );
        // 不认识的 ATM_LANG 当作没设。
        let r = resolve_with(&fixed, Some("fr"), zh);
        assert_eq!((r.lang, r.source), (Lang::En, Source::Preference));
        let system = present(json!({ "language": "system" }));
        assert_eq!(resolve_with(&system, None, en).lang, Lang::En);
    }

    #[test]
    fn an_unreadable_preference_file_means_follow_the_system() {
        let r = resolve_with(&PrefsRead::Corrupt("not json".into()), None, || {
            Some("zh-TW".into())
        });
        assert_eq!(
            (r.lang, r.source, r.preference),
            (Lang::ZhCn, Source::System, Preference::System)
        );
        let odd = present(json!({ "language": "klingon" }));
        assert_eq!(
            resolve_with(&odd, None, || None).preference,
            Preference::System
        );
    }

    #[test]
    fn scoped_overrides_nest_and_restore() {
        assert_eq!(scoped(Lang::En, current), Lang::En);
        scoped(Lang::En, || {
            assert_eq!(scoped(Lang::ZhCn, current), Lang::ZhCn);
            assert_eq!(current(), Lang::En);
        });
        assert_eq!(current(), Lang::ZhCn);
    }

    const SAMPLE: Text = Text::new("打开", "Open");

    #[test]
    fn texts_follow_the_current_language() {
        assert_eq!(scoped(Lang::ZhCn, || SAMPLE.get()), "打开");
        assert_eq!(scoped(Lang::En, || SAMPLE.get()), "Open");
        assert_eq!(
            scoped(Lang::En, || tr(|| "中".into(), || "en".into())),
            "en"
        );
    }

    #[test]
    fn the_cjk_check_sees_ideographs_and_fullwidth_punctuation() {
        assert!(has_cjk("任务".as_bytes()));
        assert!(has_cjk("Open（".as_bytes()));
        assert!(has_cjk("a、b".as_bytes()));
        assert!(!has_cjk("Open · Trash — “quoted” é".as_bytes()));
    }

    /// 阳性对照：`Text::new` 的检查在运行期调用时同样会触发（常量里就是编译错误）。
    #[test]
    fn text_new_rejects_bad_pairs() {
        for (zh, en) in [
            ("打开", ""),
            ("", "Open"),
            ("打开", "打开"),
            ("Open", "打开"),
            ("Open", "Open"),
        ] {
            let caught = std::panic::catch_unwind(|| Text::new(zh, en));
            assert!(caught.is_err(), "{zh:?} / {en:?} should be rejected");
        }
    }
}
