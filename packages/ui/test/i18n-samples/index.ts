import type { zhCN } from "../../src/i18n/catalog.js";
import type { SamplesOf } from "../../src/i18n/types.js";
import { samples as common } from "./common.js";
import { samples as status } from "./status.js";
import { samples as language } from "./language.js";
import { samples as errors } from "./errors.js";
import { samples as shell } from "./shell.js";
import { samples as overview } from "./overview.js";
import { samples as projects } from "./projects.js";
import { samples as project } from "./project.js";
import { samples as tasks } from "./tasks.js";
import { samples as records } from "./records.js";
import { samples as timeline } from "./timeline.js";
import { samples as reconcile } from "./reconcile.js";
import { samples as knowledge } from "./knowledge.js";
import { samples as agents } from "./agents.js";
import { samples as settings } from "./settings.js";
import { samples as data } from "./data.js";
import { samples as mobileSync } from "./mobile-sync.js";
import { samples as deskSync } from "./desk-sync.js";
import { samples as dispatch } from "./dispatch.js";
import { samples as vault } from "./vault.js";
import { samples as reviewDispatch } from "./review-dispatch.js";

type Zh = typeof zhCN;

/** 全部命名空间的样例表（ADR-018 第 5 节「中英目录一致」）。每个命名空间一个文件，并行批次各改各的。 */
export const samples: {
  [K in keyof Zh]: SamplesOf<K extends "errors" ? Omit<Zh[K], "code"> : Zh[K]>;
} = {
  common,
  status,
  language,
  errors,
  shell,
  overview,
  projects,
  project,
  tasks,
  records,
  timeline,
  reconcile,
  knowledge,
  agents,
  settings,
  data,
  mobileSync,
  deskSync,
  dispatch,
  vault,
  reviewDispatch,
};
