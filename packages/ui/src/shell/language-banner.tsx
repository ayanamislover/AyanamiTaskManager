import { useState } from "react";
import { TranslateIcon as Translate } from "@phosphor-icons/react/dist/icons/Translate";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import { catalogs, useI18n } from "../i18n/index.js";

/**
 * 首次升级提示（ADR-018 第 2 节）：外壳顶部的一条横幅，不自动消失、不是模态框、也不走 toast。
 * 中英两行并列，中文那一行取自中文目录。可见与否只是这里的内存状态；持久记录只在用户操作时改：
 * 「切换为简体中文」先保存语言再记 done，关闭只记 done。挂载、显示都不写。
 */
export function LanguageNoticeBanner() {
  const { t, state, setPreference, ackNotice } = useI18n();
  const [hidden, setHidden] = useState(false);
  if (state.notice !== "pending" || hidden) return null;
  const zh = catalogs["zh-CN"].language.notice;
  const en = catalogs.en.language.notice;
  const settle = (work: () => Promise<void>) => {
    setHidden(true);
    work().catch(() => setHidden(false));
  };
  return (
    <section className="atm-language-banner" data-testid="language-banner" lang="en">
      <Translate className="atm-language-banner-icon" size={18} aria-hidden="true" />
      <div className="atm-language-banner-text">
        <span>{en.line}</span>
        <span lang="zh-CN">{zh.line}</span>
      </div>
      <button
        className="atm-button primary"
        type="button"
        lang="zh-CN"
        onClick={() =>
          settle(async () => {
            await setPreference("zh-CN");
            await ackNotice();
          })
        }
      >
        {zh.switchToChinese}
      </button>
      <button
        className="atm-button atm-icon-button"
        type="button"
        aria-label={t.language.notice.dismiss}
        title={t.language.notice.dismiss}
        onClick={() => settle(ackNotice)}
      >
        <X size={16} />
      </button>
    </section>
  );
}
