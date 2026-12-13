// 并发闸门：收到标准输入的出发信号后执行一次工具命令。
// 父进程等全部子进程就绪后同时放行，用来制造真实的 OS 级竞争。
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const [tool, ...argv] = process.argv.slice(2);
process.stdout.write("ready\n");
process.stdin.once("data", () => {
  const r = spawnSync(process.execPath, [path.join(path.dirname(fileURLToPath(import.meta.url)), "..", tool), ...argv], {
    encoding: "utf8",
  });
  process.stdout.write(r.stdout);
  process.stderr.write(r.stderr);
  process.exit(r.status);
});
