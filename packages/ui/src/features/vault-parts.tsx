import { InfoIcon as Info } from "@phosphor-icons/react/dist/icons/Info";

export const VAULT_QUERY_KEY = ["vault"] as const;

/** 标题旁的补充说明：info 图标加悬停提示。 */
export function InfoTip({ text }: { text: string }) {
  return (
    <span className="atm-info-tip" role="img" aria-label={text} title={text}>
      <Info size={15} aria-hidden="true" />
    </span>
  );
}
