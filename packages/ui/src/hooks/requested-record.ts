import { useEffect, useRef } from "react";

/**
 * 「打开这个项目的某条记录」的全局命令（搜索面板点中记录）。
 *
 * 要去的项目页多半还没挂载：先把目标记下，目标项目的页面挂上来时自己取走；已经在这个项目里时，
 * 事件让它马上取。取走即清，之后再进这个项目不会又跳过去。
 */
const EVENT = "atm:show-project-record";

let waiting: { project: string; key: string } | null = null;

export function requestProjectRecord(project: string, key: string): void {
  waiting = { project, key };
  window.dispatchEvent(new Event(EVENT));
}

export function takeRequestedRecord(project: string): string | null {
  if (waiting?.project !== project) return null;
  const { key } = waiting;
  waiting = null;
  return key;
}

export function useRequestedRecord(project: string, show: (key: string) => void): void {
  const showRef = useRef(show);
  showRef.current = show;
  useEffect(() => {
    const take = () => {
      const key = takeRequestedRecord(project);
      if (key) showRef.current(key);
    };
    take();
    window.addEventListener(EVENT, take);
    return () => window.removeEventListener(EVENT, take);
  }, [project]);
}
