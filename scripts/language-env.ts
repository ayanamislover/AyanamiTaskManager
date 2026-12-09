/**
 * 拉起 `AyanamiTaskManager.exe`、`atm-setup.exe`、`atm.exe` 的环境一律显式写入 `ATM_LANG`（ADR-018 第 6 节）：
 * 值来自脚本参数，默认 `zh-CN`，从不继承父进程的值——开发机上用户可能自己设了它，既有的验证链按中文文字定位。
 * `apps/desktop/test/script-language-env.test.ts` 扫描 `scripts/*.ts`，漏了就红。
 */

export type ScriptLanguage = "zh-CN" | "en";

export const LANGUAGE_VARIABLE = "ATM_LANG";

/**
 * 去掉继承来的 `ATM_LANG`（Windows 的变量名不分大小写，按大写比较），再写入这次要的语言。
 * `"user"` 只去掉、不写入：装到用户自己机器上的真实安装（release-and-install）要跟随用户自己的偏好，
 * 钉住会让设置页显示「被 ATM_LANG 固定」，直到下次重启。
 */
export function withLanguage<V extends string | undefined>(
  env: Readonly<Record<string, V>>,
  language: ScriptLanguage | "user" = "zh-CN",
): Record<string, V | ScriptLanguage> {
  const kept: Record<string, V | ScriptLanguage> = Object.fromEntries(
    Object.entries(env).filter(([key]) => key.toUpperCase() !== LANGUAGE_VARIABLE),
  );
  if (language !== "user") kept[LANGUAGE_VARIABLE] = language;
  return kept;
}

/** 脚本参数里的 `--lang <zh-CN|en>`；没有就是中文。认不得的值直接报错，不静默退回中文。 */
export function languageArg(argv: readonly string[] = process.argv.slice(2)): ScriptLanguage {
  const index = argv.indexOf("--lang");
  if (index < 0) return "zh-CN";
  const value = argv[index + 1];
  if (value === "zh-CN" || value === "en") return value;
  throw new Error(`--lang must be zh-CN or en, got ${String(value)}`);
}
