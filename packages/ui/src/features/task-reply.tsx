import { useState } from "react";
import { useT } from "../i18n/index.js";

/** 等你回复的任务：就地写一句给 Agent（ATM-T-1338）。Ctrl+Enter 发送；没发成，写的字留着。 */
export function TaskReplyForm({
  pending,
  onSend,
}: {
  pending: boolean;
  onSend: (text: string, sent: () => void) => void;
}) {
  const r = useT().tasks.drawer.reply;
  const [text, setText] = useState("");
  const ready = Boolean(text.trim()) && !pending;
  return (
    <form
      className="atm-field atm-reply-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (ready) onSend(text.trim(), () => setText(""));
      }}
    >
      <textarea
        aria-label={r.label}
        placeholder={r.label}
        maxLength={4000}
        value={text}
        onChange={(event) => setText(event.target.value)}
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
