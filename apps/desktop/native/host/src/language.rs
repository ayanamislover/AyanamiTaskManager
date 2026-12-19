//! Interface language in the host (ADR-018 §2): the first-run preference file written before
//! the runtime boots, the process-wide current language, the notice decided at the first
//! `Serving`, and the `{ preference, resolved, source, notice }` state the renderer reads.

use std::path::Path;

use atm_locale::{FirstRun, LanguageNotice, Preference, Resolved};
use serde_json::{Value, json};

/// What the host holds after start: the resolution and the notice record (if the file is readable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language {
    pub resolved: Resolved,
    pub notice: Option<LanguageNotice>,
}

impl Language {
    /// The bridge shape (`LanguageState` in packages/ui/src/i18n/types.ts).
    pub fn state(&self) -> Value {
        let mut state = json!({
            "preference": self.resolved.preference.tag(),
            "resolved": self.resolved.lang.tag(),
            "source": self.resolved.source.tag(),
        });
        if let Some(notice) = self.notice {
            state["notice"] = json!(notice.tag());
        }
        state
    }
}

/// The smoke build lets a test pick the "Windows display language" (ADR-018 §2 acceptance of the
/// upgrade notice needs an English system language on any machine). Production builds always ask
/// Windows.
#[cfg(feature = "smoke")]
pub const SMOKE_SYSTEM_LANGUAGE: &str = "ATM_SMOKE_SYSTEM_LANGUAGE";

fn system_language() -> Option<String> {
    #[cfg(feature = "smoke")]
    if let Some(tag) = std::env::var_os(SMOKE_SYSTEM_LANGUAGE) {
        return Some(tag.to_string_lossy().into_owned());
    }
    atm_locale::system_language()
}

/// `atm_locale::resolve` with the host's system-language source.
fn resolve(n: &Path) -> Resolved {
    let env = std::env::var(atm_locale::ENV_VAR).ok();
    atm_locale::resolve_with(&atm_locale::read_prefs(n), env.as_deref(), system_language)
}

/// Before admission (every instance, the headless entries too): resolve read-only and set the
/// process-wide language, so a refusal dialog is already in it. Writes nothing; the primary
/// instance's [`start`] resolves again after the first-run file.
pub fn preview(n: &Path) {
    atm_locale::set_current(resolve(n).lang);
}

/// Step one, before the runtime boots: write the preference file if there is none (with
/// `hadData` read from `N` without side effects), then resolve once and set the process-wide
/// language. Only the primary instance calls this.
pub fn start(n: &Path) -> Language {
    match atm_locale::first_run(n, || {
        atm_store::publication::had_data(&atm_store::publication::Layout::new(n))
    }) {
        Ok(FirstRun::Written { had_data }) => crate::log(
            n,
            &format!("language preferences created (hadData {had_data})"),
        ),
        Ok(FirstRun::Existing) => {}
        Ok(FirstRun::Unreadable) => crate::log(
            n,
            "language preferences unreadable: following the system language, not overwriting",
        ),
        Err(error) => crate::log(n, &format!("language preferences not written: {error}")),
    }
    if let Some(value) = std::env::var_os(atm_locale::ENV_VAR)
        && atm_locale::Lang::parse(&value.to_string_lossy()).is_none()
    {
        crate::log(n, &format!("{} ignored: {value:?}", atm_locale::ENV_VAR));
    }
    let resolved = resolve(n);
    atm_locale::set_current(resolved.lang);
    crate::log(
        n,
        &format!(
            "language {} ({}, preference {})",
            resolved.lang.tag(),
            resolved.source.tag(),
            resolved.preference.tag()
        ),
    );
    Language {
        resolved,
        notice: atm_locale::current_notice(n),
    }
}

/// Step two, at every entry into `Serving` (only `undecided` changes, once).
pub fn settle(n: &Path, language: &mut Language) {
    if language.notice != Some(LanguageNotice::Undecided) {
        return;
    }
    let converted =
        match atm_store::publication::read_manifest(&atm_store::publication::Layout::new(n)) {
            atm_store::publication::ManifestState::Present(m) => m.source_root.is_some(),
            _ => false,
        };
    match atm_locale::settle_notice(n, language.resolved, converted) {
        Ok(notice) => {
            crate::log(
                n,
                &format!(
                    "language notice {}",
                    notice.map(LanguageNotice::tag).unwrap_or("absent")
                ),
            );
            language.notice = notice;
        }
        Err(error) => crate::log(n, &format!("language notice not saved: {error}")),
    }
}

/// `setLanguage(preference)`: save, re-resolve, set the process-wide language.
pub fn choose(n: &Path, language: &mut Language, preference: Preference) -> Result<(), String> {
    atm_locale::update_prefs(n, |prefs| prefs.set_preference(preference))
        .map_err(|error| error.to_string())?;
    language.resolved = resolve(n);
    atm_locale::set_current(language.resolved.lang);
    Ok(())
}

/// `ackLanguageNotice()`: the user dismissed the banner or switched to Chinese.
pub fn acknowledge(n: &Path, language: &mut Language) -> Result<(), String> {
    language.notice = atm_locale::acknowledge_notice(n).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use atm_locale::{Lang, Source};

    #[test]
    fn the_state_has_the_renderer_shape() {
        let language = Language {
            resolved: Resolved {
                preference: Preference::System,
                lang: Lang::En,
                source: Source::Env,
            },
            notice: Some(LanguageNotice::Pending),
        };
        assert_eq!(
            language.state(),
            json!({ "preference": "system", "resolved": "en", "source": "env", "notice": "pending" })
        );
        let unknown = Language {
            notice: None,
            ..language
        };
        assert!(unknown.state().get("notice").is_none());
    }
}
