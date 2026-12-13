# T004 构建机预检 2：只读补充容器运行时、ARM64 模拟、虚拟化与家目录挂载情况。
# 不安装、不修改、不启动容器、不读取其他用户的容器与镜像。经 ssh 批处理以 'bash -s' 执行。
set -u
echo "== time"
date -u +%Y-%m-%dT%H:%M:%SZ
echo "== docker"
docker version --format 'client={{.Client.Version}} server={{.Server.Version}} os={{.Server.Os}} arch={{.Server.Arch}}' 2>&1
docker info --format 'driver={{.Driver}} root={{.DockerRootDir}} cgroup_driver={{.CgroupDriver}} cgroup_version={{.CgroupVersion}} cpus={{.NCPU}} mem_total={{.MemTotal}} kernelscope={{.SecurityOptions}}' 2>&1
docker buildx version 2>&1 | head -1
echo "== binfmt"
ls /proc/sys/fs/binfmt_misc 2>&1
echo "== kvm"
ls -l /dev/kvm 2>&1
echo "== home mount"
findmnt -T "$HOME" -o TARGET,SOURCE,FSTYPE,OPTIONS 2>&1
echo "== swaps"
cat /proc/swaps 2>&1
echo "== virtualization"
systemd-detect-virt 2>&1
echo "== shell limits"
printf 'open_files=%s processes=%s\n' "$(ulimit -n)" "$(ulimit -u)"
echo "== end"
date -u +%Y-%m-%dT%H:%M:%SZ
