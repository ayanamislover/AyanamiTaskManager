import { DownloadSimpleIcon as Download } from "@phosphor-icons/react/dist/icons/DownloadSimple";
import { FileArrowUpIcon as FileArrowUp } from "@phosphor-icons/react/dist/icons/FileArrowUp";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import { PageHead } from "../components/async-state.js";
import { useT } from "../i18n/index.js";
import { exportMarkdown, type KnowledgeForm } from "./knowledge-support.js";

export function KnowledgeActions({
  form,
  pending,
  onCreate,
  onImport,
}: {
  form: KnowledgeForm;
  pending: boolean;
  onCreate: () => void;
  onImport: (file: File) => void | Promise<void>;
}) {
  const t = useT().knowledge;
  return (
    <PageHead
      title={t.title}
      description={t.description}
      actions={
        <>
          <button
            className="atm-button primary"
            type="button"
            disabled={pending}
            onClick={onCreate}
          >
            <Plus size={16} />
            {t.actions.create}
          </button>
          <label
            className="atm-button atm-knowledge-import-button"
            title={t.actions.importTitle}
            aria-disabled={pending}
          >
            <FileArrowUp size={16} />
            {t.actions.import}
            <input
              type="file"
              accept=".md,.markdown,.txt,text/markdown,text/plain"
              className="atm-visually-hidden"
              disabled={pending}
              onChange={(event) => {
                const file = event.target.files?.[0];
                if (file) void onImport(file);
                event.currentTarget.value = "";
              }}
            />
          </label>
          <button
            className="atm-button"
            type="button"
            disabled={!form.title.trim() || !form.bodyMarkdown || pending}
            onClick={() => exportMarkdown(form)}
          >
            <Download size={16} />
            {t.actions.export}
          </button>
        </>
      }
    />
  );
}
