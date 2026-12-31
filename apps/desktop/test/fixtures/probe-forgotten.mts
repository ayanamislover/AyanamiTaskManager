// 驱动脚本起了原生窗口探针，却忘了 close、还以未捕获异常结束：探针与它的临时根仍要被带走。
import { readdirSync } from "node:fs";
import { NativeWindowProbe } from "../../../../scripts/native-window.js";

const probe = NativeWindowProbe.start(process.argv[2]);
await probe.windows(process.pid);
// 报出本次的临时根和编译后留在里面的东西，用例只断言这一个根，不和别的并行测试混。
const contents = readdirSync(probe.scratchDirectory);
process.stdout.write(
  `probe-ready ${JSON.stringify({ directory: probe.scratchDirectory, contents })}\n`,
);
throw new Error("driver crashed without closing the probe");
