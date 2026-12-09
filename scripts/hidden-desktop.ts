import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { powershellScratch, withPowerShellScratch } from "./powershell-scratch.js";
import { powershellArgs } from "./windows-text.js";

/**
 * 演练里有几个宿主「本来就会开窗」：坏库上的正式版宿主要把恢复页端到用户面前（app.rs 的
 * `request_show_later`），smoke 构建要开窗给 CDP 驱动（经界面建备份、看恢复页）。ATM_BACKGROUND_WINDOW
 * 只管窗口压在最底层、不抢焦点，窗口还是出现在用户的桌面和任务栏上——发 3.3.0 时用户看到的「数据损坏」
 * 窗口就是这样来的。
 *
 * 这里把它们放到一个从不切换过去的桌面上（CreateDesktop + STARTUPINFO.lpDesktop）：进程与它再拉起的
 * WebView2、模态框都在那个桌面，窗口照常创建、照常显示（IsWindowVisible 为真，CDP 照常驱动），只是用户的
 * 桌面上什么都没有。宿主的二进制、参数、环境一样都没改——正式版宿主的行为原样受检，发布版里也不用多认
 * 一个「演练时别开窗」的开关。
 *
 * 安装演练里同理：setup 事务拉起的宿主在 2.x 数据对不上时把「选择数据来源」端出来，用户自己启动（根启动器、
 * 不带参数）时宿主开窗。这些启动点经 {@link runOnHiddenDesktop}，setup、启动器与它们再拉起的宿主都在隐藏桌面上。
 *
 * 拉起它的是一个 PowerShell：建桌面、CreateProcessW、在 stdout 打印宿主的 PID，然后等宿主退出、以宿主的
 * 退出码退出（桌面句柄攥到那时）。所以 `child` 是这个 PowerShell，它退出就是宿主退出了；要「掉电」，按
 * `pid` 结束宿主本身（TerminateProcess），不是结束 PowerShell。
 *
 * 守卫：apps/desktop/test/quiet-drills.test.ts。
 */
export const HIDDEN_DESKTOP = "atm-drill-hidden";

/** 参数、路径都经这些变量传给 PowerShell（不拼进脚本文本）；拉起宿主前从环境里删掉，宿主看不到。 */
const VARS = {
  desktop: "ATM_HIDDEN_DESKTOP_NAME",
  executable: "ATM_HIDDEN_DESKTOP_EXE",
  commandLine: "ATM_HIDDEN_DESKTOP_COMMAND_LINE",
  cwd: "ATM_HIDDEN_DESKTOP_CWD",
  temp: "ATM_HIDDEN_DESKTOP_TEMP",
  tmp: "ATM_HIDDEN_DESKTOP_TMP",
} as const;

/** 源码里不写反斜杠（这段文字放在 TS 模板串里）。 */
const LAUNCHER_SOURCE = `using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class AtmHiddenDesktop {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  struct StartupInfo {
    public int cb; public string lpReserved; public string lpDesktop; public string lpTitle;
    public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
    public short wShowWindow, cbReserved2;
    public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct ProcessInformation { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }

  [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr mode, int flags, int access, IntPtr security);
  [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr desktop);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  static extern bool CreateProcessW(string application, StringBuilder commandLine, IntPtr processSecurity, IntPtr threadSecurity, bool inherit, int flags, IntPtr environment, string cwd, ref StartupInfo startup, out ProcessInformation info);
  [DllImport("kernel32.dll")] static extern int WaitForSingleObject(IntPtr handle, int ms);
  [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr process, out int code);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);

  const int GenericAll = 0x10000000;
  const int Infinite = -1;

  /** 建（或打开）桌面，攥着句柄直到 stdin 关上：调用方进程一退出，管道断开，句柄就放了。 */
  public static void Hold(string desktopName) {
    IntPtr desktop = CreateDesktopW(desktopName, IntPtr.Zero, IntPtr.Zero, 0, GenericAll, IntPtr.Zero);
    if (desktop == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateDesktopW");
    Console.Out.WriteLine("held");
    Console.Out.Flush();
    Console.In.ReadToEnd();
    CloseDesktop(desktop);
  }

  public static int Run(string desktopName, string executable, string commandLine, string cwd) {
    IntPtr desktop = CreateDesktopW(desktopName, IntPtr.Zero, IntPtr.Zero, 0, GenericAll, IntPtr.Zero);
    if (desktop == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateDesktopW");
    try {
      var startup = new StartupInfo();
      startup.cb = Marshal.SizeOf(typeof(StartupInfo));
      startup.lpDesktop = desktopName;
      ProcessInformation info;
      if (!CreateProcessW(executable, new StringBuilder(commandLine), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref startup, out info))
        throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateProcessW");
      CloseHandle(info.hThread);
      Console.Out.WriteLine(info.dwProcessId);
      Console.Out.Flush();
      WaitForSingleObject(info.hProcess, Infinite);
      int code;
      if (!GetExitCodeProcess(info.hProcess, out code)) code = -1;
      CloseHandle(info.hProcess);
      return code;
    } finally {
      CloseDesktop(desktop);
    }
  }
}
`;

const COMPILE = `
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
${LAUNCHER_SOURCE}
'@
`;

const HOLD_SCRIPT = `${COMPILE}
[AtmHiddenDesktop]::Hold($env:${VARS.desktop})
`;

const LAUNCHER_SCRIPT = `${COMPILE}
$desktop = $env:${VARS.desktop}
$exe = $env:${VARS.executable}
$commandLine = $env:${VARS.commandLine}
$cwd = $env:${VARS.cwd}
# Add-Type 编译用的是临时根（powershell-scratch）；宿主拿回调用方原来的 TEMP / TMP。
$env:TEMP = $env:${VARS.temp}
$env:TMP = $env:${VARS.tmp}
foreach ($name in @(${Object.values(VARS)
  .map((name) => `'${name}'`)
  .join(", ")})) { Remove-Item -Path "Env:$name" -ErrorAction SilentlyContinue }
exit [AtmHiddenDesktop]::Run($desktop, $exe, $commandLine, $cwd)
`;

/** CreateProcess 的命令行：按 CommandLineToArgvW 的规则给每个参数加引号。 */
export function windowsCommandLine(executable: string, args: readonly string[]): string {
  const quote = (value: string) => {
    if (value !== "" && !/[\s"]/u.test(value)) return value;
    let quoted = '"';
    let slashes = 0;
    for (const char of value) {
      if (char === "\\") {
        slashes += 1;
        continue;
      }
      quoted += char === '"' ? "\\".repeat(slashes * 2 + 1) : "\\".repeat(slashes);
      slashes = 0;
      quoted += char;
    }
    return `${quoted}${"\\".repeat(slashes * 2)}"`;
  };
  return [executable, ...args].map(quote).join(" ");
}

function launcherEnv(
  scratchEnv: NodeJS.ProcessEnv,
  executable: string,
  args: readonly string[],
  options: { cwd: string; env: NodeJS.ProcessEnv },
): NodeJS.ProcessEnv {
  // 调用方的环境，只有 TEMP / TMP 换成 PowerShell 的临时根（Add-Type 用）；宿主拿回原来的。
  return {
    ...options.env,
    TEMP: scratchEnv.TEMP,
    TMP: scratchEnv.TMP,
    [VARS.desktop]: HIDDEN_DESKTOP,
    [VARS.executable]: executable,
    [VARS.commandLine]: windowsCommandLine(executable, args),
    [VARS.cwd]: options.cwd,
    [VARS.temp]: options.env.TEMP ?? "",
    [VARS.tmp]: options.env.TMP ?? options.env.TEMP ?? "",
  };
}

/**
 * 整个演练期间攥着隐藏桌面：{@link runOnHiddenDesktop} 等的只是它拉起的那个程序，程序转交出去的宿主
 * （根启动器把宿主拉起来就退出）这时可能还没连上桌面——没人攥着，桌面就随着最后一个句柄没了。
 * 驱动进程退出时管道断开，攥着的 PowerShell 跟着退出；也可以提前 `release()`。
 */
export async function holdHiddenDesktop(cwd: string): Promise<{ release(): void }> {
  const scratch = powershellScratch(cwd);
  const child = spawn("powershell.exe", powershellArgs(HOLD_SCRIPT), {
    cwd,
    env: { ...scratch.env, [VARS.desktop]: HIDDEN_DESKTOP },
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: true,
  });
  child.once("exit", () => scratch.dispose());
  let stderr = "";
  child.stderr?.setEncoding("utf8");
  child.stderr?.on("data", (chunk: string) => {
    stderr = (stderr + chunk).slice(-2000);
  });
  child.stdout?.setEncoding("utf8");
  await new Promise<void>((resolve, reject) => {
    let out = "";
    child.stdout?.on("data", (chunk: string) => {
      out += chunk;
      if (!out.includes("held")) return;
      // Add-Type 编译完了：临时根现在就删，别等这个 PowerShell 退出（驱动进程往往先退出）。
      scratch.dispose();
      resolve();
    });
    child.once("exit", (code) =>
      reject(new Error(`隐藏桌面没建起来（${String(code)}）：${stderr.trim()}`)),
    );
  });
  // 不拖住驱动进程的事件循环：它退出时管道自然断开。
  child.unref();
  for (const stream of [child.stdin, child.stdout, child.stderr]) {
    (stream as unknown as { unref?: () => void } | null)?.unref?.();
  }
  return {
    release() {
      child.stdin?.end();
    },
  };
}

/**
 * 在隐藏桌面上跑 `executable` 并等它退出，返回它的退出码（PowerShell 起不来、超时为 null）。
 * 它再拉起的进程（setup 启动的宿主、启动器转交的宿主）继承这个桌面。
 */
export function runOnHiddenDesktop(
  executable: string,
  args: readonly string[],
  options: { cwd: string; env: NodeJS.ProcessEnv; timeout: number },
): number | null {
  const result = withPowerShellScratch(
    (scratchEnv) =>
      spawnSync("powershell.exe", powershellArgs(LAUNCHER_SCRIPT), {
        cwd: options.cwd,
        env: launcherEnv(scratchEnv, executable, args, options),
        stdio: "ignore",
        windowsHide: true,
        timeout: options.timeout,
      }),
    options.cwd,
  );
  return result.error ? null : result.status;
}

export type HiddenDesktopProcess = {
  /** 拉起宿主的 PowerShell：宿主退出后它才退出。 */
  child: ChildProcess;
  /** 宿主本身的 PID。 */
  pid: number;
};

/** 在隐藏桌面上拉起 `executable`；PID 打印出来才返回。 */
export async function spawnOnHiddenDesktop(
  executable: string,
  args: readonly string[],
  options: { cwd: string; env: NodeJS.ProcessEnv; timeoutMs?: number },
): Promise<HiddenDesktopProcess> {
  const scratch = powershellScratch(options.cwd, options.env);
  const child = spawn("powershell.exe", powershellArgs(LAUNCHER_SCRIPT), {
    cwd: options.cwd,
    env: launcherEnv(scratch.env, executable, args, options),
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
  child.once("exit", () => scratch.dispose());
  let stderr = "";
  child.stderr?.setEncoding("utf8");
  child.stderr?.on("data", (chunk: string) => {
    stderr = (stderr + chunk).slice(-2000);
  });
  child.stdout?.setEncoding("utf8");
  const pid = await new Promise<number>((resolve, reject) => {
    let out = "";
    const timer = setTimeout(
      () => fail(new Error(`隐藏桌面上没拉起来（超时）：${executable}`)),
      options.timeoutMs ?? 60_000,
    );
    const fail = (error: Error) => {
      clearTimeout(timer);
      child.kill();
      reject(error);
    };
    child.stdout?.on("data", (chunk: string) => {
      out += chunk;
      const line = /^\s*(\d+)\s*$/mu.exec(out);
      if (!line) return;
      clearTimeout(timer);
      // 宿主已经拉起、编译早就完了：临时根现在就删（宿主拿的是原来的 TEMP）。
      scratch.dispose();
      resolve(Number(line[1]));
    });
    child.once("exit", (code) => {
      if (!/^\s*\d+\s*$/mu.test(out))
        fail(new Error(`隐藏桌面上没拉起来（${String(code)}）：${executable}\n${stderr.trim()}`));
    });
  });
  return { child, pid };
}
