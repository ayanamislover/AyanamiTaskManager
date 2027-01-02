/**
 * 随包的 Agent 文档写的是 Windows 上的位置与命令名；放进 Mac 包之前换成 Mac 上真有的（ADR-021 第 5 节）。
 * 源文件只留一份，Windows 包里的一个字都不变。
 */

export const MAC_APP = "/Applications/AyanamiTaskManager.app";
const EXECUTABLES = `${MAC_APP}/Contents/MacOS`;
const SUPPORT = "~/Library/Application Support";
const FOLDERS: Record<string, string> = {
  LOCALAPPDATA: SUPPORT,
  APPDATA: SUPPORT,
  USERPROFILE: "~",
};

/** 整句或整段换：里面说的是 Windows 才有的东西。先于下面的通用规则。 */
const PHRASES: ReadonlyArray<readonly [string | RegExp, string]> = [
  [
    "（安装目录的 `app-<版本>\\resources\\atm.exe`，更新后会变，以最新的回执为准；路径带引号时，PowerShell 里前面加 `&`）",
    "",
  ],
  // 命令示例里的占位符：Mac 上就是这一个位置，写成能照抄的。
  ["<atm.exe>", `${EXECUTABLES}/atm`],
  [" 的完整展开（JSON 里反斜杠写成 `\\\\`）", ""],
  ["（路径带引号时，PowerShell 里前面加 `&`）", ""],
  ["；路径带引号时，PowerShell 里前面加 `&`", ""],
  ["安装根（`resources\\` 的上一级）里的", "同一个 `.app` 里的"],
  ["桌面应用的 GUI EXE ", "桌面应用本身"],
  ["桌面 EXE 本身", "桌面应用本身"],
  ["窗口关到托盘后", "关掉窗口后"],
  ["```powershell\n$atm = ", "```sh\natm="],
  [/^& \$atm /gmu, '"$atm" '],
  ["pwsh -Command '", "sh -c '"],
  ["$env:TOKEN", "$TOKEN"],
  ["$env:LOCALAPPDATA", "%LOCALAPPDATA%"],
  [/^(?:& "[^"\n]*\\)?AyanamiTaskManager\.exe"? --cli /gmu, `${EXECUTABLES}/atm `],
  // 安装目录：Mac 上命令行与桥就在 .app 里，升级后路径不变。
  [
    /(?:%LOCALAPPDATA%\\AyanamiTaskManager(?:Desktop)?\\)?(?:current|app-<[^>]*>)\\resources\\(atm(?:-mcp)?)\.exe/gu,
    `${EXECUTABLES}/$1`,
  ],
];

export function macText(text: string): string {
  const mapped = PHRASES.reduce((all, [from, to]) => all.replaceAll(from, to), text);
  return (
    mapped
      .replace(
        /%(LOCALAPPDATA|APPDATA|USERPROFILE)%((?:[\\/][\w.*<>-]+)*)/gu,
        (_, name: string, rest: string) => FOLDERS[name]! + rest.replaceAll("\\", "/"),
      )
      // 数据目录下的相对路径：`data\atm.sqlite`。
      .replace(/`[^`\s\\]+(?:\\(?:[a-z0-9.<][^`\s\\]*)?)+`/giu, (path) =>
        path.replaceAll("\\", "/"),
      )
      .replace(/\b(atm(?:-mcp)?|AyanamiTaskManager)\.exe\b/gu, "$1")
  );
}
