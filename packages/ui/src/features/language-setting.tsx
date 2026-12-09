import { InfoIcon as Info } from "@phosphor-icons/react/dist/icons/Info";
import { AtmSelect } from "../components/atm-select.js";
import type { Notify } from "../contracts.js";
import { LANGUAGE_NAMES, useI18n, type LanguagePreference } from "../i18n/index.js";

/**
 * 设置页「维护与 Windows」里的语言选择（ADR-018 第 2 节）：跟随系统 / 简体中文 / English。
 * 语言名用本名不翻译；选中即保存、即刻生效。`ATM_LANG` 钉住时照样保存，旁边的 info 图标说明为什么没变。
 */
export function LanguageSetting({ notify }: { notify: Notify }) {
  const { t, state, setPreference, errorText } = useI18n();
  const options: Array<{ value: LanguagePreference; label: string }> = [
    { value: "system", label: t.language.followSystem },
    { value: "zh-CN", label: LANGUAGE_NAMES["zh-CN"] },
    { value: "en", label: LANGUAGE_NAMES.en },
  ];
  return (
    <div className="atm-row atm-language-setting" data-testid="language-setting">
      <div className="atm-language-setting-title">
        <span className="atm-row-title">{t.language.label}</span>
        {state.source === "env" ? (
          <span
            className="atm-info-tip"
            role="img"
            aria-label={t.language.envPinned}
            title={t.language.envPinned}
          >
            <Info size={15} aria-hidden="true" />
          </span>
        ) : null}
      </div>
      <AtmSelect
        id="atm-language"
        className="medium"
        ariaLabel={t.language.label}
        value={state.preference}
        options={options}
        onChange={(value) => {
          setPreference(value as LanguagePreference).catch((error: unknown) =>
            notify(errorText(error)),
          );
        }}
      />
    </div>
  );
}
