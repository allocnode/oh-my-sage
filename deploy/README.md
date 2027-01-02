# 部署

在电脑上编辑规则，直接[下载桌面应用 0.9.3](https://github.com/allocnode/oh-my-sage/releases/tag/v0.9.3) 就行。它自带本机服务，也能[连接已有服务](../docs/desktop.md#连接已有服务)或[安装到 NAS](../docs/desktop.md#安装到-nas)。[极客版规则和手机米家 App 自动化](../docs/desktop.md#编辑自动化)各有自己的编辑入口。

如果要让外部 AI 助手通过 MCP 直接修改中枢规则，可以按下面的方式部署。

| 方式 | 进程位置 | 特点 |
|------|----------|------|
| **stdio（默认）** | 由 AI Agent 按需启动 | 最简单，零额外进程；客户端重启后需重新输入登录码 |
| **本机常驻** | 本机后台服务，仅监听 `127.0.0.1` | 登录一次网关，多个客户端共享，重开客户端无需再输登录码 |
| **私有服务器** | NAS / 家庭服务器上的 Docker | 同上，多台电脑共用一个网关登录；需设置访问 token |

本机常驻和私有服务器都使用 Streamable HTTP，服务路径为 `/mcp`。

改完部署方式后，客户端配置见下文 [客户端配置](#客户端配置)。下文命令和配置里的 `<网关 IP>`、`<服务器 IP>`、`<访问密码>` 都是占位符，换成你自己的值，尖括号不要保留。

---

## 语言

[English deployment guide](README.en.md)

网页按浏览器的首选语言显示，命令行和 MCP 按进程的系统语言显示。支持中文和英文。设置 `OH_MY_SAGE_LANG=zh` 或 `OH_MY_SAGE_LANG=en` 可指定命令行和 MCP 的语言，使用 Compose 时把它写进 `deploy/.env`，重建服务生效。没有可识别的语言时默认中文，其他明确的语言使用英文。设备名、规则正文和变量名保留原样。

## 方式一：stdio

由客户端按需拉起进程，无需部署脚本。客户端配置见下文 [客户端配置](#客户端配置)，一条命令添加的方法见 [主 README](../README.md#安装两条命令)。

`npx -y oh-my-sage-mcp` 不带版本号时用哪个版本由 npx 决定，可能沿用本机已缓存或已全局安装的版本，不保证是最新版。要升级，把参数写成 `oh-my-sage-mcp@latest` 后重启客户端；想固定版本，写成 `oh-my-sage-mcp@<版本号>`，可用版本见 [npm](https://www.npmjs.com/package/oh-my-sage-mcp?activeTab=versions)。

---

## 方式二：本机常驻

注册为当前用户登录时自动启动的后台服务，只监听回环地址，默认端口 `3790`。安装脚本随 npm 包一起发布，先全局安装：

```bash
npm install -g oh-my-sage-mcp
```

下面命令里的 `$(npm root -g)/oh-my-sage-mcp` 是全局安装目录。升级后要覆盖已有服务，请重新提供全部参数，并加 `--replace`（Windows 用 `-Replace`）。服务名限 80 个字符，以英文字母或数字开头，后面还可以用点、下划线和短横线。

默认安装 TypeScript 服务。加 `--native`（Windows 用 `-Native`）可改用 npm 包自带的 Rust 程序。脚本核对平台、SHA-256 和版本，不使用外部程序路径。Rust 默认离线。需要连接真实中枢时，安装前设置 `MIJIA_LIVE_GATEWAY=1`、`MIJIA_TRUSTED_HUB_DID`（中枢的数字 ID），并用 `-g` 或 `-GatewayUrl` 指定中枢地址。

从仓库源码安装（开发用）：在仓库根目录执行 `npm run build:mcp`，再把命令里的路径换成仓库里的 `deploy/`。

### macOS / Linux

```bash
bash "$(npm root -g)/oh-my-sage-mcp/deploy/install-local.sh" -g "http://<网关 IP>"
```

| 参数 | 说明 |
|------|------|
| `-g, --gateway` | 网关地址；不填则首次调用 `mijia_auth` 时需传 `gateway_url` |
| `-p, --port` | 监听端口，默认 `3790` |
| `-t, --token` | Bearer token，回环地址可不设 |
| `-n, --name` | 服务名，默认 `oh-my-sage-mcp` |
| `--native` | 使用 npm 包内的 Rust 程序，默认离线。省略此项时安装 TypeScript 服务 |
| `--replace` | 覆盖本服务的已有配置。请重新提供所有需要保留的参数 |
| `-u, --uninstall` | 卸载服务 |

- macOS 注册为 launchd LaunchAgent（`com.oh-my-sage.<name>`），日志在 `~/Library/Logs/<name>.log`
- Linux 注册为 systemd `--user` 服务（`Restart=on-failure`）；希望未登录时也运行，执行 `loginctl enable-linger $USER`

### Windows

```powershell
powershell -ExecutionPolicy Bypass -File "$(npm root -g)/oh-my-sage-mcp/deploy/install-local.ps1" -GatewayUrl "http://<网关 IP>"
```

在 PowerShell 里运行。`-ExecutionPolicy Bypass` 只对这一次运行生效，用来绕过 Windows 默认禁止运行脚本的设置，不会改系统配置。装了 PowerShell 7 的也可以把 `powershell` 换成 `pwsh`。

| 参数 | 说明 |
|------|------|
| `-GatewayUrl` | 网关地址，默认取 `$env:GATEWAY_URL` |
| `-Port` | 监听端口，默认 `3790` |
| `-Token` | Bearer token，回环地址可不设 |
| `-TaskName` | 计划任务名，默认 `oh-my-sage-mcp` |
| `-Native` | 使用 npm 包内的 Rust 程序，默认离线。省略此项时安装 TypeScript 服务 |
| `-Replace` | 覆盖本服务的已有任务和配置。请重新提供所有需要保留的参数 |
| `-Uninstall` | 卸载任务 |

注册为当前用户登录时启动的计划任务，无窗口运行，无需管理员权限。进程退出后一分钟内自动拉起。需要 **Node.js 20.6+**（配置通过 `node --env-file` 读取 `%LOCALAPPDATA%\oh-my-sage\<TaskName>.env`）。

两个脚本装完都会请求 `GET /healthz` 验证，并打印可直接粘贴的客户端配置。

---

## 方式三：私有服务器（Docker）

```bash
git clone https://github.com/allocnode/oh-my-sage.git
cd oh-my-sage/deploy
cp .env.example .env   # 填入 GATEWAY_URL、MCP_AUTH_TOKEN、MCP_ALLOWED_HOSTS
docker compose up -d --build
curl -s http://<服务器 IP>:3790/healthz   # {"ok":true,...} 即启动成功
```

镜像在服务器本地从源码构建。升级：在仓库目录 `git pull`，再到 `deploy` 目录重新 `docker compose up -d --build`。

`deploy/.env` 需要设置：

| 变量 | 说明 |
|------|------|
| `GATEWAY_URL` | 米家网关局域网地址，写成 `http://<网关 IP>`；只写 IP（可带端口）时自动补 `http://`，其他格式错误时服务直接退出并提示 |
| `MCP_AUTH_TOKEN` | 客户端携带的 Bearer token，`openssl rand -hex 32` 生成；**未设置会拒绝启动** |
| `MCP_ALLOWED_HOSTS` | 客户端访问服务器时用的主机名或 IP，逗号分隔，不带端口；缺失会导致 Host 校验返回 403 |
| `MCP_PORT` | 宿主机映射端口，默认 `3790` |

默认的 TypeScript 镜像为多阶段构建，运行阶段只装 MCP 实际引用的依赖（约 14 MB，不含 Next.js / antd 等 Web 端依赖）。`deploy/mcp-runtime-package.mjs` 扫描编译产物生成这份最小依赖清单。

网络要求：容器需能访问局域网内的米家网关（WebSocket），并能访问公网 `miot-spec.org`（校验设备能力时拉取 MIOT Spec）。普通端口映射即可，无需 `network_mode: host`。

---

## 小米账号登录

若只用原来的六位码，可以跳过本节。普通 npm 命令、本机安装脚本和 Docker 默认继续启动 TypeScript。以下配置适用于中国大陆米家账号、已开启极客版的主中枢（`xiaomi.gateway.hub1` 或 BE3600 Pro 网线版 `xiaomi.router.rp02`）和能访问中枢的服务器。

1. 按方式三准备 `deploy/.env`。填好 `GATEWAY_URL`、`MCP_ALLOWED_HOSTS` 和 `MCP_AUTH_TOKEN`。给中枢固定一个局域网 IPv4 地址。再用 `openssl rand -hex 32` 单独生成网页密码。
2. 在同一文件设置下列选项。DID 是主中枢的数字设备 ID，可以从已有米家设备清单核对。多个家庭时须核对家庭、型号和地址。网页聊天另填 `LLM_BASE_URL`、`LLM_API_KEY` 和 `LLM_MODEL`。

```dotenv
MCP_RUNTIME=native
MIJIA_LIVE_GATEWAY=1
MIJIA_TRUSTED_HUB_DID=<中枢设备 ID>
MIJIA_AUTO_LOGIN=1
WEB_AUTH_TOKEN=<独立网页密码>
```

3. 在 `deploy` 目录执行 `docker compose --profile web up -d --build`。网页默认监听服务器本机的 `127.0.0.1:3000`。远程使用可通过 SSH 本地转发，或配置 HTTPS 反向代理并在 `WEB_ALLOWED_HOSTS` 填入访问域名。不要将这两个服务直接暴露到公网。
4. 打开网页，输入网页密码。选「米家 App 扫码」，或选「手机验证码登录」并在小米官网完成验证。保留原页面直至连接成功。登录请求过期时重新发起。已登录小米账号的浏览器可能直接显示确认页。
5. AI 客户端按下文配置 HTTP 地址和 MCP 密码，调用 `mijia_status` 并传 `{"verify":true}`。只有 `connected` 和 `responsive` 都为真，才能确认网关有响应。`/healthz` 只能检查服务进程。

### 连接和授权

- 网页后端把待验证的授权暂存到独立的 `mijia-account` 卷。Rust 向小米核对中枢的 DID、型号和 IP，取码后连接本地中枢，通过认证并再次核对身份后才替换旧授权。中枢临时离线或繁忙时会保留新授权并重试。身份不符或授权被拒绝时暂停，需检查绑定或重新登录。自动取码需要小米授权有效且小米服务可用。
- 首次连接和重连需访问小米。已连接时复用局域网会话，每分钟在本地只读探测，连续三次超时后才重连。遇到断网、中枢暂时离线或一次性登录码失效，首次失败后等 1 分钟再试，此后每 5 分钟重试。每次都取新码，不会重复执行之前的设备动作或规则修改。
- `mijia_status` 返回 `pending` 时，`retryAfterSeconds` 会显示距下次重试还有多少秒。若显示 `stopped`，查看服务日志中 `hub login` 的失败阶段，检查授权和中枢绑定。小米账号授权被撤销或过期时需要扫码或短信验证。服务读到更新的授权或手动登录成功后，会恢复自动重连。
- `mijia_disconnect` 会断开所有共享客户端并暂停本进程的自动登录。要持续停用，把 `MIJIA_AUTO_LOGIN` 改为 `0` 并重新创建服务。仍可使用手动登录码。停用不会删除卷内授权。
- 账号卷内保存可复用的敏感凭据。只允许这两个服务访问，避免写入对话、配置示例或仓库。独立部署时将两端 `MIJIA_ACCOUNT_FILE` 设为同一私有文件的绝对路径。Linux 下父目录限服务用户访问，文件权限为 0600。网页后端另设 `OH_MY_SAGE_URL`（以 `/mcp` 结尾）和 `OH_MY_SAGE_TOKEN`。不设置这两项时，独立网页继续使用原来的连接方式。

### Rust 命令行

从源码构建用 `cargo build --locked --release --bin mijia-geek-mcp`。原生程序默认离线，连接真实中枢需设置上文的地址、DID 和 `MIJIA_LIVE_GATEWAY=1`。使用独立的 `OH_MY_SAGE_STATE_DIR` 保存草稿和写入恢复记录。已有规则修改前先读取当前版本，提交时保留 `baseHash`，布局变更也需 `baseLayoutHash`。冲突时重新读取。写入结果不明时先核对网关。

CLI 通过 `OH_MY_SAGE_URL` 和 `OH_MY_SAGE_TOKEN` 复用常驻服务。例如在仓库根目录运行以下只读检查和预演。

```bash
target/release/mijia-geek-mcp rules call mijia_status '{"verify":true}'
target/release/mijia-geek-mcp rules pull
target/release/mijia-geek-mcp rules status
target/release/mijia-geek-mcp rules push <规则文件> --dry-run
```

带原生产物的 npm 包可用 `oh-my-sage-mcp --native --http` 或设置 `OH_MY_SAGE_RUNTIME=native`。发布工作流为 Linux x64、Linux ARM64、Windows x64 打包。其他平台可设置 `OH_MY_SAGE_NATIVE_BIN` 指向同版本程序的绝对路径，另可用 `OH_MY_SAGE_NATIVE_SHA256` 指定校验值。显式选择 Rust 后若程序缺失或校验失败，启动器会报错退出。

## 客户端配置

### stdio（`mcpServers` 通用格式）

多数客户端（Claude Desktop、Cursor、Cline 等）使用 `mcpServers`：

```json
{
  "mcpServers": {
    "oh-my-sage": {
      "command": "npx",
      "args": ["-y", "oh-my-sage-mcp"],
      "env": { "GATEWAY_URL": "http://<网关 IP>" }
    }
  }
}
```

部分客户端把 server 放在自己的键下，字段名也略有不同。以 OpenCode 2 为例，同样一个 stdio server 写成：

```json
{
  "mcp": {
    "servers": {
      "oh-my-sage": {
        "type": "local",
        "command": ["npx", "-y", "oh-my-sage-mcp"],
        "environment": { "GATEWAY_URL": "http://<网关 IP>" },
        "codemode": true
      }
    }
  }
}
```

区别只在配置文件位置、外层键名和数组/字符串写法，启动命令与 `GATEWAY_URL` 的取值不变。其他客户端按各自文档对应填写。

已经 `npm install -g oh-my-sage-mcp` 全局安装的，可以把启动命令换成 `oh-my-sage-mcp`，启动更快，也不依赖网络。

### HTTP（Streamable HTTP 客户端）

本机常驻用 `http://127.0.0.1:3790/mcp`，私有服务器用 `http://<服务器 IP>:3790/mcp`：

```json
{
  "mcpServers": {
    "oh-my-sage": {
      "url": "http://<服务器 IP>:3790/mcp",
      "headers": { "Authorization": "Bearer <访问密码>" }
    }
  }
}
```

若客户端的 HTTP 配置字段名不同（如 `serverUrl`、`transport` 等），按该客户端文档对应填写；需要鉴权时把 token 放进 `headers`，未设置 token 时（本机常驻默认不设）去掉 `headers`。

OpenCode 2 的写法：

```json
{
  "mcp": {
    "servers": {
      "oh-my-sage": {
        "type": "remote",
        "url": "http://<服务器 IP>:3790/mcp",
        "oauth": false,
        "headers": { "Authorization": "Bearer {env:OH_MY_SAGE_TOKEN}" },
        "codemode": true
      }
    }
  }
}
```

部署在私有服务器时，地址里用的主机名或 IP 必须列入 `MCP_ALLOWED_HOSTS`。上例中 `OH_MY_SAGE_TOKEN` 是客户端读取的环境变量，值为服务端设置的访问密码；本机常驻未设密码时删掉 `headers`。

### 结构化结果与 Code Mode

`oh-my-sage` 通过标准 MCP `tools/list` 声明每个工具的输入和返回字段。成功时从 `structuredContent` 读取对象，`content` 仍提供文本。`response_format` 只切换文本格式。文本预览被截断时，对象仍可用；读取结果的对象超过 1,000,000 字节时，工具返回 `isError` 和缩小查询范围的提示。写入结果过大时返回 `truncated: true` 的简短回执，先核对状态，避免重复提交。

[OpenCode 2 的 Code Mode](https://opencode.ai/docs/mcp-servers/#permissions) 由客户端提供。上例显式指定 `codemode: true`，避免客户端插件把工具切回直接调用。客户端需要允许 `execute`。更新服务后，刷新客户端的 MCP 工具列表。

在 OpenCode 的 `execute` 中，先用 `search({ namespace: "oh-my-sage", query: "mijia_get_graphs" })` 查看签名，再按返回的路径调用。名称中的连字符需要用方括号。比如只把启用的规则名返回到对话：

```js
const { graphs } = await tools["oh-my-sage"].mijia_get_graphs({});
return graphs.filter(rule => rule.enable).map(rule => rule.name);
```

这里直接得到结构化对象，无需解析 Markdown。其他客户端按各自的工具调用方式使用同一组 `mijia_*` 工具。

---

## 手动启动 HTTP 模式

不借助安装脚本也可以直接前台运行：

```bash
oh-my-sage-mcp --http            # 或 MCP_TRANSPORT=http oh-my-sage-mcp
```

| 变量 | 默认值 | 说明 |
|------|--------|------|
| `MCP_TRANSPORT` | `stdio` | 设为 `http` 等同于传 `--http` |
| `MCP_HTTP_HOST` | `127.0.0.1` | 监听地址；非回环地址必须配 `MCP_AUTH_TOKEN`，否则拒绝启动 |
| `MCP_HTTP_PORT` | `3790` | 监听端口 |
| `MCP_AUTH_TOKEN` | 无 | Bearer token |
| `MCP_ALLOWED_HOSTS` | 回环地址及非通配的监听地址 | 额外允许的 Host 主机名，逗号分隔（防 DNS rebinding；回环地址始终允许） |
| `MCP_SESSION_TTL_MINUTES` | `30` | 空闲会话回收时间；没有进行中请求且超过该时长才会回收 |

监听 `0.0.0.0` 但未设置 `MCP_ALLOWED_HOSTS` 时，只接受 Host 为回环地址的请求，启动日志会给出提示。

规则草稿（`mijia_graph_draft_*`）保存在当前用户的状态目录。Windows 用 `%LOCALAPPDATA%\oh-my-sage`，其他系统用 `$XDG_STATE_HOME/oh-my-sage` 或 `~/.local/state/oh-my-sage`。可用 `OH_MY_SAGE_STATE_DIR` 指向本机私有目录，勿跨主机共享。stdio 和 HTTP 共用同一目录。

Rust 继续使用 `graph-drafts.json`，TypeScript 新草稿写入 `graph-drafts-ts.json`。升级前请用原服务完成在编草稿。新版 TypeScript 不会改写旧文件，未完成的草稿需要回到原服务继续，或重新创建。草稿 30 分钟后过期。

---

## 排障

**`GET /healthz`**

```bash
curl -s http://127.0.0.1:3790/healthz
# {"ok":true,"connected":false}
```

无需认证，`connected` 反映网关连接的实时状态。

**403 Host 不在允许列表中**

客户端用的主机名/IP 没进 `MCP_ALLOWED_HOSTS`。校验比较的是 Host 头里的主机名（不含端口），与端口映射无关。

**401 未授权**

缺少或错误的 `Authorization: Bearer <token>`；token 与服务端 `MCP_AUTH_TOKEN` 不一致。

**服务未启动**

安装脚本健康检查失败时会提示排查方法。macOS：`~/Library/Logs/oh-my-sage-mcp.log`；Linux：`journalctl --user -u oh-my-sage-mcp`；Windows：在「任务计划程序」里查看任务「oh-my-sage-mcp」的上次运行结果，或按脚本提示的命令在前台运行一次看报错；Docker：`docker compose logs oh-my-sage-mcp`。

**端口被占用**

换 `-p` / `-Port` / `MCP_PORT`，或先停掉占用 `3790` 的进程。

**登录码相关**

登录码是一次性的，认证一次（无论成败）即作废。HTTP 模式下网关只登录一次，已有会话登录过后，新客户端直接调用工具即可，无需再次 `mijia_auth`。
