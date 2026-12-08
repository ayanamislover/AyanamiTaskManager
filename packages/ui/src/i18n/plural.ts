const rules = new Intl.PluralRules("en");

/** 英文复数：`#` 换成数字。中文条目直接写模板字符串，不调它。 */
export function plural(count: number, forms: { one: string; other: string }): string {
  const form = rules.select(count) === "one" ? forms.one : forms.other;
  return form.replaceAll("#", String(count));
}
