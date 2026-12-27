# oh-my-sage MCP Server（Streamable HTTP 模式）
#
# 构建：docker build -t oh-my-sage-mcp .
# 运行：参见 deploy/docker-compose.yml
#
# 默认保留 TypeScript MCP。--target native 构建 Rust 服务，--target web 构建网页。

# ==================== 构建阶段 ====================
FROM node:22-alpine AS deps
WORKDIR /app

COPY package.json package-lock.json ./
# 跳过 install 脚本：MCP 构建只需 TypeScript，bufferutil 等原生可选依赖在构建阶段无用
RUN npm ci --ignore-scripts --no-audit --no-fund

FROM deps AS build
COPY tsconfig.mcp.json ./
COPY src ./src
RUN npm run build:mcp

# 根据编译产物生成只含运行时依赖的 package.json，并以根锁文件锁定版本
COPY deploy/mcp-runtime-package.mjs ./deploy/
RUN node deploy/mcp-runtime-package.mjs package.json dist/mcp runtime/package.json \
    && cp package-lock.json runtime/ \
    && cd runtime \
    && npm install --omit=dev --ignore-scripts --no-audit --no-fund \
    && rm -f package-lock.json \
    && npm cache clean --force

# ==================== 运行阶段 ====================
FROM node:22-alpine AS typescript
ENV NODE_ENV=production \
    MCP_TRANSPORT=http \
    MCP_HTTP_HOST=0.0.0.0 \
    MCP_HTTP_PORT=3790
WORKDIR /app

COPY --from=build --chown=node:node /app/runtime/package.json ./package.json
COPY --from=build --chown=node:node /app/runtime/node_modules ./node_modules
COPY --from=build --chown=node:node /app/dist/mcp ./dist/mcp
RUN mkdir -p /data/account /var/lib/mijia-geek-mcp \
    && chown node:node /data/account /var/lib/mijia-geek-mcp \
    && chmod 0700 /data/account /var/lib/mijia-geek-mcp

USER node
EXPOSE 3790

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD node -e "fetch('http://127.0.0.1:'+(process.env.MCP_HTTP_PORT||3790)+'/healthz').then(r=>process.exit(r.ok?0:1),()=>process.exit(1))"

CMD ["node", "dist/mcp/mcp/cli.js", "--http"]

# ==================== Rust MCP ====================
FROM rust:1.99.1-bookworm AS native-build
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends cmake \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY src/i18n/mcp-catalog.json src/i18n/mcp-catalog-native.json ./src/i18n/
COPY tests/fixtures/mcp/catalog.json tests/fixtures/mcp/native-catalog.json ./tests/fixtures/mcp/
RUN cargo build --release --locked --bin mijia-geek-mcp

# Linux 发布包只导出同一个 Bookworm 可执行文件，不带编译环境。
FROM scratch AS native-binary
COPY --from=native-build /build/target/release/mijia-geek-mcp /mijia-geek-mcp

FROM debian:bookworm-slim AS native
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1000 sage && useradd --uid 1000 --gid sage --create-home sage \
    && install -d -m 0700 -o sage -g sage /var/lib/mijia-geek-mcp /data/account
COPY --from=native-binary /mijia-geek-mcp /usr/local/bin/mijia-geek-mcp
COPY --chmod=0644 LICENSE THIRD_PARTY_NOTICES.md /usr/share/doc/mijia-geek-mcp/
ENV MCP_TRANSPORT=http MCP_HTTP_HOST=0.0.0.0 MCP_HTTP_PORT=3790 OH_MY_SAGE_STATE_DIR=/var/lib/mijia-geek-mcp
USER 1000:1000
STOPSIGNAL SIGTERM
EXPOSE 3790
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl --noproxy '*' -fsS --max-time 3 "http://127.0.0.1:${MCP_HTTP_PORT}/healthz" >/dev/null || exit 1
ENTRYPOINT ["/usr/local/bin/mijia-geek-mcp"]
CMD ["--http"]

# ==================== Next.js Web ====================
FROM deps AS web-build
ENV NEXT_TELEMETRY_DISABLED=1
COPY next.config.js tsconfig.json .eslintrc.json ./
COPY src ./src
COPY tests/fixtures/mcp/catalog.json tests/fixtures/mcp/native-catalog.json ./tests/fixtures/mcp/
COPY .agents/skills/mijia-automation ./.agents/skills/mijia-automation
# 单独构建 standalone，不影响开发机上的 next build 和 next start。
RUN printf '\nmodule.exports.output = "standalone";\n' >> next.config.js && npm run build

FROM node:22-alpine AS web
WORKDIR /app
ENV NODE_ENV=production NEXT_TELEMETRY_DISABLED=1 HOSTNAME=0.0.0.0 PORT=3000
COPY --from=web-build --chown=node:node /app/.next/standalone ./
COPY --from=web-build --chown=node:node /app/.next/static ./.next/static
COPY --from=web-build --chown=node:node /app/.agents/skills ./.agents/skills
RUN mkdir -p /app/.sessionstore /data/account \
    && chown 1000:1000 /app/.sessionstore /data/account \
    && chmod 0700 /app/.sessionstore /data/account
USER node
EXPOSE 3000
CMD ["node", "server.js"]

FROM typescript AS default-mcp
