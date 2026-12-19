import type { Messages } from "../types.js";
import type { reviewDispatch as zh } from "../zh-CN/review-dispatch.js";

export const reviewDispatch: Messages<typeof zh> = {
  title: "Automatic review",
  hostWithout: "This ATM host doesn't have review dispatch.",
  loadFailed: "Couldn't read the review dispatch settings, so they can't be shown or changed.",
  toggle: "Dispatch reviews",
  toggleHint:
    "When an agent asks for a review, ATM hands it to the reviewer and submits the verdict",
  toggling: "Switching",
  turnedOn: "Automatic review turned on",
  turnedOff: "Automatic review turned off",
  saved: "Review dispatch settings saved",
  engines: { codex: "Codex", claude: "Claude Code" },
  found: "Found",
  notFound: "Not found",
  notFoundDetail: (engine) => `The ${engine} command line wasn't found. Install it and restart ATM`,
  fields: {
    engine: "Reviewer",
    timeout: "Time limit",
    model: "Model",
    effort: "Reasoning effort",
  },
  modelDefault: { codex: "gpt-6.3-astra (default)", claude: "Claude Code default" },
  effortDefault: { codex: "xhigh (default)", claude: "Default" },
  minutes: (n) => `${n} min`,
  drawer: {
    title: "Review",
    round: (n) => `Round ${n}`,
    done: (n) => (n === 1 ? "1 round done" : `${n} rounds done`),
    state: {
      QUEUED: "Queued",
      RUNNING: "Reviewing",
      FAILED: "Dispatch failed",
      SUCCEEDED: "Submitted",
    },
  },
};
