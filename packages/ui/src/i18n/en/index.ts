import type { Catalog } from "../catalog.js";
import { agents } from "./agents.js";
import { common } from "./common.js";
import { data } from "./data.js";
import { deskSync } from "./desk-sync.js";
import { dispatch } from "./dispatch.js";
import { reviewDispatch } from "./review-dispatch.js";
import { errors } from "./errors.js";
import { knowledge } from "./knowledge.js";
import { language } from "./language.js";
import { mobileSync } from "./mobile-sync.js";
import { overview } from "./overview.js";
import { project } from "./project.js";
import { projects } from "./projects.js";
import { reconcile } from "./reconcile.js";
import { records } from "./records.js";
import { settings } from "./settings.js";
import { shell } from "./shell.js";
import { status } from "./status.js";
import { tasks } from "./tasks.js";
import { timeline } from "./timeline.js";
import { vault } from "./vault.js";

export const en: Catalog = {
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
