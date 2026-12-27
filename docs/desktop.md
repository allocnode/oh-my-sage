# Oh My Sage 桌面应用 · 0.8.0

[English](#desktop-app) · [连接已有服务](#连接已有服务) · [安装到 NAS](#安装到-nas) · [NAS 离线导入](#offline-image) · [本地开发](#本地开发)

从 [GitHub Release v0.8.0](https://github.com/allocnode/oh-my-sage/releases/tag/v0.8.0) 下载 Windows、macOS 或 Linux 安装包和 [SHA256SUMS](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.0/SHA256SUMS)，打开安装包前先[核对校验值](#签名与校验)。系统可能提示无法验证开发者。

## 第一次打开

安装包自带服务，无需另装 Node.js 或网页。想先看效果，可以离线试试走廊灯预演。

1. **选运行位置。** 第一次用选「在本机运行」，不用设置访问密码。有系统托盘时，关窗口后本机服务可以继续运行，托盘菜单可彻底退出。可选「登录电脑后自动启动」。想关机后多台电脑仍能共用登录，选「安装到 NAS」。已经写进中枢的原生规则一直由中枢执行。
2. **登录米家。** 需中国大陆账号和已开启极客版的主中枢。用米家 App 扫码确认，或只在小米官网输入短信验证码。核对家庭和主中枢后点连接。登录状态保留在运行服务的电脑或 NAS 上。
3. **选助手。** 可直接用已经登录的 Codex、OpenCode 或 Claude Code 命令行，用量计入原账号，无需另填密钥。也可以配置支持流式响应和工具调用的 OpenAI 兼容接口，或跳过助手。选一条自动化，点「在对话中讨论」，修改后在本机预演、另存 JSON。助手只能查询家庭数据，不能下发草稿、启停规则或控制设备。

**隐私。** 家庭查询默认关闭，可以只分享附加的草稿。开启后助手可查询设备、规则、变量和日志。助手及其模型服务商可能收到并保留对话和获准分享的数据。启用「在本机保留对话」会以明文保存对话及工具结果，关闭后清除已保存的历史。

登录页的[米家 App 图标](https://app.mi.com/details?id=com.xiaomi.smarthome)来自小米应用商店，仅用于识别扫码应用，权利归原权利人所有。

## 连接已有服务

如果上次选了「记住密码」，应用会先尝试恢复连接。系统凭据库只保存这台服务的地址和连接凭据。用新密码登录时，保存的是服务返回的令牌。换地址不会带上保存的凭据。

- **在列表里选。** 应用会先列出本机 Codex、OpenCode 配置中的服务，再列出局域网发现的服务。核对来源和地址，看到「直接连接」就能用原配置登录。应用不会把令牌显示在界面里，也不会自动保存这次连接。需要保存时，打开「服务与 Agent」里的「用系统凭据库记住连接」。
- **手动连接。** 选「使用其他服务」或「已经安装过，手动连接」。只有一个候选地址时，应用会帮你填好。只填 IP 时，默认端口是 `3790`。NAS 用其他端口时，填 `IP:端口` 或完整服务地址。修改地址会保留你刚输入的密码，点「连接」前请核对。旧版服务的访问令牌直接填在「访问密码」栏。
- **用一次性配对码。** 如果服务支持配对，在已连接的电脑上打开「服务与 Agent」→「配对新电脑」。新电脑点「高级选项」→「使用一次性配对码」，5 分钟内输入，只能用一次。

<details>
<summary>哪些配置能直接连接？</summary>

应用读取用户目录中的 Codex `config.toml` 和 OpenCode `opencode.jsonc` 或 `opencode.json`，只识别已启用的米家或 Oh My Sage HTTP 服务。地址须指向本机或内网 IP，路径须为 `/mcp`，配置中须有明确的静态 `Authorization: Bearer` 请求头。点击后，应用会重新核对来源和地址。它不会运行命令，也不会展开文件或环境变量引用。`/mcp/lite` 只用于提示地址，不能用它的凭据连接 `/mcp`。

</details>

## 设备与控制

连上 0.8.0 的 Rust 服务后，在「设备」里选房间、查本地连接、打开健康检查。给设备取别名、加收藏或设置离线例外，只改这台服务的偏好。比如一个冬天会收起来的插座，可以选「偶尔拔下」。中枢报的离线数仍然可查。型号或中枢变了，例外就失效。连接较早版本的服务时，仅显示它支持的功能。

要查灯为什么没关，可以先看房间传感器的上报时间，再打开规则追踪。快照对比只统计实际采集到的数据。历史空白表示缺少观测，不能据此判断设备关机。桌面托管和新安装的 NAS 服务默认最多保留 7 天、20 万条本地观测。用 `OH_MY_SAGE_HISTORY_DAYS=0` 停止持久记录。独立命令行服务默认只保留会话数据。

- **本地读写**。按[中枢直连说明](native-mips.md)配置独立证书。扫码只授权极客版。设备控制默认关闭，需要服务端开启 `MIJIA_LOCAL_CONTROL=1` 并逐项授权设备属性或动作。桌面端要先预览再确认。助手没有确认权限。MCP 客户端可直接发出已授权的执行请求，请妥善保管服务凭据。
- **中央空调**。仅适配已验证的 `090615.gateway.ktvrf` 本地二级网关和 `090615.aircondition.ktf` 内机。设置 `MIJIA_VRF_FILE` 指向私有 JSON，字段为 `hub_did`、`parent`、`host`、`token`、`units` 和 `controls`。每台内机需提供已有的 `did`、`name`、`roomName`。网关密钥只留在服务端。可分别授权开关、模式、设定温度和风速。
- **摄像机**。用 `MIJIA_CAMERA_DID` 指定主机。常看位走本地中枢，编辑和转到位置分别校验 10.1、10.2 的授权。云台角度、点动和校准需要另配 `MIJIA_CAMERA_FILE`，按需向小米申请临时会话，断网不可用。预检不会登录相机，后台没有定时校准或画面采集。主机支持 `chuangmi.camera.061a01`。另两款支持常看位和角度查询，设置见下文。

## 安装到 NAS

需要 Linux x64 或 ARM64、Docker 和 Compose。请核对 NAS 的内网 IPv4 地址。**桌面与 NAS 之间使用明文 HTTP，只在可信家庭网络中使用，别把端口开放到公网。**

- **通过 SSH 安装。** 电脑需有 OpenSSH。先核对主机指纹，再用可直接运行 Docker、能写入主目录的 NAS 账号。可用密码、密钥或 SSH Agent。安装器不保存 SSH 密码。它会选择空闲端口，新建独立项目和数据卷，启动容器后进入密码设置。
- **导入 Compose 文件。** 选择空闲端口，保存 `compose.yml`，在 NAS 容器管理器里新建项目并导入。文件含一次性配对码，请妥善保管。拉不到镜像时先[离线导入](#offline-image)。等容器健康后，回到桌面点「服务已启动，设置访问密码」。

第一次安装时，为 Oh My Sage 设置一个 8 到 128 个字符的访问密码，首尾不能有空格。再输入一遍，点「设置密码并继续」。应用会自动配对，无需抄写配对码。记下界面显示的地址和端口，以后[连接其他电脑](#连接已有服务)时用得上。若设置时连接中断，先试着用刚设置的密码重新连接。

## Desktop app

Download the installer for Windows, macOS or Linux and [SHA256SUMS](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.0/SHA256SUMS) from [GitHub Release v0.8.0](https://github.com/allocnode/oh-my-sage/releases/tag/v0.8.0). Compare your installer’s SHA256 with the matching entry. Use `Get-FileHash -Algorithm SHA256 <path>` on Windows, `shasum -a 256 <path>` on macOS or `sha256sum <path>` on Linux. Your computer may warn that it can’t verify the developer.

1. **Choose where to run.** **Run locally** uses the bundled service. You don’t need an access password. On systems with a tray, you can close the window and quit later from the tray. Launch at sign-in is optional. **Install on NAS** keeps the service available when your computer is off. Existing hub automations run on the hub.
2. **Sign in.** Use a mainland China Xiaomi account and a supported main hub with Geek mode enabled. Scan with Xiaomi Home or enter the SMS code only on Xiaomi’s website. Check the home and hub before connecting. The session stays on the computer or NAS running the service.
3. **Choose an assistant.** A signed-in Codex, OpenCode or Claude Code CLI uses its existing account and quota. No additional key is needed. You can also use an OpenAI-compatible endpoint with streaming and tool calls, or skip this step. Select an automation and choose **Discuss**. Simulate changes and save a local JSON draft. The assistant cannot deploy drafts, toggle rules or control devices.

**Privacy.** Home queries are off by default. Share just the attached draft, or allow queries about devices, rules, variables and logs. Assistants and model providers may receive and retain chats and shared data. **Remember chats on this device** saves chats and tool results in plain text. Turning it off clears saved history.

### Connect to an existing service

If you chose **Remember password**, the app tries to reconnect first. Your computer’s credential store holds the service address and its credential. For password sign-in, that credential is a token issued by the service. The app won’t send it to a different address.

- **Choose a service.** The app lists local Codex and OpenCode settings before services it finds on your network. Check the source and address, then select **Connect directly** if available. This keeps the token out of view and doesn’t save a copy by default. To save the connection, turn on **Remember connection** under **Services & agents**.
- **Connect manually.** Choose **Use another service** or **Connect manually**. The app fills in the address if it finds just one match. An IP address alone uses port `3790`. For a different port, use `IP:port` or the full service URL. Editing the address keeps the password you just typed, so check the destination before clicking **Connect**. For older servers, enter the original access token in the password field.
- **Use a one-time code.** If the service supports pairing, select **Services & agents → Pair another computer** on a connected computer. On the new computer, choose **Advanced options → Use a one-time code**. The code works once within five minutes.

<details>
<summary>Which settings allow a direct connection?</summary>

The app checks your Codex `config.toml` and OpenCode `opencode.jsonc` or `opencode.json` for enabled Mijia or Oh My Sage HTTP services. A direct connection requires a loopback or private IP address or `localhost`, the exact path `/mcp` and an unambiguous static `Authorization: Bearer` header. The app checks the source and address again when you click. It never runs commands or expands file or environment references. An `/mcp/lite` entry can suggest an address, but its credential can’t be reused for `/mcp`.

</details>

### Device access

Connect to the 0.8.0 Rust service to browse rooms, open health checks, compare snapshots and trace a rule. An older service only shows the tools it advertises. Favorites, groups, aliases and offline exceptions belong to the selected hub. An exception must match the device ID and model. It does not change the raw offline count.

A gap in history means there is no observation for that interval. Managed desktop and new NAS installations retain up to seven days and 200,000 observations. Set `OH_MY_SAGE_HISTORY_DAYS=0` to disable persistence. Standalone servers default to session history.

- For live readings, configure [native MIPS](native-mips.md#english). Xiaomi Home sign-in alone does not issue that certificate. Writes are disabled unless the service has `MIJIA_LOCAL_CONTROL=1` and the required grants. In the desktop app, review the preview and confirm the specific action. The assistant cannot confirm. Direct MCP clients can request execution under the server's grants.
- For a local `090615.gateway.ktvrf` bridge, point `MIJIA_VRF_FILE` at a private JSON file with `hub_did`, `parent`, `host`, `token`, `units` and `controls`. Each `090615.aircondition.ktf` unit needs its existing `did`, `name` and `roomName`. Grant power, mode, temperature and fan individually.
- Presets use MIPS, with separate grants for editing (10.1) and recalling (10.2). For angle queries, nudging or calibration, the local camera connection requires a short-lived Xiaomi authorization. The service only requests it on demand. No background camera sessions, calibration schedules or image processing run here.

| 服务端设置 / Server setting | 说明 / Details |
| --- | --- |
| `MIJIA_CAMERA_DID` | 主摄像机 / Primary camera · `chuangmi.camera.061a01` |
| `MIJIA_CAMERA_PEERS` | 可选的 JSON 数组 / Optional JSON array of `[did, model]` pairs · `xiaomi.camera.083ac1` or `xiaomi.camera.pc02` |
| `MIJIA_CAMERA_FILE` | 仅直连需要 / Direct connection only · private JSON with `account`, `pass_token`, `did`, `model`, `ip` and `mac`. Optional `peers` entries contain `did`, `model`, `ip` and `mac`. |

使用服务内的绝对路径。私有文件只供服务账号读取，不要发送到聊天或放进安装包。Use absolute paths inside the service. Keep private files readable only by the service account, outside chat and packages.

### Install on NAS

Use a Linux x64 or ARM64 NAS with Docker and Compose. Verify its private IPv4 address. **Desktop traffic to the NAS uses unencrypted HTTP. Only use a trusted home network. Never expose the port to the internet.**

- **Install over SSH.** Install OpenSSH on the computer. Verify the NAS fingerprint and use an account with a writable home directory and direct Docker access. Use a password, key or SSH agent. The installer does not save SSH passwords. It picks a free port, creates a separate project and volumes, starts the container and opens password setup.
- **Import a Compose file.** Pick a free port and save `compose.yml`. Import it as a new project in the NAS container manager. Keep the file private. It contains a one-time code. If the image is unavailable, [import it offline](#offline-image) first. Once the container is healthy, choose **Continue to password setup** in the app.

Choose an Oh My Sage access password of 8 to 128 characters with no leading or trailing spaces. Enter it twice and select **Set password and continue**. The app pairs automatically. Keep the address and port shown on screen for [other computers](#connect-to-an-existing-service). If the connection drops during setup, try reconnecting with the password you just chose.

## Offline image

如果 NAS 拉不到 `ghcr.io/allocnode/oh-my-sage:0.8.0`，请按架构下载下表中同一行的两个文件，放在 NAS 的同一目录。进入该目录，校验并载入镜像后再安装。ARM64 请把命令里的 `amd64` 换成 `arm64`。

If the NAS can’t pull the image, download both files for its architecture into the same directory on the NAS. Run the commands below in that directory before installing. On ARM64, replace `amd64` with `arm64`.

| 架构 / Architecture | 镜像 / Image | 校验文件 / Checksum |
| --- | --- | --- |
| Linux AMD64 (x64) | [oh-my-sage_0.8.0_linux-amd64.tar.gz](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.0/oh-my-sage_0.8.0_linux-amd64.tar.gz) | [AMD64 SHA256](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.0/oh-my-sage_0.8.0_linux-amd64.tar.gz.sha256) |
| Linux ARM64 | [oh-my-sage_0.8.0_linux-arm64.tar.gz](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.0/oh-my-sage_0.8.0_linux-arm64.tar.gz) | [ARM64 SHA256](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.0/oh-my-sage_0.8.0_linux-arm64.tar.gz.sha256) |

```sh
image=oh-my-sage_0.8.0_linux-amd64.tar.gz
sha256sum -c "$image.sha256" && docker load -i "$image"
```

## 本地开发

桌面端位于 `apps/desktop`，使用独立的 npm 锁文件和 Rust 工作区。它复用仓库里的共享源码和 Rust CLI。只需安装桌面依赖。共享源码新增外部依赖时，请同时检查桌面版的 `package.json`、TypeScript 路径和 Vite 去重配置。CI 在根目录没有 `node_modules` 的情况下运行测试和生产构建。

准备 Node.js 22、Rust 1.99.1 和本机的 Tauri 2 编译环境。Windows 需要 MSVC、Windows SDK 和 WebView2，macOS 需要 Xcode 开发工具，Ubuntu 的系统包见 [desktop.yml](../.github/workflows/desktop.yml)。从仓库根目录执行以下命令。**Windows PowerShell 下请将 `npm` 换成 `npm.cmd`**，确保 `--` 后的参数完整传给 Tauri。

```sh
npm --prefix apps/desktop ci --include=dev
npm --prefix apps/desktop run test
node scripts/desktop-sidecar.mjs --debug
npm --prefix apps/desktop run tauri -- dev
```

生成本机安装包时，先重新编译同一架构的发布版 CLI，再运行 Tauri。下面以 Windows 为例。macOS 和 Linux 分别把 `nsis,msi` 换成 `dmg` 和 `deb,rpm,appimage`。

```sh
node scripts/desktop-sidecar.mjs
npm --prefix apps/desktop run tauri -- build --bundles nsis,msi -- --locked
```

默认输出在 `apps/desktop/src-tauri/target/release/bundle/`。指定 `--target` 时，两条命令须使用同一 Rust 目标，输出目录在 `target/<目标>/release/bundle/`。修改 Rust CLI 后要重新运行第一条命令，避免打包旧文件。

## GitHub Actions

[desktop.yml](../.github/workflows/desktop.yml) 只构建和校验。GitHub 托管的各平台 Runner 会编译匹配架构的 CLI，离线测试 MCP 通信，构建安装包并执行桌面 Rust 测试。安装包和独立发布的 npm CLI 使用各自的构建矩阵。

| 平台参数 | 架构 | 安装包 |
| --- | --- | --- |
| `windows-x64` | Windows x64 | EXE、MSI |
| `windows-arm64` | Windows ARM64 | EXE、MSI |
| `macos-intel` | macOS Intel | DMG |
| `macos-arm64` | macOS Apple Silicon | DMG |
| `linux-x64` | Linux x64 | DEB、RPM、AppImage |
| `linux-arm64` | Linux ARM64 | DEB、RPM、AppImage |

- 推送到 `preview/0.8.0-desktop` 时默认只检查版本、打包脚本和前端。最后一条提交信息含 `[desktop-win]` 时只打 Windows x64 包，含 `[desktop-build]` 时打全部 12 个包。
- 在同一分支，最后一条提交信息含 `[nas-build]` 时，[desktop-nas.yml](../.github/workflows/desktop-nas.yml) 分别构建 AMD64 和 ARM64 镜像，离线测试首装、配对和重启，再归档镜像和各自的 `.sha256` 文件。分支构建不推送 GHCR。
- 手动运行 **Desktop packages** 可选表中任一平台或 `all`，只构建和校验安装包。
- 发布前同步仓库根目录和桌面端的 npm、Cargo 版本与锁文件，以及 `tauri.conf.json`。Windows 的 `bundle.windows.wix.version` 前三段与应用版本一致，四段上限依次为 255、255、65535、65535。0.8.0 的 MSI 版本为 `0.8.0.6`。
- 推送与源码版本一致的正式标签（如 `v0.8.0`）触发 [release.yml](../.github/workflows/release.yml)。工作流调用桌面、NAS 和原生 CLI 构建。NAS 工作流核对归档和架构，直接用测试过的两个镜像组装多架构镜像，推送到 GHCR 的版本标签，不更新 `latest`。
- 发布任务等 npm 包、桌面和 NAS 构建通过后，复核 12 个安装包及两份 NAS 镜像的校验值。它通过 npm 可信发布上传已测试的包，若同版本已存在则跳过 npm 上传。GitHub Release 包含 12 个安装包、`SHA256SUMS`、两份 NAS 离线镜像和各自的 `.sha256` 文件。
- 手动运行 **Release** 默认只演练。补发需选择已有正式标签并启用 `publish`。分支和带预发布后缀的标签不能发布。

## 签名与校验

只在 **Release** 使用正式标签时提供以下可选 Actions Secrets。没有证书时 Windows 生成未签名包，macOS 使用临时签名且不公证。系统可能提示无法验证开发者。每组凭据要么全部提供，要么全部留空。

| 用途 | Secrets |
| --- | --- |
| Windows 签名 | `WINDOWS_CERTIFICATE`（PFX 的 Base64）、`WINDOWS_CERTIFICATE_PASSWORD` |
| macOS 签名 | `APPLE_CERTIFICATE`（P12 的 Base64）、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` |
| macOS 公证 | 在签名基础上提供 `APPLE_ID`、`APPLE_PASSWORD`（应用专用密码）、`APPLE_TEAM_ID` |

只下载单个文件时，在 Windows 上用 `Get-FileHash -Algorithm SHA256 <文件路径>`，在 macOS 上用 `shasum -a 256 <文件路径>`，在 Linux 上用 `sha256sum <文件路径>`，与 `SHA256SUMS` 中同名条目核对。

要复查整次构建，请把所选平台的安装包与 `SHA256SUMS` 放在同一空目录，在对应版本的源码根目录运行 `node scripts/desktop-packages.mjs verify all <目录>`。单平台构建将 `all` 换成该平台参数。缺包、混入其他版本、多余文件和校验值变化都会使检查失败。
