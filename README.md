# Oh My Sage

**跟 AI 说说你想让家里怎么变。它能连上米家极客版，帮你新建自动化，也能改你搭好的那一条。**

[下载桌面版](https://github.com/allocnode/oh-my-sage/releases/latest) · [安装到已有助手](#我平时就在用-codex-能直接接吗) · [部署到 NAS](docs/desktop.md#安装到-nas) · [English](README.en.md)

![晚上，客厅还在放电影，走廊的小夜灯已经亮了](docs/images/movie-night.png)

> 我在沙发上看电影，坐一会儿不动，客厅灯就灭了。你帮我看看是哪条自动化关的。要是传感器能判断房间里还有人，就改成最后一个人离开十分钟再关。中间有人回来，重新计时。

这句话可以直接发给助手。你不用先弄明白该拖哪张卡片、查询和触发有什么区别，或者计时器的停止端该接哪根线。

这里最容易踩坑的是传感器。有人在沙发上坐着，人体移动传感器也可能一直报“没动静”。所以先让助手查一眼你家设备能报什么。如果只能判断移动，换个思路，给它再补一句，“电视还开着的时候，别关客厅灯。”

![打开桌面版，在对话框里写下想法](docs/images/desktop/light.png)

## 灯为什么又亮了？

有时候两条规则单独看都对，放在一起才发现问题。

比如走廊壁灯亮了五秒后自动熄灭，另一条规则又规定壁灯一灭，小夜灯就亮。想知道半夜会亮哪盏灯，打开第一条规则，点 **规则预演 → 联合预演**，再选上第二条。

![两条规则在同一秒先后关掉壁灯、打开小夜灯](docs/images/desktop/joint.png)

预演假设设备按指令改变状态，不会操作家里的灯。要查昨晚真的发生了什么，打开 **执行追踪**，把两条规则的日志排在一起看。再到 **设备 → 历史** 核对灯有没有上报状态变化。没有采集到的时段会缺记录。

<details>
<summary>看单条规则怎么改延时、怎么比较改前改后</summary>

![设置初始状态和模拟变化](docs/images/desktop/hub-rehearsal.png)
![相同的三次经过，修改前后的关灯时间不同](docs/images/desktop/simulation.png)

</details>

## 手机米家里的场景也能改

> 冬天回家，把客厅空调开到 23 度就好。其他房间先不要开，书房等我进去再说。

“冬日回家”如果是手机里建的，就去 **自动化 → 手机米家 App** 打开它。先点房间里的设备，再选开关、模式和温度。要让书房有人进来才开暖气，还需要一条能收到书房传感器信号的自动化。

![左边是回家时依次要做的事，右边按房间选设备](docs/images/desktop/mobile-editor.png)

[看看窄窗口里怎么调温度](docs/images/desktop/mobile-temperature.png)

## 我家的设备能用哪些功能？

在 **设备** 里点开一台设备，可以查它能上报什么、哪些动作能放进极客版。打开极客版画布后，点 **设备卡片**，选设备和用途，再填值、连线、保存。

![按房间查找灯、空调、摄像机和传感器](docs/images/desktop/devices.png)

| 想做什么 | 在哪里做 | 运行条件 |
| --- | --- | --- |
| 开门亮灯、离开后延时关灯 | 极客版原生卡片 | 存到中枢后，电脑关机照常运行 |
| 看实时读数、调已授权的设备 | 设备 → 本地连接、控制 | 家庭服务配好中枢证书和设备权限 |
| 调中央空调温度、风速、模式 | 设备 → 中央空调 | 已适配的 [VRF 二级网关及内机](docs/desktop.md#设备与控制)，走局域网 |
| 让镜头转回餐桌 | 摄像机 → 常看位 | 受支持机型可通过中枢选择已保存的位置 |
| 镜头转偏了，重新校准 | 摄像机 → 云台校准 | 支持的主摄像机需单独配置，向小米申请临时会话 |

<details>
<summary>看空调控制面板和证书续签状态</summary>

![每个房间可以单独设置温度和模式](docs/images/desktop/ac.png)
![检查中枢连接、证书有效期、续签路径和订阅数量](docs/images/desktop/routes.png)

</details>

本地服务能控制的功能，有些在极客版里没有对应的卡片。此时可以在设备页手动操作。需要自动执行时，可为支持的属性配置[变量桥接](docs/native-mips.md)，运行家庭服务的电脑或 NAS 要开着。米家扫码和中枢直连证书是两份授权。独立续签需要获批的签发权限，也能沿用已配对的 Home Assistant 续签。

## 第一次用，从哪里开始？

1. 在米家 App 打开主中枢的「自动化极客版」，让电脑和中枢在同一个局域网。
2. [下载 Oh My Sage](https://github.com/allocnode/oh-my-sage/releases/latest)。普通 Windows 电脑选 x64 EXE，Mac 按芯片选 DMG，Linux 可以选 DEB、RPM 或 AppImage。
3. 打开后，已有家庭服务就直接连接。第一次用选「这台电脑」，想让服务一直在线可选「家里的 NAS」。按提示用米家 App 扫码或在小米页面完成短信验证。
4. 选一个电脑上已经登录的助手，比如 Codex 或 OpenCode。也可以先跳过，用示例试一遍走廊灯预演。

[首次安装](docs/images/desktop/welcome.png) · [服务与助手](docs/images/desktop/service.png) · [选模型和思考强度](docs/images/desktop/model-wide.png) · [完整安装说明](docs/desktop.md)

桌面聊天可以查设备、分析规则、起草修改，你在编辑器里保存。单独接入 MCP 的助手可以直接写入中枢。想先过目，可以在要求后面加一句 **“先给我看改动，等我说保存再写。”**

## 我平时就在用 Codex，能直接接吗？

可以。装好 [Node.js 22.20 或更新版](https://nodejs.org/) 和 Git，把下面的 `<网关 IP>` 换成主中枢显示的局域网地址，再选你的助手。

```bash
npx -y add-mcp oh-my-sage-mcp -g -n oh-my-sage --env "GATEWAY_URL=http://<网关 IP>"
npx -y skills add allocnode/oh-my-sage --skill mijia-automation -g
```

[MCP 手动配置](deploy/README.md#客户端配置) · [卡片能力核对](docs/device-evidence.md) · [中枢直连](docs/native-mips.md) · [版本记录](https://github.com/allocnode/oh-my-sage/releases)

页面插画为场景示意。界面截图来自 0.9.2 桌面应用前端，使用虚拟家庭和模拟账号数据。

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
