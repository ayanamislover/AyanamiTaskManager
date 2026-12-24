import type { Catalog } from "./catalog.js";
import type { Lang } from "./types.js";

/** `Intl` 用的区域：中文 `zh-CN`；英文 `en-US`，统一 24 小时制（ADR-018 第 1 节）。 */
export function intlLocale(lang: Lang): string {
  return lang === "zh-CN" ? "zh-CN" : "en-US";
}

export type Format = {
  /** 月、日、时、分：中文 `12/8 14:05`，英文 `Dec 8, 14:05`。没有值时是「暂无」。 */
  time: (value?: string | null) => string;
  /** 带日期与秒的完整时间（诊断、桥进程观测）。 */
  dateTime: (value: string | number | Date) => string;
  /** `YYYY-MM-DD`：`1月2日`、`Jan 2`；不是今年的带上年份。日子不带时区，按 UTC 显示才不会差一天。 */
  day: (value: string) => string;
  /** 带年份与星期，给读屏用。 */
  fullDay: (value: string) => string;
  /** 那天所在的月：`2027年1月`、`January 2027`。 */
  month: (value: string) => string;
  /** 星期的一个字：`一`、`M`。 */
  weekday: (value: string) => string;
  number: (value: number) => string;
  /** 距今多久：`Intl.RelativeTimeFormat`，不足一分钟是「刚刚 / now」。 */
  relative: (seconds: number) => string;
};

export function createFormat(lang: Lang, t: Catalog): Format {
  const locale = intlLocale(lang);
  const time = new Intl.DateTimeFormat(locale, {
    month: lang === "zh-CN" ? "numeric" : "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  const dateTime = new Intl.DateTimeFormat(locale, {
    year: "numeric",
    month: lang === "zh-CN" ? "numeric" : "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hourCycle: "h23",
  });
  const plain = (options: Intl.DateTimeFormatOptions) => {
    const formatter = new Intl.DateTimeFormat(locale, { ...options, timeZone: "UTC" });
    return (value: string) => {
      const [year, month, day] = value.split("-").map(Number);
      const time = Date.UTC(year!, month! - 1, day);
      return Number.isNaN(time) ? value : formatter.format(time);
    };
  };
  const month = lang === "zh-CN" ? "long" : "short";
  const day = plain({ month, day: "numeric" });
  const dayWithYear = plain({ year: "numeric", month, day: "numeric" });
  const number = new Intl.NumberFormat(locale);
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  return {
    time: (value) => {
      if (!value) return t.common.none;
      const date = new Date(value);
      return Number.isNaN(date.valueOf()) ? value : time.format(date);
    },
    dateTime: (value) => {
      const date = value instanceof Date ? value : new Date(value);
      return Number.isNaN(date.valueOf()) ? String(value) : dateTime.format(date);
    },
    day: (value) =>
      value.startsWith(`${new Date().getFullYear()}-`) ? day(value) : dayWithYear(value),
    fullDay: plain({ year: "numeric", month: "long", day: "numeric", weekday: "long" }),
    month: plain({ year: "numeric", month: "long" }),
    weekday: plain({ weekday: "narrow" }),
    number: (value) => number.format(value),
    relative: (seconds) => {
      const s = Math.max(0, Math.round(seconds));
      if (s < 60) return relative.format(0, "second");
      if (s < 3600) return relative.format(-Math.floor(s / 60), "minute");
      if (s < 86_400) return relative.format(-Math.floor(s / 3600), "hour");
      return relative.format(-Math.floor(s / 86_400), "day");
    },
  };
}
