# ![Oh My Sage：想怎么改家里的自动化，说给 AI 听](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/01-hero-zh.png)

**简体中文** · [English](README.en.md) · [安装细节](deploy/README.md) · [版本记录](https://github.com/allocnode/oh-my-sage/releases)

**[下载 Oh My Sage 0.8.1](https://github.com/allocnode/oh-my-sage/releases/tag/v0.8.1)** · [Windows x64 EXE](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.1/Oh-My-Sage_0.8.1_windows-x64.exe) · [Mac Apple silicon DMG](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.1/Oh-My-Sage_0.8.1_macos-arm64.dmg) · [Mac Intel DMG](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.1/Oh-My-Sage_0.8.1_macos-intel.dmg) · [Linux 和其他安装包](https://github.com/allocnode/oh-my-sage/releases/tag/v0.8.1)

发布页还提供 NAS 离线镜像（AMD64、ARM64）和 SHA256 校验文件。

**想改家里的自动化，直接告诉 AI。装上 Oh My Sage，AI 就能帮你在米家极客版里选卡片、连线，改旧规则，也能从头搭一条新的。**

## 你家是不是也这样？

![四件烦心事，看电影时灯灭了，排风扇响了一夜，周末一早窗帘拉开，半夜灯自己亮了](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/02-troubles-zh.png)

窝在沙发上看电影，半天没动，灯就灭了。你冲传感器挥挥手，灯又亮了。过了几分钟，还得再挥一次。

手机里明明有条「人走关灯」。你打开米家极客版，却要从一堆卡片和连线里，找出到底是哪一步把「没动」当成了「没人」。

## 现在，说一句话就行

![左边是自己连的一团乱线，右边是说一句话之后排好的三张卡片](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/03-say-it-zh.png)

> 客厅没人满十分钟再关灯。中途有人回来，就重新算。

比如你用的是 Codex、Claude Code 或 OpenCode。接上 Oh My Sage，它就能查你家的传感器，找出「人走关灯」那条规则，跟你商量怎么改。

用米家自己的卡片搭好后，自动化就存在米家中枢里。电脑关了，它照样干活。

## 四件家里的小事，看看怎么说

每张图下面的那句话，改几个字就能直接发给 AI。

### 看电影的时候，灯别灭

![同样坐着不动，一种传感器以为没人，另一种知道你还在](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/04-movie-light-zh.png)

> 我坐着看电影，客厅灯老是自己灭。帮我找出是哪条自动化关的，改成真的没人了，再等十分钟关。先告诉我你打算怎么改，我同意了再动。

灯会灭，常常是因为传感器只认得「有人在动」。你坐着不动，它就当屋里没人。这时候把十分钟改成半小时也没用，片子长一点照样会黑。

所以要先让 AI 查清楚，客厅装的是哪种传感器。能认出「有人坐着」的，就靠它来判断。只认得走动的，光改时间解决不了，可以和 AI 商量换个办法，比如看电影时先不让这条自动化关灯。

### 洗完澡，湿气散了再关排风扇

![浴室湿度先升后降，排风扇在超过 75% 时打开，低于 60% 满五分钟后关掉](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/05-bathroom-fan-zh.png)

> 浴室湿度超过 75% 就开排风扇，降到 60% 以下满五分钟再关。要是我自己开的，别替我关。

先让 AI 查一下，极客版能不能读到湿度、开关排风扇。如果分不清是谁开的，先保留手动关风扇，别让它误关。

75% 和 60% 只是举例，每家浴室不一样。用两天觉得关早了，就再说一句：「关之前多吹十分钟。」

### 周末让窗帘晚点开

![工作日七点全开，周末九点先开一条缝，九点十分再全开](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/06-weekend-curtain-zh.png)

> 卧室窗帘周一到周五还是七点开。周末改成九点先开一条缝，十分钟后再全拉开。这十分钟里我要是又把它关上了，当天就别再开。

有的窗帘电机只能全开全关，停不到一条缝的位置。让 AI 先查一下你家这台行不行，再动手。

### 半夜灯自己亮了，怎么回事？

![翻看昨晚的运行记录，找到十一点零二分跑过的那条自动化](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/07-night-light-zh.png)

> 昨晚十一点左右，客厅灯自己亮了。帮我查查，那会儿有没有哪条自动化开过它。

AI 可以翻中枢留下的记录，查昨晚那段时间，哪条自动化发过开灯指令。找到了，还能顺着往前看，是哪张卡片触发的。

没查到记录，也可能是日志已经被覆盖了。至于当时有没有人按墙上的开关，光靠这份记录说不准。

## 用 MCP 让 AI 改一条自动化

![四步，你说，它查，你点头，存进中枢](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/08-how-it-works-zh.png)

1. **你说想要什么。** 不用懂卡片，像跟家里人说话那样讲就行。
2. **它去查你家的情况。** 有哪些设备，哪个传感器用得上，以前有没有别的自动化也在管这盏灯。
3. **它讲给你听，你点头。** 打算怎么做，会改到哪几条。
4. **它把自动化存进中枢。** 让它先检查线有没有连错、设备支不支持。刚在手机上改过同一条的话，记得让 AI 重新读一遍。

新建的自动化保存后默认启用，条件满足时就会执行。通过 MCP 修改规则时，助手不一定会先问你。想先看一眼，记得加上这句。

> 先告诉我你打算怎么改，我同意了再动。

## 有些事，AI 也变不出来

![台灯可以被调暗，却不会告诉中枢自己变暗了；改成双击墙上的开关就行](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/09-cannot-zh.png)

比如你想：「我把台灯调暗，窗帘就跟着拉上。」有的台灯能听话变暗，但你用手调暗它时，它不会告诉中枢。中枢不知道，窗帘就不会动。

换个办法就行：双击墙上的无线开关，台灯变暗，窗帘一起拉上。AI 能查出你家的设备支持哪种做法。

另外，AI 也会听错、做错。中枢回一句「收到」，也不等于灯真的亮了。每次做好以后，自己走一遍试试。

## 开始前，看看家里有没有这三样

![三样东西，开了极客版的米家中枢，一台电脑，电脑上的 AI 助手](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/10-what-you-need-zh.png)

1. **能开「自动化极客版」的米家中枢。** 在米家 App 里点开你的中枢网关，再点右上角「···」，能找到「自动化极客版」就行。找不到，就暂时用不了。
2. **一台电脑。** 要和中枢连在同一个家庭网络里。平时可以关机，要改自动化时再打开。
3. **用 MCP 改规则时，需要电脑上的 AI 助手。** 比如 Codex、Claude Code、Cursor 或 OpenCode。只在网页或手机上聊天的 AI 用不了下面的装法。用桌面应用预演，可以跳过这一步。

Oh My Sage 免费。AI 助手按它自己的套餐收费。

## Oh My Sage 0.8.1 的两种用法

![接入 AI 助手，可修改中枢里的自动化。桌面应用可预演并保存本地草稿](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@4463bef9f9336b8c14687778774611c004725b74/docs/images/11-two-ways-zh.png)

| | 接入 AI 助手 | 桌面应用 |
| --- | --- | --- |
| 适合做什么 | 让 AI 新建、修改或停用自动化 | 改改时间和条件，先看看会发生什么 |
| 改动存在哪儿 | 米家中枢，保存后就能运行 | 电脑上的草稿，不会改中枢里的规则 |
| 第一次怎么连 | 按下面的装法，填中枢地址和 6 位极客版登录码 | 在本机运行，用米家 App 扫码或短信登录，也能连接已有服务 |

### 接入 AI 助手，用 MCP 改自动化

<a id="安装两条命令"></a>

**第一步，抄下中枢的地址。**

![在米家 App 里依次点中枢网关、右上角三个点、自动化极客版，就能看到地址和登录码](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/12-find-code-zh.png)

在米家 App 打开主中枢，点「···」→「自动化极客版」，打开开关。抄下这一页的地址，例如 `192.168.1.10`。6 位登录码到第三步再看。

**第二步，让 AI 助手自己装。**

把下面这段话发给你平时用的 AI 助手，把最后一行换成你刚抄下的地址。

```text
帮我装好 Oh My Sage，让你能查我家的米家设备，帮我改极客版里的自动化。

项目在 https://github.com/allocnode/oh-my-sage
请按 README 里给 AI 助手安装 MCP 的说明，安装 oh-my-sage-mcp 和 mijia-automation。
只给当前助手安装。需要 Node.js 22.20.0 或更新版本和 Git，缺哪个就帮我装哪个。
装完告诉我怎么连上去。先别动我家的自动化。

我家中枢的地址是 <网关 IP>
```

**第三步，连上家里。**

重启 AI 助手。回到米家 App 刚才那一页，看一眼现在的 6 位登录码，然后对 AI 说：

> 帮我连上米家极客版，登录码是 `<登录码>`。看看客厅有哪些灯和传感器，先别改任何东西。

能列出你家客厅的设备，就连上了。

这个登录码只能用一次。上面这种装法，AI 助手重启后通常需要重新取码。不想每次都拿，可以[让 Oh My Sage 一直在电脑后台开着](deploy/README.md#方式二本机常驻)。

<details>
<summary>自己动手给助手装 MCP 和 Skill</summary>

1. 装好 [Node.js](https://nodejs.org/)（22.20.0 或更新的版本）和 [Git](https://git-scm.com/)。
2. 打开输入命令的窗口。Windows 按一下键盘上的 Win 键，输入 `cmd`，按回车。Mac 打开「终端」。
3. 把第一条命令里的 `<网关 IP>` 换成你抄下的地址，尖括号也去掉。两条命令依次粘贴，每条都按回车。遇到选择列表时，只勾选你在用的那个助手。

```bash
npx -y add-mcp oh-my-sage-mcp -g -n oh-my-sage --env "GATEWAY_URL=http://<网关 IP>"
```

```bash
npx -y skills add allocnode/oh-my-sage --skill mijia-automation -g
```

第一条让 AI 助手连得上中枢，第二条教它怎么搭极客版的卡片。列表里没有你的 AI 助手，看[手动设置的方法](deploy/README.md#客户端配置)。

</details>

### 桌面应用，先预演再保存草稿

1. 从 [GitHub Release v0.8.1](https://github.com/allocnode/oh-my-sage/releases/tag/v0.8.1) 下载适合你电脑的安装包。大多数 Windows 电脑选 x64 EXE。Mac 按芯片选 Apple silicon 或 Intel 版 DMG。
2. [核对 SHA256](docs/desktop.md#签名与校验) 后打开安装包。系统可能会提示无法验证开发者。
3. **先玩一个例子。** 打开后点右上角「先体验一下」，再点「试试走廊灯预演」。不用登录，也不用 AI 助手。

![半夜去倒水，原来两分钟就关，回来时走廊是黑的；改成五分钟，灯一直亮到 00:07](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/13-hallway-preview-zh.png)

半夜 23:59，你经过走廊去倒水，00:02 往回走。原来灯亮两分钟就关，00:01 已经黑了。改成五分钟，你回来时灯还亮着，而且会重新计时，到 00:07 才关。

这就是「预演」。先在电脑上算一遍，家里的灯不会动。

**想看看自己家的规则？** 点左下角「开始连接米家」，选「在本机运行」。不用设置访问密码，用米家 App 扫码，核对家庭和中枢就行。目前支持中国大陆小米账号和小米中枢网关（型号 `xiaomi.gateway.hub1`）。如果电脑上已经登录了 Codex、OpenCode 或 Claude Code 命令行，可以直接选用，也可以跳过。

打开「自动化」，挑一条有延时的，改改时间，看结果会怎么变。有些卡片还算不了，遇到时应用会提示你。可以把改好的规则另存为本机草稿。设备控制默认关闭，另行配置并授权后，手动确认会操作真设备。

**家里有 NAS？** [第一次安装](docs/desktop.md#安装到-nas)时，自己设一个 8 到 128 个字符的访问密码，再输一遍确认，应用会自动配对。以后换电脑，用服务地址和这个密码就能连。只填 IP 默认用端口 `3790`，安装时选了别的端口就填 `IP:端口`。

如果之前记住了连接，应用会先试着连回原来的服务。它也会查找本机 Codex、OpenCode 里的配置。看到「直接连接」时，核对来源和地址再点。也可以手动连接，旧服务的访问令牌填在密码栏，一次性配对码在「高级选项」里。[哪些配置能直接连接？](docs/desktop.md#连接已有服务)

## 装好以后，还可以这样问

| 你想做的事 | 直接发给 AI |
| --- | --- |
| 弄清楚家里都有什么 | 看看我家现在有哪些自动化，用大白话讲讲每条是干什么的。先别改。 |
| 大门没关好，提醒我 | 大门开了两分钟还没关，就让小爱音箱提醒一声。晚上十点以后别出声。先看看我家的设备能不能做到。 |
| 换了新传感器 | 玄关换了个新传感器。帮我找出还在用旧传感器的自动化，先列给我看，等我同意再改。 |
| 有一条不灵了 | 「回家开灯」昨天没反应。帮我看看它卡在哪一步。 |
| 出门几天，先停一停 | 把「早上开窗帘」先停掉，别删，我回来再打开。 |

## 用之前，先知道这几件事

- **AI 会看到你家的信息。** 它查到的设备名字、自动化内容和运行记录，可能会交给你选择的模型服务商处理。桌面应用默认不让 AI 查这些，要你自己打开。
- **小米密码和短信验证码，不要发给 AI。** 扫码请用米家 App。短信验证码只在小米官网登录页填写，别和极客版的 6 位登录码弄混。
- **自动化删了就找不回来。** 没把握就先停用。要大改之前，先让 AI 把原来那条完整存一份到电脑上。
- **只在自己家的网络里用。** 不要在路由器上把它开放给外面，免得陌生人也能连进来。

## 常见问题

![电脑关机后，米家中枢继续执行原生自动化](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/14-offline-zh.png)

<details>
<summary>电脑关机了，自动化还管用吗？</summary>

管用。用米家自己的卡片做好的自动化存在中枢里，由中枢来运行。电脑只在你想查、想改的时候才用得上。

</details>

<details>
<summary>会不会弄乱我以前做好的自动化？</summary>

它可以只改一条自动化里的某几张卡片，其他卡片留在原来的位置。不过 AI 有可能听错，Oh My Sage 也没有「撤销」按钮。第一次用，先挑一条不要紧的试试，并且让它先讲再动手。

</details>

<details>
<summary>AI 说「超时」了，要不要再来一次？</summary>

先别急着重来。中枢可能已经存好了，只是没来得及回话。对 AI 说：「先重新读一遍，看看刚才存进去没有。」

</details>

<details>
<summary>一定要装 Home Assistant 吗？</summary>

不用。它直接连你家的米家中枢。

</details>

<details>
<summary>一直连不上怎么办？</summary>

先看三件事：电脑和中枢是不是在同一个家庭网络里，中枢的地址有没有变，登录码是不是刚拿的新的。还是不行，看[排障说明](deploy/README.md#排障)，或者[来这里提问](https://github.com/allocnode/oh-my-sage/issues)。贴截图前，先把地址、账号和登录码遮住。

</details>

## 给懂技术的朋友

Oh My Sage 提供 MCP 服务、桌面应用和一份教 AI 搭极客版规则的 Skill。

- [部署指南](deploy/README.md)：三种运行方式、各家客户端的配置、小米账号自动登录、Docker
- [桌面应用指南](docs/desktop.md)介绍了 NAS 安装、设备控制、隐私和安装包校验。
- [规则预演](docs/rehearsal.md)、[逐项核对设备能力](docs/device-evidence.md)、[本地中枢直连](docs/native-mips.md)
- [性能测试的方法和数据](tests/rehearsal/README.md)

<details>
<summary>工具列表</summary>

默认的 TypeScript MCP 服务有 32 个工具，负责连接中枢、查设备、读写自动化和管理变量。桌面应用和 NAS 安装器使用的 Rust 服务还提供下面 15 个工具。

| 用途 | 工具 |
| --- | --- |
| 房间和偏好 | `mijia_get_rooms`, `mijia_device_preferences` |
| 健康和连接 | `mijia_health_check`, `mijia_get_data_sources` |
| 读数与历史 | `mijia_get_properties`, `mijia_get_history` |
| 快照和规则排查 | `mijia_snapshot`, `mijia_compare_snapshot`, `mijia_trace` |
| 设备控制（默认关闭，需要另外配置） | `mijia_control_capabilities`, `mijia_control`, `mijia_climate` |
| 摄像机 | `mijia_camera_presets`, `mijia_camera_ptz`, `mijia_calibrate_camera` |

</details>

[MIT 许可](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md)
