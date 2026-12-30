import { spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { request as createRequest, type APIRequestContext } from "@playwright/test";

/** 「另一台电脑」：再起一个 atm-core-e2e，自己的数据根与名字。经 `api` 以它的用户身份操作；`stop` 就是关机。 */
export type PeerCore = {
  api: APIRequestContext;
  url: string;
  start: () => Promise<void>;
  stop: () => Promise<void>;
};

const token = "e2e-peer-token";

export async function peerCore(name: string, port: number): Promise<PeerCore> {
  const root = resolve("output", "e2e", "peers", String(port));
  rmSync(root, { recursive: true, force: true });
  mkdirSync(root, { recursive: true });
  const env = { ...process.env };
  for (const key of ["ATM_DATA_DIR", "AYANAMI_TASK_DATA_DIR", "ATM3_DATA_DIR"]) delete env[key];
  const url = `http://127.0.0.1:${port}/api/v1`;
  const api = await createRequest.newContext({
    extraHTTPHeaders: { authorization: `Bearer ${token}` },
  });
  let child: ChildProcess | null = null;
  const peer: PeerCore = {
    api,
    url,
    start: async () => {
      child = spawn(
        resolve("apps/desktop/native/target/debug/atm-core-e2e.exe"),
        [
          ...["--n", join(root, "v3"), "--legacy", join(root, "legacy")],
          ...["--port", String(port), "--origin", "http://127.0.0.1:9999"],
          ...["--user-token", token, "--name", name],
        ],
        { stdio: "ignore", windowsHide: true, env },
      );
      for (let tries = 0; tries < 120; tries += 1) {
        if (child.exitCode !== null) throw new Error(`E2E_PEER_EXITED: ${child.exitCode}`);
        const status = await api.get(`${url}/desk/status`).then(
          (response) => response.status(),
          () => 0,
        );
        if (status === 200) return;
        await new Promise((done) => setTimeout(done, 250));
      }
      throw new Error("E2E_PEER_NOT_READY");
    },
    stop: async () => {
      const running = child;
      child = null;
      if (!running || running.exitCode !== null) return;
      const gone = new Promise((done) => running.once("exit", done));
      running.kill();
      await gone;
    },
  };
  await peer.start();
  return peer;
}
