# Nookrel 前端浏览器与无障碍测试镜像：按摘要固定官方 Node 24.23.0 镜像，仅在镜像层内安装 Playwright 1.66.0 的 Chromium 及运行库。
# 绝不改动构建机主机系统软件包；测试容器不带特权模式，用后即删。
FROM node@sha256:9a870218441ce75f25e49dff2ab2a8eefd47004b77da810b4b51986adf4cffcc
LABEL org.opencontainers.image.title="nookrel-build-web-test" \
      org.opencontainers.image.description="Nookrel 前端测试镜像：Node 24.23.0 + Playwright 1.66.0 Chromium" \
      nookrel.base="node@sha256:9a870218441ce75f25e49dff2ab2a8eefd47004b77da810b4b51986adf4cffcc"
ENV PLAYWRIGHT_BROWSERS_PATH=/ms-playwright
RUN npx -y playwright@1.66.0 install --with-deps chromium \
 && chmod -R a+rX /ms-playwright \
 && rm -rf /var/lib/apt/lists/* /root/.npm
