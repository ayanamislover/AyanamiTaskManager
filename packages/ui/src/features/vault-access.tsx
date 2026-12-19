import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { AtmSelect } from "../components/atm-select.js";
import { LoadingRows, MutationErrorAlert, SectionLoadError } from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { InfoTip, VAULT_QUERY_KEY } from "./vault-parts.js";

/** 「可取用的项目」（ATM-D-805）：按项目授权一次，直到撤销。放在「密钥库」面板的两列布局里，占左右各一格。 */
export function VaultAccess({ client, notify }: { client: AyanamiClient; notify: Notify }) {
  const t = useI18n().t.vault;
  const queryClient = useQueryClient();
  const projects = useQuery({ queryKey: ["projects"], queryFn: () => client.projects.list() });
  const access = useQuery({
    queryKey: [...VAULT_QUERY_KEY, "access"],
    queryFn: () => client.listVaultAccess(),
  });
  const [picked, setPicked] = useState("");
  const change = useMutation({
    mutationFn: ({ code, allow }: { code: string; allow: boolean }) =>
      client.setVaultAccess(code, allow),
    onSuccess: async (_, { allow }) => {
      if (allow) setPicked("");
      notify(allow ? t.notify.allowed : t.notify.revoked);
      await queryClient.invalidateQueries({ queryKey: VAULT_QUERY_KEY });
    },
  });
  const granted = new Set(access.data?.map((p) => p.code));
  const options = (projects.data ?? [])
    .filter((p) => !granted.has(p.code))
    .map((p) => ({ value: p.code, label: `${p.code} · ${p.name}` }));
  const value = options.some((o) => o.value === picked) ? picked : "";
  return (
    <>
      <div className="atm-form">
        <div className="atm-sync-subhead">
          <h3>{t.access.title}</h3>
          <InfoTip text={t.access.tip} />
        </div>
        <AtmSelect
          ariaLabel={t.access.pick}
          value={value}
          options={[{ value: "", label: t.access.pick }, ...options]}
          onChange={setPicked}
        />
        <div className="atm-sync-form-actions">
          <button
            className="atm-button primary"
            type="button"
            disabled={!value || change.isPending}
            onClick={() => change.mutate({ code: value, allow: true })}
          >
            {t.access.allow}
          </button>
        </div>
        <MutationErrorAlert errors={[change.error]} />
      </div>
      <div className="atm-sync-devices" data-vault-access="">
        {access.data ? (
          access.data.length ? (
            <div className="atm-list atm-scroll-list">
              {access.data.map((p) => (
                <article className="atm-row" key={p.projectId}>
                  <div>
                    <div className="atm-row-title" title={p.name}>
                      {p.name}
                    </div>
                    <div className="atm-row-sub">{p.code}</div>
                  </div>
                  <button
                    className="atm-button"
                    type="button"
                    aria-label={t.access.revoke(p.code)}
                    disabled={change.isPending}
                    onClick={() => change.mutate({ code: p.code, allow: false })}
                  >
                    {t.access.revokeShort}
                  </button>
                </article>
              ))}
            </div>
          ) : (
            <p className="atm-row-sub atm-sync-empty">{t.access.empty}</p>
          )
        ) : access.error ? (
          <SectionLoadError message={t.loadFailed} onRetry={() => void access.refetch()} />
        ) : (
          <LoadingRows count={1} />
        )}
      </div>
    </>
  );
}
