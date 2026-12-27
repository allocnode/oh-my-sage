# 桌面版构建与发布

只想试用时，在 GitHub Actions 打开 **Desktop packages** 的构建记录，下载对应的 `desktop-<平台>` 和 `desktop-checksums`，解压后按下文校验。各平台完成后即可单独下载，校验文件在本次选中的平台全部成功后生成。预览产物保留 7 天。

## 从一句话到一份草稿

1. 打开安装好的应用，选择「试试走廊灯预演」。这一步完全离线。切换「预计指令」和「执行过程」核对延时卡片被第二次触发时的表现。
2. 回到对话，点击「设置模型」，填入兼容 OpenAI Chat Completions 的服务地址、模型名和所需密钥。地址填到版本号，例如 `http://127.0.0.1:1234/v1`。模型要支持工具调用和流式响应。应用不提供模型或订阅。
3. 在预演里点「在对话中讨论」，试着问「把延时改成四分钟，第二个人走过后，几点会关灯？」。助手可以生成草稿、修订整条规则或只调整延时。点击回复下方的「对比修改」查看时间线。
4. 想查看真实规则，在「服务与 Agent」连接已登录的 Oh My Sage 服务，使用其 `/mcp` 地址和访问令牌。服务端仍负责登录。临时本机服务仅供测试启动和停止，不能替代已登录的服务。旧服务可能缺少设备接口证据。「本机工具」仅检测安装情况，不修改现有配置。
5. 用「自动化」选取单条规则，或在「规则预演」导入 JSON。保存时选「另存为」，文件包含原图、候选图和测试场景。退出前请保存需要保留的修改。

家庭查询默认关闭。可单独分享当前草稿，或允许模型使用规则、设备、变量和日志查询。模型能看到本次发送的对话内容以及获准访问的数据。只有选择自己信任的服务时才开启。访问令牌、模型密钥都只在内存使用。默认退出即清除对话，手动打开「在本机保留对话」后，历史和工具结果会以明文存到当前设备。关闭会清空已保存的历史。

## 桌面与原有入口

桌面程序直接加载本地界面。Tauri 负责窗口、文件选择、模型请求和内置服务。网页与桌面共用同一套对话引擎、上下文压缩与工具定义，运行环境分别提供网络和会话存储。桌面只开放指定的查询与校验工具，由 Rust 再检查一遍。规则计算与 CLI 共用 `mijia-rules`。

安装包不需要 Node.js、Next.js 服务器或单独的网页。旧的网页入口继续兼容原有部署，桌面程序不会导入网页密钥、接管旧会话或替换现有服务。试用阶段不下发修改，不启停真实规则，不控制设备。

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
- 工作流进入默认分支后，可在 **Desktop packages → Run workflow** 选择表中任一平台或 `all`。该入口不发布 npm 包或 GitHub Release。
- [release.yml](../.github/workflows/release.yml) 调用全部六个平台。推送与源码版本一致的正式标签（如 `v0.8.0`）会触发发布。手动运行 **Release** 默认只演练，补发需选择已有正式标签并启用 `publish`。分支和带预发布后缀的标签不能发布。
- 发布前同步仓库根目录和桌面端的 npm、Cargo 版本与锁文件，以及 `tauri.conf.json`。Windows 的 `bundle.windows.wix.version` 前三段与应用版本一致，四段上限依次为 255、255、65535、65535。预览版 `0.8.0-preview.1` 采用 `0.8.0.1`。正式发布会复核 12 个安装包的文件名和散列值，复用原 npm 可信发布流程，再把安装包和 `SHA256SUMS` 放进同一个 GitHub Release。

## 签名与校验

只在 **Release** 使用正式标签时提供以下可选 Actions Secrets。没有证书时 Windows 生成未签名包，macOS 使用临时签名且不公证。系统可能提示无法验证开发者。每组凭据要么全部提供，要么全部留空。

| 用途 | Secrets |
| --- | --- |
| Windows 签名 | `WINDOWS_CERTIFICATE`（PFX 的 Base64）、`WINDOWS_CERTIFICATE_PASSWORD` |
| macOS 签名 | `APPLE_CERTIFICATE`（P12 的 Base64）、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` |
| macOS 公证 | 在签名基础上提供 `APPLE_ID`、`APPLE_PASSWORD`（应用专用密码）、`APPLE_TEAM_ID` |

只下载单个文件时，在 Windows 上用 `Get-FileHash -Algorithm SHA256 <文件路径>`，在 macOS 上用 `shasum -a 256 <文件路径>`，在 Linux 上用 `sha256sum <文件路径>`，与 `SHA256SUMS` 中同名条目核对。

要复查整次构建，请把所选平台的安装包与 `SHA256SUMS` 放在同一空目录，在对应版本的源码根目录运行 `node scripts/desktop-packages.mjs verify all <目录>`。单平台构建将 `all` 换成该平台参数。缺包、混入其他版本、多余文件和校验值变化都会使检查失败。
