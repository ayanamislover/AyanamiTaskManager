import { useState } from "react";
import { errorInfo, useT } from "../i18n/index.js";

/** 没发出去的回复：写了什么，答的是动笔时屏上的哪个问题。 */
export type ReplyDraft = { task: string; text: string; question: string };

/** 草稿放在抽屉里：详情刷新、Agent 自己接着做了，都不会把它带走。 */
export function useReplyDraft(task: string) {
  const [draft, setDraft] = useState<ReplyDraft | null>(null);
  return [draft?.task === task ? draft : null, setDraft] as const;
}

/**
 * 等你回复的任务：就地写一句给 Agent（ATM-T-1338）。Ctrl+Enter 发送；没发成，写的字留着。
 * 期间 Agent 换了问题，服务端会拒绝并说出新问题，看过之后再发才算答新的；别的失败不改答的是哪一句。
 */
export function TaskReplyForm({
  task,
  question,
  draft,
  onDraft,
  pending,
  onSend,
}: {
  task: string;
  question: string;
  draft: ReplyDraft | null;
  onDraft: (draft: ReplyDraft | null) => void;
  pending: boolean;
  onSend: (
    draft: ReplyDraft,
    settle: { onSuccess: () => void; onError: (error: unknown) => void },
  ) => void;
}) {
  const r = useT().tasks.drawer.reply;
  const ready = Boolean(draft?.text.trim()) && !pending;
  return (
    <form
      className="atm-field atm-reply-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (!draft || !ready) return;
        onSend(draft, {
          onSuccess: () => onDraft(null),
          onError: (error) => {
            const asked = errorInfo(error).details?.waiting_for;
            if (typeof asked === "string") onDraft({ ...draft, question: asked });
          },
        });
      }}
    >
      <textarea
        aria-label={r.label}
        placeholder={r.label}
        maxLength={4000}
        // 发送途中再改的字会被结果盖掉，先不让改。
        readOnly={pending}
        value={draft?.text ?? ""}
        onChange={(event) => {
          const text = event.target.value;
          onDraft(text ? { task, text, question: draft?.question ?? question } : null);
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter" && (event.ctrlKey || event.metaKey))
            event.currentTarget.form?.requestSubmit();
        }}
      />
      <div className="atm-actions">
        <button type="submit" className="atm-button primary" disabled={!ready}>
          {r.send}
        </button>
      </div>
    </form>
  );
}
