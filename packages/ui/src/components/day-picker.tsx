import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { CaretLeftIcon as CaretLeft } from "@phosphor-icons/react/dist/icons/CaretLeft";
import { CaretRightIcon as CaretRight } from "@phosphor-icons/react/dist/icons/CaretRight";
import { useI18n } from "../i18n/index.js";

/**
 * 选一个日子的小月历。日子一律是 `YYYY-MM-DD` 文本，只说「哪一天」、不带时区：
 * 推算和显示都按 UTC，只有「今天」取本机的，所以在哪个时区看都是同一天。
 */
const DAY = 86_400_000;

const parts = (day: string) => day.split("-").map(Number) as [number, number, number];
const at = (day: string) => {
  const [year, month, date] = parts(day);
  return Date.UTC(year, month - 1, date);
};
const dayAt = (time: number) => new Date(time).toISOString().slice(0, 10);

export function localToday(now = new Date()): string {
  return dayAt(Date.UTC(now.getFullYear(), now.getMonth(), now.getDate()));
}

export const addDays = (day: string, count: number) => dayAt(at(day) + count * DAY);

/** 往后 `count` 个月的同一天；那个月没有这一天就取月底。 */
export function addMonths(day: string, count: number): string {
  const [year, month, date] = parts(day);
  const last = new Date(Date.UTC(year, month + count, 0)).getUTCDate();
  return dayAt(Date.UTC(year, month - 1 + count, Math.min(date, last)));
}

/** `day` 所在的月，按周一开头排成整周；不属于这个月的格子是 null。 */
export function monthWeeks(day: string): Array<Array<string | null>> {
  const [year, month] = parts(day);
  const first = Date.UTC(year, month - 1, 1);
  const lead = (new Date(first).getUTCDay() + 6) % 7;
  const count = new Date(Date.UTC(year, month, 0)).getUTCDate();
  const cells = [
    ...Array<null>(lead).fill(null),
    ...Array.from({ length: count }, (_, index) => dayAt(first + index * DAY)),
  ];
  while (cells.length % 7) cells.push(null);
  return Array.from({ length: cells.length / 7 }, (_, week) => cells.slice(week * 7, week * 7 + 7));
}

export function DayPicker({
  value,
  min,
  onChange,
}: {
  value: string | null;
  /** 最早能选的一天。 */
  min: string;
  /** 再点一次选中的那天是取消选择。 */
  onChange: (day: string | null) => void;
}) {
  const { t, format } = useI18n();
  // 键盘停在哪天；翻月也是挪它。
  const [cursor, setCursor] = useState(value ?? min);
  const follow = useRef(false);
  const cell = useRef<HTMLButtonElement>(null);
  const weeks = monthWeeks(cursor);
  const move = (day: string) => setCursor(day < min ? min : day);
  useEffect(() => {
    if (follow.current) cell.current?.focus();
    follow.current = false;
  }, [cursor]);

  const onKeyDown = (event: KeyboardEvent) => {
    const weekday = (new Date(at(cursor)).getUTCDay() + 6) % 7;
    const to = {
      ArrowLeft: () => addDays(cursor, -1),
      ArrowRight: () => addDays(cursor, 1),
      ArrowUp: () => addDays(cursor, -7),
      ArrowDown: () => addDays(cursor, 7),
      Home: () => addDays(cursor, -weekday),
      End: () => addDays(cursor, 6 - weekday),
      PageUp: () => addMonths(cursor, -1),
      PageDown: () => addMonths(cursor, 1),
    }[event.key];
    if (!to) return;
    event.preventDefault();
    follow.current = true;
    move(to());
  };

  return (
    <div className="atm-day-picker">
      <div className="atm-day-picker-head">
        <button
          type="button"
          className="atm-button atm-icon-button"
          aria-label={t.common.dayPicker.previousMonth}
          disabled={cursor.slice(0, 7) <= min.slice(0, 7)}
          onClick={() => move(addMonths(cursor, -1))}
        >
          <CaretLeft size={16} aria-hidden="true" />
        </button>
        <strong aria-live="polite">{format.month(cursor)}</strong>
        <button
          type="button"
          className="atm-button atm-icon-button"
          aria-label={t.common.dayPicker.nextMonth}
          onClick={() => move(addMonths(cursor, 1))}
        >
          <CaretRight size={16} aria-hidden="true" />
        </button>
      </div>
      <div
        className="atm-day-picker-grid"
        role="grid"
        aria-label={format.month(cursor)}
        onKeyDown={onKeyDown}
      >
        <div role="row">
          {/* 2024-01-01 是周一。 */}
          {Array.from({ length: 7 }, (_, index) => addDays("2024-01-01", index)).map((day) => (
            <span key={day} role="columnheader">
              {format.weekday(day)}
            </span>
          ))}
        </div>
        {weeks.map((week, index) => (
          <div role="row" key={index}>
            {week.map((day, column) =>
              day ? (
                <button
                  type="button"
                  role="gridcell"
                  key={day}
                  ref={day === cursor ? cell : undefined}
                  tabIndex={day === cursor ? 0 : -1}
                  aria-label={format.fullDay(day)}
                  aria-selected={day === value}
                  disabled={day < min}
                  onClick={() => {
                    setCursor(day);
                    onChange(day === value ? null : day);
                  }}
                >
                  {Number(day.slice(8))}
                </button>
              ) : (
                <span key={`blank-${column}`} role="gridcell" />
              ),
            )}
          </div>
        ))}
      </div>
    </div>
  );
}
