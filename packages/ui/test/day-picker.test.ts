import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import {
  DayPicker,
  addDays,
  addMonths,
  localToday,
  monthWeeks,
} from "../src/components/day-picker.js";
import { i18nFor } from "../src/i18n/index.js";

describe("小月历的日子不带时区", () => {
  it("今天取本机的日期，不取 UTC 的", () => {
    expect(localToday(new Date(2026, 11, 24, 0, 5))).toBe("2026-12-24");
    expect(localToday(new Date(2026, 11, 24, 23, 55))).toBe("2026-12-24");
  });

  it("加天、加月跨年跨月都对，没有的那天取月底", () => {
    expect(addDays("2026-12-31", 1)).toBe("2027-01-01");
    expect(addDays("2027-03-28", 1)).toBe("2027-03-29");
    expect(addMonths("2027-01-31", 1)).toBe("2027-02-28");
    expect(addMonths("2028-01-31", 1)).toBe("2028-02-29");
    expect(addMonths("2027-01-15", -1)).toBe("2026-12-15");
  });

  it("一个月按周一开头排成整周，天数不多不少", () => {
    const weeks = monthWeeks("2027-02-10");
    expect(weeks).toHaveLength(4);
    expect(weeks[0]![0]).toBe("2027-02-01");
    const august = monthWeeks("2027-08-01");
    expect(august[0]).toEqual([null, null, null, null, null, null, "2027-08-01"]);
    expect(august.every((week) => week.length === 7)).toBe(true);
    expect(august.flat().filter(Boolean)).toHaveLength(31);
  });

  it("中英文都按那一天显示，不是今年的带年份", () => {
    const [zh, en] = [i18nFor("zh-CN").format, i18nFor("en").format];
    const year = new Date().getFullYear();
    expect([zh.day(`${year}-03-02`), en.day(`${year}-03-02`)]).toEqual(["3月2日", "Mar 2"]);
    expect([zh.day("2031-01-02"), en.day("2031-01-02")]).toEqual(["2031年1月2日", "Jan 2, 2031"]);
    expect([zh.month("2031-01-01"), en.month("2031-01-31")]).toEqual(["2031年1月", "January 2031"]);
  });
});

describe("小月历", () => {
  const html = (value: string | null, min: string) =>
    renderToStaticMarkup(createElement(DayPicker, { value, min, onChange: () => {} }));
  const cells = (markup: string) => markup.match(/<button[^>]*role="gridcell"[^>]*>/g) ?? [];

  it("只有一格能用 Tab 停到：选中的那天，没选就是最早能选的一天", () => {
    for (const [value, stop] of [
      ["2031-01-20", "2031年1月20日"],
      [null, "2031年1月10日"],
    ] as const) {
      const stops = cells(html(value, "2031-01-10")).filter((cell) =>
        cell.includes('tabindex="0"'),
      );
      expect(stops).toHaveLength(1);
      expect(stops[0]).toContain(stop);
    }
  });

  it("最早能选的一天之前都点不了，也翻不到更早的月", () => {
    const markup = html(null, "2031-01-10");
    expect(cells(markup).filter((cell) => cell.includes("disabled"))).toHaveLength(9);
    expect(markup).toMatch(/aria-label="上个月" disabled=""/);
    expect(markup).not.toMatch(/aria-label="下个月" disabled=""/);
  });
});
