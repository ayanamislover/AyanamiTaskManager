import { useState, type FormEvent } from "react";
import type { AyanamiClient, VaultItemView } from "@ayanami-task/client";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import { AtmSelect } from "../components/atm-select.js";
import { MutationErrorAlert } from "../components/async-state.js";
import type { PresenceRootProps } from "../components/presence.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useI18n } from "../i18n/index.js";
import { InfoTip, VAULT_GROUP_MAX } from "./vault-parts.js";

const NEW_GROUP = "new";

/**
 * 新建或编辑一个密钥。值只经过这一次调用：不经 react-query 的 mutation——它会把请求参数（含值）留在 mutation 缓存里
 * 好几分钟（评审 R1-4）。编辑时值留空就是不变；只换了分组时不产生新的历史。
 */
export function VaultEditor({
  client,
  item,
  groups,
  initialGroup,
  close,
  onSaved,
  ...presenceRootProps
}: {
  client: AyanamiClient;
  /** 编辑哪一个；新建时没有。 */
  item: VaultItemView | undefined;
  groups: string[];
  initialGroup: string;
  close: () => void;
  onSaved: () => void;
} & PresenceRootProps) {
  const { t: all } = useI18n();
  const t = all.vault;
  const dialogRef = useDialogAccessibility(close, presenceRootProps["data-presence"] !== "closing");
  const [name, setName] = useState(item?.name ?? "");
  const [value, setValue] = useState("");
  // 选中的已有分组（带前缀，免得与「新分组」「未分组」撞上）。
  const [choice, setChoice] = useState(`=${item?.group ?? initialGroup}`);
  const [newGroup, setNewGroup] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const group = (choice === NEW_GROUP ? newGroup : choice.slice(1)).trim();
  const ready = Boolean(name.trim() && (item || value));
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!ready || saving) return;
    setSaving(true);
    setError(null);
    try {
      const wanted = name.trim();
      if (!item) {
        await client.createVaultItem({ name: wanted, kind: "env", value, group });
      } else if (wanted !== item.name || value) {
        await client.updateVaultItem(item.id, {
          version: item.version,
          name: wanted,
          group,
          ...(value ? { value } : {}),
        });
      } else if (group !== (item.group ?? "")) {
        await client.setVaultGroup([item.id], group);
      }
    } catch (caught) {
      setError(caught);
      setSaving(false);
      return;
    }
    onSaved();
  };
  return (
    <div {...presenceRootProps} className="atm-modal-backdrop">
      <section
        ref={dialogRef}
        className="atm-modal atm-vault-editor"
        role="dialog"
        aria-modal="true"
        aria-labelledby="vault-editor-title"
        tabIndex={-1}
      >
        <header className="atm-modal-head">
          <div className="atm-vault-title">
            <h2 id="vault-editor-title">{item ? t.editor.edit : t.editor.create}</h2>
            <InfoTip text={t.editor.tip} />
          </div>
          <button
            type="button"
            className="atm-button atm-icon-button"
            onClick={close}
            aria-label={all.common.close}
          >
            <X size={17} />
          </button>
        </header>
        <form className="atm-dialog-form" noValidate onSubmit={(event) => void submit(event)}>
          {/* 保存途中锁住：这时再改的内容会随弹窗关掉而丢（评审 r1 R1-7）。 */}
          <fieldset className="atm-dialog-form" disabled={saving}>
            <div className="atm-modal-body atm-form">
              <div className="atm-field">
                <label htmlFor="vault-item-name">{t.editor.name}</label>
                <input
                  id="vault-item-name"
                  data-dialog-autofocus=""
                  autoComplete="off"
                  spellCheck={false}
                  placeholder={t.editor.namePlaceholder}
                  value={name}
                  onChange={(event) => setName(event.target.value)}
                />
              </div>
              {item?.binary ? null : (
                <div className="atm-field">
                  <label htmlFor="vault-item-value">{t.editor.value}</label>
                  {/* 多行的密钥（SSH 私钥）要保得住换行，所以是文本域；内容用圆点遮住，
                    同密码框一样复制不出去。 */}
                  <textarea
                    id="vault-item-value"
                    className="atm-vault-secret"
                    autoComplete="off"
                    spellCheck={false}
                    rows={3}
                    placeholder={item ? t.editor.unchanged : ""}
                    value={value}
                    onChange={(event) => setValue(event.target.value)}
                    onCopy={(event) => event.preventDefault()}
                    onCut={(event) => event.preventDefault()}
                  />
                </div>
              )}
              <div className="atm-field">
                <label htmlFor="vault-item-group">{t.groups.label}</label>
                <AtmSelect
                  id="vault-item-group"
                  ariaLabel={t.groups.label}
                  value={choice}
                  options={[
                    { value: "=", label: t.groups.none },
                    ...groups.map((g) => ({ value: `=${g}`, label: g })),
                    { value: NEW_GROUP, label: t.groups.create },
                  ]}
                  onChange={setChoice}
                />
              </div>
              {choice === NEW_GROUP ? (
                <div className="atm-field">
                  <label htmlFor="vault-item-new-group">{t.groups.name}</label>
                  <input
                    id="vault-item-new-group"
                    maxLength={VAULT_GROUP_MAX}
                    autoComplete="off"
                    value={newGroup}
                    onChange={(event) => setNewGroup(event.target.value)}
                  />
                </div>
              ) : null}
              <MutationErrorAlert errors={[error]} />
            </div>
          </fieldset>
          <footer className="atm-modal-foot">
            <button type="button" className="atm-button" onClick={close}>
              {all.common.cancel}
            </button>
            <button type="submit" className="atm-button primary" disabled={!ready || saving}>
              {saving ? t.editor.saving : t.editor.save}
            </button>
          </footer>
        </form>
      </section>
    </div>
  );
}
