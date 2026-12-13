// T004：由两次只读预检的原始输出与固定主机公钥生成 app/docs/conditions/build-machine.json。
// 每个期望的字段都带断言，原始输出缺行或格式不符即失败，不写出文件。只读原始输出，不连接网络。
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";

const DIR = ".nk-work/T004";
const OUT = "app/docs/conditions/build-machine.json";
const HOST = "51.161.87.152";
const must = (cond, msg) => {
  if (!cond) throw new Error(msg);
};

const sections = (file) => {
  const out = {};
  let cur = null;
  for (const line of fs.readFileSync(file, "utf8").split(/\r?\n/)) {
    const m = /^== (.+)$/.exec(line);
    if (m) {
      cur = m[1];
      out[cur] = [];
    } else if (cur) out[cur].push(line);
  }
  return out;
};
const kv = (line) => {
  const i = line.indexOf("=");
  return i < 0 ? null : [line.slice(0, i), line.slice(i + 1)];
};
const colons = (lines) => {
  const o = {};
  for (const l of lines) {
    const m = /^(.+?):\s+(.*)$/.exec(l);
    if (m) o[m[1].trim()] = m[2].trim();
  }
  return o;
};

// ---- 预检 1
const s1 = sections(`${DIR}/precheck/stdout.txt`);
for (const k of ["identity", "system", "cpu", "memory", "swap", "disk", "uptime", "home", "tools", "versions", "sudo", "docker", "egress"]) must(s1[k], `预检 1 缺少 ${k}`);
const idm = /^uid=(\d+)\((\w+)\) gid=(\d+)\((\w+)\) groups=(.+)$/.exec(s1.identity[0]);
must(idm, "identity 格式不符");
const groups = idm[5].split(",").map((g) => /^\d+\((\w+)\)$/.exec(g)?.[1]).filter(Boolean);
const hostname = s1.identity[1];
const sys = /^(\S+ \S+) (\S+)$/.exec(s1.system[0]);
must(sys, "system 格式不符");
const cpu = colons(s1.cpu.slice(1));
must(/^\d+$/.test(s1.cpu[0]), "nproc 缺失");
const nums = (line) => line.trim().split(/\s+/).map(Number);
const memLine = s1.memory.find((l) => /^Mem:/.test(l));
const swapLine = s1.memory.find((l) => /^Swap:/.test(l));
must(memLine && swapLine, "memory 缺失");
const mem = nums(memLine.replace(/^Mem:/, ""));
const swp = nums(swapLine.replace(/^Swap:/, ""));
const df = s1.disk.find((l) => l.startsWith("/dev/"));
must(df, "df 缺失");
const dfc = df.split(/\s+/);
// lsblk 行去掉树形前缀后按空白切分：名称、大小、类型，以及可选的文件系统与挂载点。
const block = (l) => l.replace(/^[├└│─\s]+/, "").split(/\s+/);
// 每个 RAID 设备在两个成员盘下各出现一次，按名称去重。
const raidLines = s1.disk.map(block).filter((t) => /^md\d$/.test(t[0]));
const raids = [...new Map(raidLines.map((t) => [t[0], { name: t[0], size: t[1], level: t[2], fstype: t[3], mount: t[4] ?? null }])).values()];
const members = s1.disk.map(block).filter((t) => /^nvme\d+n\d+$/.test(t[0]) && t[2] === "disk").map((t) => [t[0], t[1]]);
must(members.length === 2 && raidLines.length === 6 && raids.length === 3, "磁盘清单不符");
const swapParts = s1.disk.filter((l) => /swap\s+\[SWAP\]/.test(l)).length;
const up = /up (.+?),\s+(\d+) users,\s+load average: ([\d.]+), ([\d.]+), ([\d.]+)/.exec(s1.uptime[0]);
must(up, "uptime 格式不符");
const home = Object.fromEntries(s1.home.map(kv).filter(Boolean));
const tools = Object.fromEntries(
  s1.tools.map((l) => {
    const p = kv(l);
    must(p, `tools 行格式不符：${l}`);
    return [p[0], p[1] === "(missing)" ? null : p[1]];
  }),
);
const versions = s1.versions.filter((l) => l && !l.startsWith("bash:"));
must(s1.sudo.includes("sudo_without_password=yes"), "sudo 结果不符");
const dock = /^(\S+) (\S+) (\S+)$/.exec(s1.docker[0]);
must(dock, "docker 结果缺失");
const egress = {};
for (const l of s1.egress.filter(Boolean)) {
  const m = /^(\S+) (\d{3}) ([\d.]+)s$/.exec(l);
  must(m, `egress 行格式不符：${l}`);
  egress[m[1]] = { status: Number(m[2]), seconds: Number(m[3]) };
}
const stderr1 = fs.readFileSync(`${DIR}/precheck/stderr.txt`, "utf8").trim();

// ---- 预检 2
const s2 = sections(`${DIR}/precheck/stdout-2.txt`);
for (const k of ["time", "docker", "binfmt", "kvm", "home mount", "swaps", "virtualization", "shell limits", "end"]) must(s2[k], `预检 2 缺少 ${k}`);
const dver = /^client=(\S+) server=(\S+) os=(\S+) arch=(\S+)$/.exec(s2.docker[0]);
const dinfo = /^driver=(\S+) root=(\S+) cgroup_driver=(\S+) cgroup_version=(\S+) cpus=(\d+) mem_total=(\d+) kernelscope=\[(.*)\]$/.exec(s2.docker[1]);
const dbx = /^github\.com\/docker\/buildx (\S+) (\S+)$/.exec(s2.docker[2]);
must(dver && dinfo && dbx, `docker 行格式不符：${JSON.stringify(s2.docker)}`);
const binfmt = s2.binfmt.filter(Boolean);
const kvm = /^crw[-rwxsSTt]+ +\d+ (\w+) (\w+) (\d+),\s*(\d+) .+ \/dev\/kvm$/.exec(s2.kvm[0]);
must(kvm, "kvm 行格式不符");
const dockBuild = /^Docker version (\S+), build (\S+)$/.exec(versions[2]);
must(dockBuild, "Docker 版本行格式不符");
must(s2["home mount"][1], "findmnt 缺失");
const hm = s2["home mount"][1].split(/\s+/);
const swaps = s2.swaps.filter((l) => l.startsWith("/dev/")).map((l) => l.split(/\s+/));
must(swaps.length === 2 && swapParts === 2, "交换分区数量不符");
must(s2.virtualization[0] === "none", "虚拟化检测结果不符");
const lim = Object.fromEntries(
  s2["shell limits"]
    .join(" ")
    .split(/\s+/)
    .filter(Boolean)
    .map(kv),
);
must(Number.isFinite(Number(lim.open_files)) && Number.isFinite(Number(lim.processes)), "shell 限制格式不符");

// ---- 主机公钥指纹：只用固定的公钥文件计算（公钥不是秘密）。
const pinned = fs.readFileSync(`${DIR}/known_hosts`, "utf8").split(/\r?\n/).filter((l) => l && !l.startsWith("#"));
const tmp = `${DIR}/tmp-fp`;
fs.mkdirSync(tmp, { recursive: true });
const hostKeys = pinned.map((line, i) => {
  const [host, type, key] = line.split(/\s+/);
  must(host === HOST, "固定公钥的主机不符");
  const file = path.join(tmp, `k${i}`);
  fs.writeFileSync(file, `${line}\n`);
  const out = execFileSync("ssh-keygen", ["-lf", file], { encoding: "utf8" }).trim();
  const m = /^(\d+) (SHA256:\S+) \S+ \((\S+)\)$/.exec(out);
  must(m, `指纹输出格式不符：${out}`);
  return { bits: Number(m[1]), type: m[3].toLowerCase(), fingerprint: m[2], key };
});
fs.rmSync(tmp, { recursive: true, force: true });
const TRUSTED = ["SHA256:VHWlG3ZdE7rD9R9LxJcoQSU89EfNpfderQyk3zNyIWk", "SHA256:Nxs+ro2TUkzweYNCUBM57Ugsjupl+hwPjPYbSleOoRE", "SHA256:PsxBH1xijUl7u1js3J8mQjeeLDDJidqevAzcVOfa4vo"];
for (const k of hostKeys) must(TRUSTED.includes(k.fingerprint), `指纹不在本机已信任清单内：${k.fingerprint}`);
must(hostKeys.length === 3, "主机公钥数量不符");

const facts = {
  os: s1.system[1],
  kernel: sys[1],
  arch: sys[2],
  virtualization: "none",
  cpu_model: cpu["Model name"],
  cpu_cores: Number(cpu["Core(s) per socket"]),
  cpu_threads: Number(s1.cpu[0]),
  mem_total_mib: mem[0],
  mem_used_mib: mem[1],
  mem_available_mib: mem[5],
  swap_total_kib: swaps.reduce((n, r) => n + Number(r[2]), 0),
  swap_used_kib: swaps.reduce((n, r) => n + Number(r[3]), 0),
  root_fs_type: dfc[1],
  root_device: dfc[0],
  root_size: dfc[2],
  root_used: dfc[3],
  root_avail: dfc[4],
  root_use_percent: Number(dfc[5].replace("%", "")),
  home: home.home,
  home_mount_target: hm[0],
  home_fs_type: hm[2],
  home_writable: home.home_writable === "yes",
  login_shell: home.shell,
  logged_in_users: Number(up[2]),
  load_average_1m: Number(up[3]),
  sudo_without_password: true,
  open_files_soft_limit: Number(lim.open_files),
  kvm_device: true,
  kvm_group_member: groups.includes("kvm"),
  docker_group_member: groups.includes("docker"),
  qemu_aarch64_registered: binfmt.includes("qemu-aarch64"),
  tools,
  versions: {
    node: versions[0],
    npm: versions[1],
    pnpm: null,
    docker: dockBuild[1],
    docker_build: dockBuild[2],
    buildx: dbx[1],
    git: versions[3].replace("git version ", ""),
  },
  docker: {
    client_version: dver[1],
    server_version: dver[2],
    os: dver[3],
    arch: dver[4],
    storage_driver: dinfo[1],
    root_dir: dinfo[2],
    cgroup_driver: dinfo[3],
    cgroup_version: dinfo[4],
    cpus: Number(dinfo[5]),
    mem_total_bytes: Number(dinfo[6]),
    security: dinfo[7].split(" name=").map((s) => s.replace(/^name=/, "").split(",")[0]).filter(Boolean),
  },
  egress_all_ok: Object.values(egress).every((e) => e.status === 200),
};
must(facts.versions.docker === dock[1] && facts.docker.server_version === dock[1], "Docker 版本前后不一致");
must(versions[0] === "v24.23.0" && versions[1] === "11.21.3" && versions[3] === "git version 2.47.3", "版本行不符");
must(facts.swap_total_kib === 1048568 && facts.swap_used_kib === 1019696, "交换空间数值不符");
must(facts.qemu_aarch64_registered === false && facts.kvm_group_member === false, "ARM64 模拟或 kvm 组结果不符");
must(facts.arch === "x86_64" && facts.docker.arch === "amd64", "架构不符");
must(facts.cpu_threads === 32 && facts.cpu_cores === 16, "CPU 不符");
must(facts.root_fs_type === "ext4" && facts.home_fs_type === "ext4" && facts.home_mount_target === "/", "文件系统不符");
must(facts.home_writable === true, "家目录不可写");

const doc = {
  schema: "nookrel-build-machine-precheck/1",
  handling: "本文件含构建机地址、登录用户名与本机密钥文件路径，不含密钥内容；主机公钥与指纹为公开信息。对外发布或提交到公开仓库前由用户确认是否移除连接信息。",
  host: { address: HOST, port: 22, user: idm[2], hostname, uid: Number(idm[1]), groups },
  credential_ref: { kind: "file", ref: "C:\\Users\\Administrator\\OneDrive\\收藏文件\\ssh密钥\\ovh-KS-LE6-BHS\\ovh_rsa", note: "SSH 私钥文件；只引用路径，内容从未读取" },
  host_keys: hostKeys,
  trust_basis: "ssh-keyscan 取得三把主机公钥，逐把与本机 ~/.ssh/known_hosts 中该主机已有的三条记录比对，摘要完全一致；随后以 StrictHostKeyChecking=yes 与固定的公钥文件登录（不是首次信任）。",
  runs: [
    {
      id: "precheck-1",
      started_at: "2026-12-13T15:04:12Z",
      ended_at: "2026-12-13T15:04:17Z",
      remote_clock: "2026-12-13T15:04:15Z",
      exit_code: 0,
      remote_modified: false,
      mode: "ssh 批处理（BatchMode、IdentitiesOnly、StrictHostKeyChecking=yes、固定公钥文件）以 bash -s 执行只读脚本",
      scope: "身份、系统、CPU、内存、交换空间、磁盘、运行时长、家目录、已装工具与版本、免密 sudo、容器守护进程、四个出站端点",
      side_effects: "只读命令；其中 sudo -n true 只做凭据检查，不执行特权命令，会在系统认证日志中留下一条记录。未安装、未修改、未启动任何内容。",
      stderr: stderr1 || null,
      note: "swapon --show 一栏没有列出设备而输出了“(none)”，原因未查明；交换空间以预检 2 的 /proc/swaps 为准。",
    },
    {
      id: "precheck-2",
      started_at: "2026-12-13T15:12:15Z",
      ended_at: "2026-12-13T15:12:21Z",
      remote_clock: s2.time[0],
      exit_code: 0,
      remote_modified: false,
      mode: "同预检 1",
      scope: "容器运行时细节、内核可执行格式登记、/dev/kvm、家目录挂载、活动交换设备、虚拟化类型、shell 限制",
      side_effects: "只读命令；未启动容器，未读取其他用户的容器与镜像。未安装、未修改任何内容。",
      stderr: fs.readFileSync(`${DIR}/precheck/stderr-2.txt`, "utf8").trim() || null,
    },
  ],
  local_prerequisites: {
    client: "OpenSSH_10.2p1（Git Bash 自带）",
    key_dir: "密钥目录含私钥文件与同名 .pub 公钥文件；私钥权限未改动，MSYS ssh 直接接受",
    ssh_config_entry: "本机 ~/.ssh/config 没有该主机的条目，全部参数写在命令行",
  },
  disks: { members, raid: raids, swap_partitions: swapParts },
  egress,
  facts,
};
fs.mkdirSync(path.dirname(OUT), { recursive: true });
fs.writeFileSync(OUT, JSON.stringify(doc, null, 2) + "\n");
console.log(JSON.stringify({ out: OUT, bytes: fs.statSync(OUT).size, host_keys: hostKeys.map((k) => `${k.type} ${k.fingerprint}`), facts: Object.keys(facts).length }));
