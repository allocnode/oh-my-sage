# 逐项核对设备和卡片

[English](#english)

先让助手用 `mijia_get_device` 查询设备。比如已经有「门打开切到常看位」的规则，想查清它选的是哪个编号，可以传以下参数。示例中的编号只适用于对应型号和规格版本。

```json
{"dids":["exampleCamera"],"siids":[10],"evidence":true,"response_format":"json"}
```

1. 在 `evidence.items` 找对应的服务和属性。以支持 camera-fav-area 的摄像头为例，属性 10/1 可能是整张位置表，10/2 才是选定位置。事件 10.e2 是另一项能力。不要把顺序当成位置编号。
2. `editor` 和 `cards` 按参考编辑器计算。缺少权限标记时，可能的卡片列在 `unconfirmedCards`，需回到原生编辑器核对。先看不可选原因，不能把未知当成不支持。用 `stored` 的规则和节点 ID 查原图，核对目标值和设备。核对 `evidenceScan.complete`，有跳过的规则就不能断言没有引用。
3. 用 `mijia_get_log` 传 `graph`、`nodes` 和 `summary:true`。核对 `activity` 的输入、输出、取值和成功或失败标记。日志可能轮转，历史的同名节点可能已经换过用途。
4. 要新建规则，先预览，再通过现有建图或修改工具写入。原生属性设置用 deviceOutput 的 piid，动作用 aiid，条件用 deviceGet，触发用 deviceInput。保存后回读，检查米家编辑器能重新打开、编辑和保存，再单独核对触发日志和设备反馈。规格缺失不代表可以绕过校验。
5. 原生卡片无法表达的功能可以用[已授权的变量桥接](native-mips.md)。图中用备注写清楚变量的用途和常驻依赖。米家不会因此增加新的卡片类型。

## 全屋扫描

使用[已配置的 HTTP 客户端](../deploy/README.md)和 Rust 命令。服务地址和授权仍用 OH_MY_SAGE_URL 和 OH_MY_SAGE_TOKEN。

```sh
oh-my-sage-mcp --native rules scan
oh-my-sage-mcp --native rules scan exampleCamera --details
oh-my-sage-mcp --native rules scan exampleCamera --local --details
oh-my-sage-mcp --native rules scan exampleCamera --verify --local
```

扫描结果里，`nonstandardNativeItems` 统计通过原生卡片检查的非标准项目，`localControlCandidates` 统计可走本地控制的候选项。扫描不会操作设备。能读取状态不能证明能控制设备。

### 先选原生卡片

`--verify` 包含明细。它按型号构造样例，在内存里校验查询、触发、赋值、设置和动作的参数。它不保存测试图，不会为了验证事件而按门铃。关闭电脑后仍要运行的规则，先看以下几项。

`verification.passedSamples` 和 `failedSamples` 按设备统计。两盏同型号的灯都能使用同一查询卡，就算两次。要看去重结果，用 `verification.modelSamples.passed` 和 `failed`，同一份型号规格（URN）只计一次。

| 字段 | 怎么用 |
|---|---|
| `visibility` | `standard` 正常显示，`nonstandard` 在「显示非标准功能」里，`excluded` 被过滤或只用作参数，`unknown` 缺少依据。 |
| `validation.passed / failed` | 通过的卡片类型和失败原因。同一个属性可以有多种卡片，因此样例数可以大于接口数。 |
| `nativeCards` | 已通过样例校验且符合编辑器权限的卡片。仍需在实际编辑器确认保存和执行。 |
| `timedQueryCandidate` | 能查询但缺少通知能力。如果状态会持续，例如滤芯到期，可用定时卡加查询卡。瞬时事件不能靠定时查询还原。 |
| `inferredCards` | 老服务缺失权限字段时，按已核对的本地路由推断。只有推送可用才推荐触发卡。不能确认推送时，先考虑定时加查询卡。 |
| `stored[].activity` | 在中枢仍保留的日志里，最多回看七天，统计同一规则、节点 ID 对应的成功、失败和连线输出次数。一张卡片可以同时走多条连线，不能把日志行数当执行次数。 |

在 `verification.history` 里查 `unavailable` 和 `limited`。它们分别表示日志不可用和达到返回上限。旧服务日志达到上限时，扫描器会按节点分成最多四组再查一次。看不到记录时保留未知。旧服务的整批读取耗尽时间时，最多补读一次、最多 32 个明确标记的属性，见 `local.readRetried`。不补发设备指令。

默认核对规格和已存规则。加 `--local` 才主动读取，要求 Rust 服务有独立 MIPS 身份，对应 MCP 参数为 `evidence:true, local:true`。不会试写、调用动作或修改规则。每次原生查询最多请求 256 个属性，超出时用 MCP 按服务拆分。扫码登录不会签发 MIPS 证书。

旧服务若已经独占中枢身份，可用 `rules scan --shared` 从受限的只读工具重建清单。加 `--local` 要求旧服务还提供 mijia_get_properties 并明确返回 native_mips 来源。旧服务缺少极客版权限标志时可选性为 unknown。此模式会按型号获取公开规格，不会自动改用云端属性值。

`checkedAt` 是扫描完成时间。读取结果可能是收到、无值、类型不符、离线或超时。订阅到的最近事件时间不保证没有漏报。完整性为 false 时查看未读项目和跳过的规则。若要保留记录，把 `OH_MY_SAGE_EVIDENCE_DIR` 设为仅自己可读的现有目录绝对路径，每次扫描新增一个带时间戳的 JSON 文件。内容可含设备名、设备编号和规则引用，不含属性实值。按需要清理旧记录。

## English

If `timedQueryCandidate` is true, consider a timer and a native query for a persistent state such as an expired filter. This cannot reconstruct a momentary event.

`--verify` includes details and tests sample card parameters per model in memory. Multiple card types can use the same address. Check `validation.passed` and `validation.failed` separately from the device's actual readings. The `visibility` field distinguishes standard entries, nonstandard entries under **Show non-standard features**, excluded entries and unknowns. Prefer `nativeCards` when the editor flags and validation agree. With `--shared --local`, a verified native route can suggest `inferredCards` when the legacy server omits flags. A timed query can replace a missing change notification for persistent states.

`stored[].activity` counts success and failure markers and outgoing links for the same graph and node ID in the logs the hub still retains, looking back up to seven days. An ID can be reused. One event can produce several links. Check `verification.history.unavailable` and `limited` for gaps and capped logs. On older servers the scanner retries a full 2,000-line page in up to four disjoint node groups. Up to 32 properties marked as out of budget can get one additional read, marked `local.readRetried`. No commands are replayed.

Call `mijia_get_device` with the JSON above. Supply the exact device ID and service numbers for this model revision. Check `evidence.items` for each property, event or action. The editor projection predicts eligible cards. Check candidates under `unconfirmedCards` in the original editor before use. Follow `stored` to the actual graph and node. Check `evidenceScan.skipped` before concluding there are no references.

`verification.passedSamples` and `failedSamples` count cards per device. For example, two identical lights count twice. Use `verification.modelSamples.passed` and `failed` to count the same checks once per model URN.

For a camera, distinguish the favorites table from the property selecting an existing slot. A property and an event can have the same number. Prefer a native trigger, query or output. Preview changes, read them back and verify reopening and saving in the original editor. Check `mijia_get_log` with `summary:true` for node activity. An accepted command does not confirm the physical result. Label any [external variable bindings](native-mips.md#english) in a note.

Run the commands above against a configured HTTP service. Use `--details` for individual addresses. Only `--local` requests fresh property reads. The Rust service needs its own enrolled MIPS identity. The limit is 256 reads per native request. Select fewer services with `siids` if needed. No scan writes to a device or rule.

When another server already holds the identity, `--shared` uses its read tools and public model definitions. Local verification additionally requires that server's mijia_get_properties with explicit native_mips provenance. Missing editor flags remain unknown. Check skipped graphs and failed reads when complete is false. Set `OH_MY_SAGE_EVIDENCE_DIR` to an absolute, private, existing directory to retain timestamped JSON results. They can include device names, IDs and rule references. No raw readings are stored. Remove old files when no longer needed.
