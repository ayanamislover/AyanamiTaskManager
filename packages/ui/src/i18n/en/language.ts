import type { Messages } from "../types.js";
import type { language as zh } from "../zh-CN/language.js";

export const language: Messages<typeof zh> = {
  label: "Interface language",
  followSystem: "System",
  envPinned:
    "Pinned by the ATM_LANG environment variable. Your choice is saved and takes effect once ATM_LANG is removed.",
  notice: {
    line: "The interface now follows your Windows display language.",
    switchToChinese: "Switch to Simplified Chinese",
    dismiss: "Dismiss",
  },
};
