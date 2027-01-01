# 本地中枢直连 · Native MIPS

[English](#english)

Rust 服务可通过局域网直接向小米中枢读取设备属性，订阅属性和事件。已有极客版规则无需这项配置。扫码、短信和极客版登录码只能完成极客版授权。启用 MIPS 还需要为这台服务单独签发的客户端证书。

## 配置

1. 按[部署说明](../deploy/README.md#小米账号登录)配置 Rust 服务，固定中枢地址和 `MIJIA_TRUSTED_HUB_DID`。暂时没有 MIPS 身份时，留空 `MIJIA_MIPS_IDENTITY_DIR`。
2. 将已有授权目录只读挂载到服务，设置 `MIJIA_MIPS_IDENTITY_DIR` 为服务内的绝对路径。目录限服务用户访问。Unix 推荐目录 `0700`，文件 `0400` 或 `0600`。使用普通文件，避免链接。服务必须能在所选网卡上接收中枢的 mDNS 广播并连接其 MQTT 端口。
3. 同一虚拟身份只运行一个客户端。切换前先停止旧进程。更换绑定或修改授权后重启服务。保护整个目录，任何文件都不要发到聊天、提交到仓库或打包进镜像。

沿用旧 Rust 服务的三个文件。以下是字段说明，请勿自行填写未经核实的标识或证书指纹。

| 文件 | 内容 |
|---|---|
| `ca.pem` | 独立核实过的[小米国区双证书 CA 文件](https://github.com/XiaoMi/ha_xiaomi_home/blob/v0.5.0/custom_components/xiaomi_home/miot/const.py)。加载时校验文件指纹和签名链。 |
| `identity.json` | 已授权的 `uid`、`virtual_did`、`key_pem`、`cert_pem`。保留原文件及权限，禁止与其他客户端共用。 |
| `hub.json` | 物理中枢 `hub_did` 字符串、私网 IPv4 `host`、本机私网 IPv4 `interface`、数字 `port`、16 位十六进制 `group_id`、中枢叶证书 DER 的 64 位十六进制 `server_cert_sha256` 和可选的 `controls`。 |

## 验证与限制

- 缺省或空的 `controls` 只读。写入授权精确到 `did` 字符串、数字 `siid` 和数字 `piid`。动作使用独立的 `aiid` 授权，不能代替 `piid`。Preview 5 的[手动控制](desktop.md#设备与控制)另需 `MIJIA_LOCAL_CONTROL=1` 和对应型号支持。变量桥接仍只允许已绑定的属性，不能执行动作。空调子设备由独立的 VRF 连接处理。
- 运行时核对家庭、中枢、地址、服务端证书和客户端证书。发现信息无法替换受信绑定。证书到期后停止使用原连接。外部签发方更新 `identity.json` 后，服务自动重新校验并重连。默认由外部续签。若已有签发授权，可改用可写的私有目录并设置 `MIJIA_MIPS_AUTO_RENEW=1`。服务启动时及每小时检查一次，仅在到期前三天起申请，失败后十五分钟重新检查。沿用个人版的 `issuer.json`，可使用绑定本中枢的 HA 续签适配器（host、port、hub_did、request_key、reply_key），或选择 direct 并提供独立获批的 `oauth.json`。极客版扫码无法代替签发授权。
- 读取、事件和写入只走本地中枢。断线时恢复订阅，不补发写入，不转到云端或 Home Assistant。设备可达、订阅成功、实际收到事件、写入回执和设备状态变化是不同证据。一次超时无法判定设备永久不支持该能力。

## 可选的变量桥接

已经能用设备卡片完成的联动，直接留给中枢执行。下例展示一种需要 Oh My Sage 常驻的扩展。米家编辑器里看到的是原生变量卡片和备注。备注可以写「书桌灯开灯，需要 Oh My Sage 在线」。桥接不会给米家新增设备卡片。

1. 在独立规则内创建数字变量 `lampRequest` 和 `lampResult`，初值均为 0。将满足条件后的赋值卡片设为 `lampRequest = now()`，使用毫秒时间戳。禁止把结果接回请求。核对并保存规则，取得规则 ID 和当前内容版本 `hash`。
2. 只有明确允许控制这盏灯时，才将 `{"did":"demoLamp","siid":2,"piid":1}` 加入 `hub.json` 的 `controls`。使用实际设备编号及已核对的属性。每个请求只能使用预先指定的布尔值或数字。
3. 将 `MIJIA_LOCAL_BRIDGE_FILE` 指向私有 JSON 数组文件的绝对路径。可配置 1 至 24 项，总计最多 32 KiB。权限与身份目录相同。以下全部为示例值，部署前须替换为同一中枢内的真实标识、版本和属性。

```json
[
  {
    "hub": "12345",
    "graph": "demoRule",
    "hash": "abcdef0123456789",
    "variable": "lampRequest",
    "feedback": "lampResult",
    "did": "demoLamp",
    "urn": "urn:miot-spec-v2:device:light:0000A001:example-demo:1",
    "siid": 2,
    "piid": 1,
    "value": true
  }
]
```

可选反馈 `1` 表示收到接受回执且独立读回目标值，`-1` 表示未确认。异常、丢包或请求被替换时，反馈可能保留旧值，不能只凭上一次的 `1` 判断本次成功。启动或重连时跳过已有请求，超过 30 秒的请求不执行。变更规则逻辑后，重新核对绑定和版本再重启服务。

要把设备上报送到极客版，省略 `value` 和 `feedback`。使用 `piid` 可接收数值和布尔量（转成 0 或 1），换成 `eiid` 可接收事件时间戳。每个绑定独占规则局部变量，同一属性禁止同时作为输入和输出。轮询间隔内的多次上报可能合并。

## English

The Rust service can read properties and subscribe to device changes and events through a local Xiaomi central gateway. Geek Edition rules work without MIPS. QR, SMS and Geek Edition login do not issue a MIPS certificate.

1. Configure the [Rust service](../deploy/README.md) with a pinned gateway address and `MIJIA_TRUSTED_HUB_DID`. Leave `MIJIA_MIPS_IDENTITY_DIR` unset until a separate MIPS identity has been enrolled for this client.
2. Mount the private directory read-only and set `MIJIA_MIPS_IDENTITY_DIR` to its absolute path inside the service. Restrict access to the service account. On Unix use mode `0700` for the directory and `0400` or `0600` for regular files. The selected network interface must receive mDNS and reach the gateway MQTT port.
3. Stop any previous client using the same virtual identity before switching. Restart after changing bindings or grants. Keep all files out of chat, source control and container images.

The previous Rust layout is supported. Use the independently verified [Xiaomi Home CN CA bundle](https://github.com/XiaoMi/ha_xiaomi_home/blob/v0.5.0/custom_components/xiaomi_home/miot/const.py) in `ca.pem` and the issued `identity.json` containing `uid`, `virtual_did`, `key_pem` and `cert_pem`. The `hub.json` file binds the physical gateway `hub_did` string, private IPv4 `host` and local `interface`, numeric `port`, `group_id` (16 hex digits) and `server_cert_sha256` (64 hex digits over the server leaf DER).

Omit `controls` or use an empty array for read-only operation. Each write grant requires an exact string `did`, numeric `siid` and numeric `piid`. An action grant uses `aiid` and never grants property writes. [Manual controls](desktop.md#device-access) also require a supported model and `MIJIA_LOCAL_CONTROL=1`. The variable bridge remains restricted to bound properties. VRF units use a separate connection.

Discovery cannot replace trusted bindings. Expiry ends the connection. An externally renewed `identity.json` is validated and reloaded automatically. For managed renewal, mount the private directory writable and set `MIJIA_MIPS_AUTO_RENEW=1`. Provide an existing renewal-only `issuer.json` for the paired HA adapter or an approved direct issuer with `oauth.json`. Checks run on startup and hourly, retrying after 15 minutes on errors. Issuance starts three days before expiry. Geek login alone cannot issue certificates. Reconnection restores subscriptions without replaying writes. No device operation falls back to Home Assistant or the cloud. Confirm device feedback separately from a write receipt or a subscription acknowledgement.

### Optional variable bridge

Use native device cards whenever possible. A bridge needs the running service. Geek Edition displays its ordinary variable cards. Add a note indicating the intended action and the dependency on Oh My Sage.

The [example above](#可选的变量桥接) uses two rule-local numbers initialized to 0. Assign `now()` in milliseconds to `lampRequest` on the trigger. Keep the feedback slot `lampResult` out of the request path. Pin the saved rule ID, content hash, device DID, versioned URN and property in the same home. Replace all sample identifiers. Grant that exact property in `hub.json` only for an intended write. Set `MIJIA_LOCAL_BRIDGE_FILE` to the absolute path of the private JSON array (1–24 entries, 32 KiB total). Restart after reviewing any binding or rule logic changes.

The fixed `value` must be numeric or boolean. Optional feedback `1` requires an accepted receipt and an independent matching readback. A value of `-1` means unconfirmed. Errors, packet loss or a superseding request can leave earlier feedback unchanged. Existing requests at startup or reconnect and requests older than 30 seconds are skipped.

For incoming reports omit `value` and `feedback`. Use `piid` for numbers and booleans (0 or 1), or `eiid` for event timestamps. Reserve a distinct rule-local slot per binding. Never bind a property in both directions. Several notifications between polls can collapse into one.

## 从个人版迁移本地联动（0.9.3）

已有配置沿用原来的设备编号、授权和私有路径。更新桌面程序不会更新 NAS 服务。

- **中央空调**。沿用 `MIJIA_VRF_FILE`、`MIJIA_AUTOMATION_FILE` 和 `MIJIA_LOCAL_CONTROL`。后者为 1 且策略模式为 execute 时才实际控制。局域网直连不经过 HA。极客版触发还需要有效的极客版会话。
- **极客版卡片**。打开预设绑定的那条规则，在「设备卡片」里选空调预设并连线。写回的是米家原有的数字变量赋值卡片。桌面端显示设备和动作，NAS 负责执行。未绑定的规则、带动态参数的预设不会列在快捷选择里。动态参数仍由原规则赋值。
- **摄像机**。保留中枢上的原生动作。3 Pro 的 `MIJIA_CAMERA_DID` 与 `MIJIA_CAMERA_CREDENTIALS` 可继续使用，后者也可写作 `MIJIA_CAMERA_FILE`。设 `MIJIA_CAMERA_CALIBRATION=规则ID@04:01,16:00`，东八区每天两个时间窗口，以已启用规则的局部数字变量 `cameraCalAt = now()` 为准。开启本地控制后才可校准，错过不补发。其他摄像机的原生定时规则无需搬到服务里。
- **温湿度计**。中枢上报优先。带蓝牙的电脑可用[本地被动接收器](../deploy/ble/README.md)独立采集和比较数据。
- **续签**。沿用 `MIJIA_MIPS_IDENTITY_DIR` 和 `MIJIA_MIPS_AUTO_RENEW=1`。保留现有 issuer.json 时，可将待检查的独立签发配置放在同目录 issuer.direct.json，配合 oauth.json 在设备页查看检查结果。检查不会替换当前签发方式，也无法证明小米已经批准签发。

### 空调预设示例

先在已保存的极客版规则中创建局部数字变量 `acRequestedAt`，初值 0。将下面内容作为私有策略文件，替换中枢 ID、规则 ID 和内机名。通过 `mijia_climate` 查询内机的 deviceKey，在每一步补上相同的 deviceKey 后再切到 execute。

```json
{
  "hub_did": "12345",
  "mode": "preview",
  "presets": [{"id":"cool","steps":[
    {"device":"客厅空调","property":"mode","value":0},
    {"device":"客厅空调","property":"temperature","value":26},
    {"device":"客厅空调","property":"power","value":true}
  ]}],
  "rules": [{"id":"living","preset":"cool","trigger":{"graph":"1234567890123","variable":"acRequestedAt"}}]
}
```

用 `mijia_climate` 传入 `{"automation":{"op":"status"}}` 查看运行状态。也可以用 lint、simulate、conflicts 或 explain 检查策略。pause、resume、acknowledge 需要提供 rule 或 device，并在外层传 execute=true。
