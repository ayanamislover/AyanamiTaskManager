import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, VaultProjectAccess, VaultScope } from "@ayanami-task/client";
import { KeyIcon as Key } from "@phosphor-icons/react/dist/icons/Key";
import { LoadingRows, MutationErrorAlert, SectionLoadError } from "../components/async-state.js";
import { Presence } from "../components/presence.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { InfoTip, Switch, useHasVault, VAULT_ACCESS_KEY, VAULT_QUERY_KEY } from "./vault-parts.js";
import { applyVaultChoice, usableItems, VaultScopeModal, type VaultChoice } from "./vault-scope.js";

type Project = { code: string; name: string };
type Change = { code: string; allow: boolean; choice?: VaultChoice };

/** 按项目授权（ATM-D-805、ATM-D-810）：开关、范围。项目页与密钥库页共用。 */
function useVaultAccess(client: AyanamiClient, notify: Notify) {
  const t = useI18n().t.vault;
  const queryClient = useQueryClient();
  const [editing, setEditing] = useState<Project | null>(null);
  const access = useQuery({ queryKey: VAULT_ACCESS_KEY, queryFn: () => client.listVaultAccess() });
  const change = useMutation({
    mutationFn: async ({ code, allow, choice }: Change) => {
      let scope: VaultScope | undefined;
      if (choice === "ALL") scope = { scope: choice };
      else if (choice) {
        // 以这一刻服务端的选择为底，套上用户改过的：弹窗开着时 Agent 新存进来的不会被挤掉（评审 r1 R1-5）。
        const [rows, items] = await Promise.all([
          client.listVaultAccess(),
          client.listVaultItems(),
        ]);
        const saved = rows.find((p) => p.code === code);
        scope = { scope: "SELECTED", ...applyVaultChoice(saved, choice, usableItems(items)) };
      }
      return client.setVaultAccess(code, allow, scope);
    },
    onSuccess: async (_, { allow }) => {
      setEditing(null);
      notify(allow ? t.notify.allowed : t.notify.revoked);
      await queryClient.invalidateQueries({ queryKey: VAULT_QUERY_KEY });
    },
  });
  const error = change.error;
  const row = (code: string): VaultProjectAccess | undefined =>
    access.data?.find((p) => p.code === code);
  return {
    access,
    row,
    pending: change.isPending,
    /** 弹窗开着时，错误显示在弹窗里。 */
    error: editing ? null : error,
    edit: (project: Project) => {
      change.reset();
      setEditing(project);
    },
    /** 关掉立即生效；打开时沿用上次的范围，还没选过（或选过的都删了）就先选。 */
    toggle: (project: Project, allow: boolean) => {
      const last = row(project.code);
      change.reset();
      const nothing =
        !last || (last.scope === "SELECTED" && !last.itemIds.length && !last.groups.length);
      if (allow && nothing) setEditing(project);
      else change.mutate({ code: project.code, allow });
    },
    modal: (
      <Presence present={Boolean(editing)} inertWhenClosing>
        {editing ? (
          <VaultScopeModal
            // 换一个项目就换一个弹窗：退场动画里又打开时，不沿用上一个的选择（评审 r1 R1-6）。
            key={editing.code}
            client={client}
            project={editing}
            current={row(editing.code)}
            pending={change.isPending}
            error={error}
            close={() => setEditing(null)}
            onSave={(choice) => change.mutate({ code: editing.code, allow: true, choice })}
          />
        ) : null}
      </Presence>
    ),
  };
}

/** 项目页标题行：一个开关，旁边写着范围，点它改范围。 */
export function ProjectVaultAccess({
  client,
  project,
  notify,
}: {
  client: AyanamiClient;
  project: Project;
  notify: Notify;
}) {
  const t = useI18n().t.vault;
  const vault = useVaultAccess(client, notify);
  // 宿主没有密钥库、或还没读到：不画一个状态不明的开关。
  const hasVault = useHasVault(client);
  if (!hasVault || !vault.access.data) return null;
  const row = vault.row(project.code);
  const on = row?.enabled ?? false;
  return (
    <>
      <div className="atm-vault-pill" data-on={on ? "true" : "false"}>
        <button
          type="button"
          className="atm-button"
          title={t.access.change(project.name)}
          aria-haspopup="dialog"
          onClick={() => vault.edit(project)}
        >
          <Key size={16} aria-hidden="true" />
          {t.title}
          {row && on ? <span className="atm-vault-pill-scope">{t.access.scope(row)}</span> : null}
        </button>
        <Switch
          checked={on}
          label={t.access.toggle(project.name)}
          disabled={vault.pending}
          onChange={(allow) => vault.toggle(project, allow)}
        />
      </div>
      <MutationErrorAlert errors={[vault.error]} />
      {vault.modal}
    </>
  );
}

/** 密钥库页「项目授权」：全部活动项目，加上已归档但还开着的。 */
export function VaultAccessPanel({ client, notify }: { client: AyanamiClient; notify: Notify }) {
  const t = useI18n().t.vault;
  const vault = useVaultAccess(client, notify);
  const projects = useQuery({ queryKey: ["projects"], queryFn: () => client.projects.list() });
  const error = vault.access.error ?? projects.error;
  const shown = (projects.data ?? [])
    .filter((p) => p.lifecycle === "ACTIVE" || vault.row(p.code)?.enabled)
    .sort(
      (a, b) =>
        Number(vault.row(b.code)?.enabled ?? false) - Number(vault.row(a.code)?.enabled ?? false),
    );
  return (
    <section className="atm-panel" aria-labelledby="vault-access-title" data-vault-access="">
      <div className="atm-panel-head">
        <div className="atm-vault-title">
          <h2 id="vault-access-title">{t.access.title}</h2>
          <InfoTip text={t.access.tip} />
        </div>
      </div>
      <MutationErrorAlert errors={[vault.error]} />
      {vault.access.data && projects.data ? (
        shown.length ? (
          <div className="atm-list atm-vault-list">
            {shown.map((p) => {
              const row = vault.row(p.code);
              const on = row?.enabled ?? false;
              return (
                <article className="atm-row" key={p.id} data-vault-project={p.code}>
                  <div>
                    <div className="atm-row-title" title={p.name}>
                      {p.name}
                    </div>
                    <div className="atm-row-sub">{p.code}</div>
                  </div>
                  <div className="atm-vault-row-end">
                    {row && on ? (
                      <button
                        type="button"
                        className="atm-button"
                        title={t.access.change(p.name)}
                        aria-haspopup="dialog"
                        onClick={() => vault.edit(p)}
                      >
                        {t.access.scope(row)}
                      </button>
                    ) : null}
                    <Switch
                      checked={on}
                      label={t.access.toggle(p.name)}
                      disabled={vault.pending}
                      onChange={(allow) => vault.toggle(p, allow)}
                    />
                  </div>
                </article>
              );
            })}
          </div>
        ) : (
          <p className="atm-row-sub atm-vault-empty">{t.access.empty}</p>
        )
      ) : error ? (
        <div className="atm-panel-body">
          <SectionLoadError
            message={t.loadFailed}
            onRetry={() => void Promise.all([vault.access.refetch(), projects.refetch()])}
          />
        </div>
      ) : (
        <LoadingRows count={3} />
      )}
      {vault.modal}
    </section>
  );
}
