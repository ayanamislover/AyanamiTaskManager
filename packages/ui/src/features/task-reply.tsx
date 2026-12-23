import { useState } from "react";
import { useT } from "../i18n/index.js";

/**
 * 等你回复的任务：就地写一句给 Agent（ATM-T-1338）。Ctrl+Enter 发送；没发成，写的字留着。
 * 答的是动笔时看到的那个问题：期间 Agent 换了问题，服务端会拒绝并说出新问题，看过之后再发才算答新的。
 */
export function TaskReplyForm({
  question,
  pending,
  onSend,
}: {
  question: string;
  pending: boolean;
  onSend: (
    text: string,
    question: string,
    settle: { onSuccess: () => void; onError: () => void },
  ) => void;
}) {
  const r = useT().tasks.drawer.reply;
  const [text, setText] = useState("");
  const [answering, setAnswering] = useState<string | null>(null);
  const ready = Boolean(text.trim()) && !pending;
  return (
    <form
      className="atm-field atm-reply-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (ready)
          onSend(text.trim(), answering ?? question, {
            onSuccess: () => setText(""),
            onError: () => setAnswering(null),
          });
      }}
    >
      <textarea
        aria-label={r.label}
        placeholder={r.label}
        maxLength={4000}
        value={text}
        onChange={(event) => {
          setText(event.target.value);
          setAnswering((before) => (event.target.value ? (before ?? question) : null));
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
