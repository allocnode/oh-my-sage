---
name: mijia-automation
description: 米家自动化极客版规则与变量管理指南。当用户想要创建智能场景、设备联动、定时任务、条件触发，或创建、读取、修改、删除自动化变量时使用此 Skill。 Use this skill to create, troubleshoot and edit Xiaomi Home Geek Mode (Mijia) rules, schedules, device triggers and variables.
metadata:
  author: oh-my-sage
  version: "4.0"
---

# 米家自动化规则创建

**English** · Read the [English guide](references/english.md) before editing a rule. In the web agent, use `read_skill_file` with `skillName="mijia-automation"` and `filePath="references/english.md"`.

## 离线预演（0.8 桌面试用版及同版原生 CLI）

用户想检查「改完后什么时候执行」「有没有重复执行」时，已有规则 JSON 就可直接预演。先确定测试事件和观察时长，使用 `mijia-geek-mcp rules simulate graph.json scenario.json` 或 `mijia-geek-mcp rules compare before.json after.json scenario.json`。不需要登录，不向设备发送指令。

说明开始时间、输入和假设。若 `complete=false`，要先检查缺失输入、未支持卡片、未完成的倒计时和窗口长度。直接注入 `node` 会跳过该入口的触发判断。即使 `equivalent=true` 也仅代表本次场景。禁止把预计指令说成实际执行。

## 复用中枢连接

先调用 `mijia_status` 并传 `verify: true`。已连接且有响应就复用。共享服务开启自动登录时，等待重连或请用户在网页扫码、到小米官网完成短信验证。不要索取小米账号密码、短信验证码、登录链接或授权文件。不要为单个客户端断开共享连接。

修改前读最新规则。工具需要 `baseHash` 时传刚读到的规则哈希，涉及布局时同时传 `baseLayoutHash`。遇到冲突重新读取并重新核对差异。写入后未收到明确结果，先回读，避免重复提交。

## 先看具体设备能用哪些卡片

0.7.0 用 `oh-my-sage-mcp --native rules scan [DID] --verify` 检查型号卡片样例和已存卡片日志。优先 `nativeCards`，`visibility=nonstandard` 在「显示非标准功能」里。旧服务的 `--shared --local` 可推断 `inferredCards`，不能当作编辑器或设备执行证明。持续状态缺少推送时优先定时查询，瞬时事件不可用轮询替代。核对 `verification.history` 和当前节点含义。按需参考 [逐项核对](../../../docs/device-evidence.md)。

0.6.0 起，用户想查具体接口、遗漏能力或原生卡片时，用 `mijia_get_device` 传 `evidence:true`，用 `siids` 限制服务。按同一 DID、版本 URN 和 siid 区分 piid、eiid、aiid。核对 items[].cards、reasons、stored 和 evidenceScan.skipped。优先引用已有常看位编号，勿重写收藏表。只有用户要求局域网验证且已配对 Rust 服务时才加 `local:true`。缺失值、超时、离线、不能显示、没有上报是不同结论。日志摘要 activity 区分节点输入输出与回执。不要自动操作实物来补齐证据。

优先使用能在极客版打开、再次保存并执行的原生卡片。外部绑定须由服务维护者逐条配置，图中只能引用局部变量，并在 nop 注明功能、预设和常驻依赖。未核对绑定、规则版本或反馈时间时不要宣称成功。

用 `mijia_get_device` 查目标设备。0.4.0 起，先看每台设备的 `geek`，再选属性或动作。`trigger` 是事件或属性上报，`query` 是属性查询，`set` 是属性设置，`action` 是执行动作，`capture` 是将上报值或事件参数写进变量。一个服务可用不代表所有属性可用，按需传 `siids` 缩小范围。无参数的双击能触发规则，不能从中提取键值。

- `available` 表示符合参考编辑器的筛选条件。再核对选中字段的权限、单位、值域和参数。保存成功不能证明设备已执行。
- `unavailable` 时检查 `reasons`。没有上报能力的灯仍可能可查、可调。临时离线时保留旧卡片，不把它判定为永久失效。
- `unknown` 或旧服务未返回 `geek` 时说明缺少哪项证据。校验出现 `geek_unavailable` 时先解释限制，不要仅凭 `valid` 断言能用，也不要为了试错自动触发真实设备。

## 设计新自动化时的知识检索

不要一开始就堆节点。先把需求拆成：触发、状态、变换、条件、动作、退出、恢复，再读取 [知识索引](references/index.md) 中最相关的一至三个模式文件。

快速选择模式：

| 问题 | 模式 |
|---|---|
| 需要跨事件记住值、模式或时间点 | `PAT-STATE-01` |
| 需要计算、映射、取整、量化或夹紧 | `PAT-NUM-01` |
| 需要多源汇总、任一/全部或至少 k 个 | `PAT-AGG-01` |
| 需要日期、时长、时间窗口或节律 | `PAT-TIME-01` |
| 需要重复执行、停止、清零或恢复 | `PAT-LOOP-01` |
| 需要设备跟随、双向同步或按实际状态切档 | `PAT-SYNC-01` |
| 需要跨设备型号、跨规则、模板或虚拟事件 | `PAT-ADAPT-01` |

常见组合：节律照明 = `TIME + NUM + LOOP`；外部可改档设备 = `STATE + SYNC`；重复提醒 = `STATE + LOOP + ADAPT`。

模式用于选择结构和发现风险，不是固定模板。组合模式后仍须根据目标设备 MIOT Spec 重新确定 DID、URN、字段、量程、步进、枚举和动作参数。不得照抄案例中的设备、阈值、变量名或私有标识。

案例知识按以下状态升级：

```text
video → ui-sample → graph-diff → local-tested → gateway-roundtrip → runtime-verified → reusable-pattern
```

视频案例只是设计线索。未达到 `runtime-verified` 的行为不得写成强制校验规则；达到 `reusable-pattern` 还必须满足脱敏、跨场景适用和边界明确，才可作为通用模式推荐。证据可从真实规则、源码或网关样本开始，不要求机械经过每一级。

完整节点字段按需读取 [米家自动化规则完全参考](references/mijia-complete-reference.md)，只读需要的节点小节，不要把全部节点定义和全部案例同时加载。

## 变量生命周期能力

变量管理分为三层，不能把其中一层的限制误判成网关不支持：

| 层级 | 能力与限制 |
|------|------------|
| 网关 API | 支持 `createVar`、`deleteVar`、`getVarValue`、`getVarConfig`、`setVarValue` |
| 专用 MCP 工具 | 使用 `mijia_create_variable`、`mijia_delete_variable`、`mijia_get_variable_value`、`mijia_get_variable_config`、`mijia_set_variable` |
| 通用原始 API 工具 | MCP 的 `mijia_call_api`（Web Agent 里叫 `call_gateway_api`）故意只允许只读方法；写方法被拒绝不代表网关没有写能力 |

关键规则：

- 单独的全局变量用 `mijia_create_variable` 创建，数字和字符串都支持；`type: "number"` 时 `value` 传数字（客户端把数字当字符串传来时，数字字符串会自动转成数字，非数字会被拒绝）。
- 规则自己的变量随规则一起声明更省事：
  ```
  mijia_patch_graph (修改规则)
    → variables: [{id: "testNum01", name: "显示名", scope: "rule", type: "number", value: 0}]
  ```
  `scope: "rule"` 表示本规则变量。变量 ID 只需满足下方的 `^[a-zA-Z0-9]+$`，没有固定前缀或长度要求。两种方式创建的变量在 UI 都正常显示。
- `mijia_set_variable` 只修改已存在变量，不会自动创建。
- `varSetNumber`、`varSetString`、`deviceInputSetVar` 和 `deviceGetSetVar` 只写已存在变量，不能用作变量创建器。
- 变量 ID 必须匹配 `^[a-zA-Z0-9]+$`，不能含下划线、连字符或中文；显示名称 `name` 可以包含中文。
- `type` 只能是 `number` 或 `string`，初始值和后续值必须与类型一致。
- `createVar` 的显示名称必须放在 `userData: { name }`，不能传顶层 `name`。缺少 `userData.name` 时变量虽可按 ID 读取，但极客版 UI 的变量选择器不会显示它。
- 删除变量前检查所有规则引用；删除是不可恢复操作。

### 本规则变量的作用域名与创建时机

- 作用域名 = `R` + **规则 ID**（原样拼接）。例：规则 `1700000000000` → 作用域 `R1700000000000`。可用 `mijia_call_api getVarScopeList`（Web Agent：`call_gateway_api`）核对。
- 节点里写 `"scope": "rule"` 会被替换成真实作用域的，**只有**新建规则的工具：`mijia_create_graph` 和 `mijia_graph_draft_begin`（草稿提交时创建规则）。
- `mijia_patch_graph` 的 `variables` 参数可以为已有规则新增变量，但只替换 **`variables` 声明里**的 `scope: "rule"`；节点本身不会被改写。补丁里的节点必须用紧凑文本的 `$R.变量名`，或在 JSON 节点里写真实作用域 `R<规则ID>`。
- `mijia_update_graph` 没有 `variables` 参数，也不会替换节点里的 `"scope": "rule"`；用它时先用 `mijia_create_variable` 以真实作用域 `R<规则ID>` 建好变量，或改用 `mijia_patch_graph` 的 `variables`。

### 工具缺失或写入失败时

按以下顺序判断，不要直接宣布“网关无法读写变量”：

1. 查看当前 MCP 工具列表是否包含上述专用变量工具。
2. 工具缺失时检查运行中的 MCP 是否为旧构建；源码新增工具后必须重新构建并重启 MCP，当前进程不会动态注册新工具。
3. 检查 `src/core/tools/variable.ts`、`src/mcp/tools/variable.ts` 和实际运行的 `dist`，确认功能是未实现、未构建还是未加载。
4. `mijia_set_variable` 返回变量不存在时，改用 `mijia_create_variable`，不要尝试用规则节点自动创建。
5. `mijia_call_api`（Web Agent：`call_gateway_api`）拒绝 `createVar` 等写方法时，改用专用工具，不要放宽通用工具的只读白名单。
6. 若怀疑功能曾存在但被回归删除，检查 Git 历史或 Session 中的真实工具调用记录，再下结论。

实机验证过的生命周期：创建临时变量 -> 读取配置和值 -> 修改 -> 回读 -> 删除 -> 再次读取确认不存在。创建或恢复变量工具后应完整执行一次该流程，并清理临时变量。

当前 MCP 没有某个工具不代表网关不支持，不要靠猜测 API 名称试探；中枢固件版本带来的变化（0.11.5 节点集合未变）见 [中枢固件版本变化](references/gateway-firmware.md)。

## 规则结构

规则 = `{id, nodes, cfg:{id, enable, uiType:"graph", userData:{name, lastUpdateTime, transform}}}`，`id` 为 13 位纯数字（完整结构见参考的「完整规则结构」）。创建与修改工具会自动补全 `cfg`，一般只需关心 `nodes`。

**节点位置自动布局**：创建和修改时不需要手动设置 `cfg.pos`。新规则按连接关系分层排版（主流程从左到右，分支上下排列，备注在流程上方）；修改已有规则时已有卡片不动，只给新卡片找不重叠的空位；本次摆放或移动的卡片与任何卡片重叠时拒绝写入。

## 关键校验规则

1. **节点 id**：只允许 `[0-9a-zA-Z]`，不能用连字符；下划线结构校验只给 warning（网关可能接受），但紧凑文本不支持，也不要用
2. **outputs 连接格式**：`"portName": ["nodeId.inputPort"]`（必须是点分隔，如 `"cond1.trigger"`）
   - ❌ 错误：`"output": ["cond1"]`（缺少 `.inputPort`）
   - ✅ 正确：`"output": ["cond1.trigger"]`（条件节点的触发输入；timeRange 等条件源连 `cond1.condition`）
3. **outputs 值必须是数组**：`"output": []` ✓，`"output": null` ✗
4. **所有节点必须声明 outputs 端口**：即使没有输出连接，也要声明端口（如 `"outputs": {"output": []}`）
5. **deviceGet**：必须有 `outputs.output` 和 `outputs.output2`
6. **inputs 命名**：事件流程节点多用 `input`，`deviceOutput`、`condition` 用 `trigger`，各类型的完整端口名见下文「节点定义」；`timeRange`、`alarmClock` 等**源节点没有输入端口**（`inputs: {}`）
7. **dtype 映射**：`bool`→`boolean`，`uint8`/`int32`→`int`，`float`→`float`
8. **props 必须存在**：`"props": {}` 不能省略
9. **cfg.name**：值为节点类型名（如 `"deviceInput"`）
10. **cfg.unit/value**：delay 节点的 `cfg.unit` 和 `cfg.value` 是可选的（UI 显示用，单位为 `ms` / `s` / `min` / `hour`）
11. **一个输入口尽量只接一条线**：米家 App 的原生极客版编辑器不允许第二条线接进同一个输入端口；网关本身接受并能运行这种连法（很多通过 MCP 创建的规则在事件输入上就是这样连的），但这样的规则在 App 里将无法再编辑。多源汇聚时优先先接到 `signalOr`（任一事件）的 `input0` / `input1`，再由 `or1.output` 连到目标输入，规则在 App 里仍可编辑。结构校验对这种连法只给 warning，不阻止写入。
12. **端口必须存在**：连到目标节点 `inputs` 里没有声明的端口，或连到没有输入端口的节点（deviceInput、alarmClock、timeRange、onLoad、varChange、deviceInputSetVar、nop），结构校验报 error 并拒绝写入。

## inputs/outputs 工作机制

`"inputs": {"trigger": null}` 里的 `null` **不是"未连接"**，而是**声明端口存在**。连接关系**完全由上游节点的 outputs 数组决定**（`"output": ["cond1.trigger"]`），所以生成规则后要逐个检查 outputs：目标节点存在、端口名是目标 inputs 里声明的、格式为 `目标节点ID.端口名`。

| 类型 | 特征 | 代表节点 |
|------|------|----------|
| **事件源** | 无输入，主动产生流程事件 | deviceInput, alarmClock, onLoad, varChange |
| **条件状态源/变换** | 向 condition 或 logic 提供布尔状态 | timeRange, 设备属性状态, logicOr/logicAnd/logicNot |
| **流程节点** | 接收事件后查询、判断、延时或执行 | deviceGet, condition, delay, deviceOutput |

**⚠️ 无输入节点不能接收上游连接。条件状态通常连接 `condition.condition`，也可以先进入 `logicOr` / `logicAnd` / `logicNot`，再连接 `condition.condition`。**

### 原生页面卡片名与节点类型对照

用户和教程说的是极客版页面上的卡片名，规则里写的是节点类型。名称来自网关当前极客版前端（`ai-config-v5`）：

| 页面卡片名（简化显示名） | 节点类型 | 端口 |
|---|---|---|
| 当-如果-就 | `condition` | 当=`trigger`，如果=`condition`；就=`met`，否则=`unmet` |
| 查询当前状态 | `deviceGet` | 查询=`input`；满足条件=`output`，否则=`output2` |
| 满足全部条件（状态与） | `logicAnd` | `input0..N` → `output` |
| 满足任一条件（状态或） | `logicOr` | `input0..N` → `output` |
| 状态非 | `logicNot` | `input` → `output` |
| 任一事件（事件或） | `signalOr` | `input0..N` → `output` |
| 本规则启用时 | `onLoad` | `output` |
| 切换模式 | `modeSwitch` | `output0..N` |

教程里的「与、或、非」就是这三种写法：与 = 多张查询卡串成一条线，或 `logicAnd`；或 = `logicOr`；非 = `condition.unmet` / `deviceGet.output2` 的「否则」出口，或 `logicNot`。

**按键切换一组灯（已做能力校验）**：一个按键同时开关多盏灯时，查其中一盏作为代表，开着就全关，否则全开；不要每盏灯各自翻转，否则状态不一致时会越按越乱。灯组（`group.*` did，如 `mijia.light.group3`）在网关里是普通设备，可以直接 `set group.xxx 2/1 = true`，也可以作为代表被查询。

```text
k   in <按键> <事件>          -> q
q   get <代表灯> 2/1 = true   -> off1 | on1
off1 set <代表灯> 2/1 = false -> off2
off2 set <灯组>   2/1 = false
on1  set <代表灯> 2/1 = true  -> on2
on2  set <灯组>   2/1 = true
```

### ⚠️ 网关不检查连接完整性（已验证）

网关 `setGraph` 只校验节点级别结构（字段类型、必填字段），不校验连接逻辑：condition 的 condition 端口未连接、deviceGet.output2 连到 state 节点都能保存，但运行时不工作。**因此不能依赖网关报错**；结构校验（`mijia_validate_graph` / `validate_graph`，写入工具也会自动执行）会拦下未声明的端口、连进无输入节点、condition 缺少来源等错误。

## 工作流程（必须遵循）

当用户要求创建/修改自动化规则时，按以下步骤执行：

1. **理解需求**：分析用户的自动化逻辑，确定需要哪些节点
2. **先写设计表**：列出业务触发、持续状态、true/false/unknown 分支、变量及初值、状态转换、循环启停、恢复动作、失败行为和所选模式
3. **生成节点列表**：按 [完整参考](references/mijia-complete-reference.md) 中的节点定义和上面的连接规则构建 nodes 数组（已有规则优先用紧凑文本）；超过 10 个节点时先列出事件边和状态边两张连接清单
4. **调用能力校验**：MCP 使用 `mijia_validate_graph_capabilities`，Web Agent 使用 `validate_graph_capabilities`，确认设备字段、权限、类型、范围、动作参数和变量引用
5. **调用结构校验**：MCP 使用 `mijia_validate_graph`，Web Agent 使用 `validate_graph`，检查连接完整性
6. **修复错误**：任一校验器报告 error 时修复并重新校验，直到全部通过
7. **调用 create_graph 或修改工具**：两项校验通过后调用创建/修改工具；工具内部仍会再次校验。MCP 修改已有规则优先用 `mijia_patch_graph`（见下文）
8. **确认结果**：回读规则并确认启用状态、变量作用域和关键节点

设计表使用固定格式：

| 项目 | 设计 |
|---|---|
| 业务触发 | 哪个瞬时事件启动流程 |
| 持续状态 | 判断时读取哪些状态，值是否可能陈旧 |
| 分支 | true / false 分别做什么；unknown 如何识别和降级 |
| 变量 | ID、类型、初值、生产者、清理时机 |
| 状态转换 | 当前状态、允许的下一状态、异常兜底 |
| 循环 | start、每轮检查、最大次数、stop、zero |
| 恢复 | 结束、禁用、重启和人工操作后如何收敛 |
| 失败行为 | 查询失败、写入拒绝、校验失败或重试耗尽后停止、保持还是通知 |
| 模式与证据 | 选用的 PAT 及关键命题证据等级 |

`deviceGet.output2` 只表示比较结果不满足，不是查询失败或 unknown 专口。无法直接区分 unknown 时，用初始化/就绪变量、最后更新时间、在线状态或保守停止表达；不要虚构第三个输出端口。

MCP 模式下**创建**超过 10 个节点的复杂规则时，不要调用两个独立校验工具后再重复发送完整图。先确认当前 MCP 工具列表包含 `mijia_graph_draft_*`，然后使用分块草稿流程。草稿工具不用于更新现有规则（更新见下文 `mijia_patch_graph` 一节）。草稿流程：

1. `mijia_graph_draft_begin` 创建草稿并取得 `draftId`。
2. `mijia_graph_draft_append` 每批追加 5 至 10 个节点，每个节点只上传一次。
3. 校验失败后用 `mijia_graph_draft_edit` 按 ID 修正或删除节点；用 `mijia_graph_draft_status` 查看轻量状态。
4. `mijia_graph_draft_commit` 只传 `draftId`；服务端一次完成结构校验、设备能力校验、布局和创建，不再调用两个独立校验工具。
5. 放弃方案时调用 `mijia_graph_draft_discard`；草稿保存在 MCP 所在机器当前用户的状态目录里（Windows 为 `%LOCALAPPDATA%\oh-my-sage`，其他系统为 `$XDG_STATE_HOME/oh-my-sage` 或 `~/.local/state/oh-my-sage`，可用环境变量 `OH_MY_SAGE_STATE_DIR` 指定；不只在内存中，MCP 重启后仍在），30 分钟未改动自动过期。

小规则和 Web Agent 继续使用原双校验流程。草稿工具缺失时不要虚构调用，改用原流程。复杂规则草稿提交失败时会保留；成功响应丢失或重复提交时返回同一个规则 ID。

### 修改已有规则：用紧凑文本，一条规则一读一写

读写已有规则时优先使用 [规则文本格式](references/rule-text-format.md)，不要来回传节点 JSON。MCP 与 Web Agent 都有这组工具，参数相同；下文写 MCP 工具名，Web Agent 去掉 `mijia_` 前缀即可（`get_graph`、`patch_graph`、`put_graph_text`、`query_rules`、`get_log`、`check_layout`）。例外：MCP 的 `mijia_call_api` 在 Web Agent 里叫 `call_gateway_api`；`mijia_graph_draft_*` 只有 MCP 有。

1. **读**：`mijia_get_graph {id, format:"text"}` 一次拿到备注（Markdown）和全部节点（一行一个）以及 `hash`。大规则只看相关部分：`focus:["节点ID"], depth:1`。已读过且只想确认没变：`ifNoneMatch:<hash>`。
2. **找引用**：「谁在读某变量 / 谁在写某设备属性」用 `mijia_query_rules {variable:"$livingOccupied"}` 或 `{device:"客厅音箱", property:"2/1"}`，不要逐条读规则。
3. **写**：一次 `mijia_patch_graph` 完成全部改动：
   - `add`：新增节点的文本，可多行，可含 `var` 声明和 `@tts`、`@pulse` 宏；ID 已存在会拒绝，不会误覆盖。
   - `replace`：整行替换已有节点；ID 不存在会拒绝。
   - `merge`：只改个别字段或连线（`outputs` 按端口整体替换），`removeIds`：删除节点并清理连线。
   - `note`：`{section, append}`、`{replace, with}`、`{changelog}` 修改备注，不用手工拼富文本，高度自动调整。
   - `variables`：需要的变量，不存在才创建，写入失败自动删除。
   - `positions`：`{节点ID: {x, y}}` 只挪卡片；只挪位置也会保存。
   - `layout`：默认只给新卡片找空位；整理乱掉的规则用 `{mode:"full"}` 全图重排，`pinned` 指定不动的卡片。
   - `baseHash` 必传；挪卡片或重排时同时传 `baseLayoutHash`（读取时返回的 `layoutHash`），防止覆盖别人在 App 里挪过的位置。`dryRun:true` 只预览不写网关，但结构、布局、设备能力和变量校验与正式写入相同（本次声明的变量视为已存在），不通过时同样报错。
   - `name` / `enable`：改名或启停，与上面的节点改动一起写入，只保存一次。
4. **不必再单独校验和回读**：写入前已做结构与设备能力两项校验；返回值里的 `diff` 就是改动节点写入后的文本，`warnings` 列出本次新出现的结构警告（如一个输入接了多条线）和日期过滤变化，警告不阻止写入，但应向用户说明。
5. **交付前看布局**：返回值的 `layout` 列出重叠、可能重叠、穿卡连线数和交叉估计；需要确认坐标确实存进网关时传 `verifyLayout:true`（多一次网关往返），结果在 `savedPositionsVerified`。有问题先修再交付，修不了就如实报告。也可随时用只读的 `mijia_check_layout {id}` 检查，或带上 `positions` / `layout` 预览效果。穿卡和交叉是估计值，不代表原生网页实际显示，只用来判断是否好维护。保存会整条重写规则，网关可能重新加载规则，进行中的延时不保证延续，挪卡片也一样。
6. **改动很大**：MCP 下用 `scripts/rules.mjs pull` 把规则拉成本地文件，用普通文件编辑只改需要的行，再 `push`（服务端为 `mijia_put_graph_text`）；Web Agent 直接把改好的完整文本交给 `put_graph_text`。
7. **看执行情况**：`mijia_get_log {graph, minutes}`；先用 `summary:true` 看各节点执行次数，找出执行链断在哪一步。
8. `mijia_update_graph` 是整图替换，仅兼容保留，只在补丁无法表达时使用。

**⚠️ create_graph / patch_graph / put_graph_text / update_graph 内置了校验逻辑。如果节点连接有 error 级别的问题，工具会返回错误并拒绝调用 setGraph。修复后重新调用即可。**

## 节点定义

每种节点的完整 JSON 结构、字段说明和已实测的注意事项见 [米家自动化规则完全参考](references/mijia-complete-reference.md) 的「设备类 / 时间类 / 流程类 / 逻辑类 / 其他类 / 变量类节点」各节，需要时按节点类型读取对应小节。修改已有规则优先用 [规则文本格式](references/rule-text-format.md)，不必手写节点 JSON。

最容易踩的几条（细节与实测依据见参考）：

- **输入端口名**：`deviceGet`、`varGet`、`delay`、`statusLast`、`varSetNumber`、`varSetString`、`deviceGetSetVar`、`logicNot`、`modeSwitch` 用 `input`；`deviceOutput`、`condition` 用 `trigger`（condition 另有 `condition`）；`loop` 是 `start` / `stop`；`onlyNTimes`、`counter` 是 `input` / `zero`；`register` 是 `setTrue` / `setFalse`；`eventSequence` 是 `input1` / `input2`；`signalOr`、`logicOr`、`logicAnd` 是连续的 `input0..N`。
- **deviceInput 属性卡**：比较为真才向下游发信号；要同时响应「开」和「关」写两张卡（`= true` 和 `= false`）。
- **deviceGet / varGet**：必须同时声明 `output` 和 `output2`；`output2` 只表示比较不满足，不是查询失败，不能连 state 节点。查询结果不等于设备实时状态，安全动作要设计旧值和未知值保护。`deviceGetSetVar` 只有 `output`。
- **condition**：`trigger` 和 `condition` 都必须有来源；`condition` 未连接时网关允许保存，但实测不会走 `met`。
- **statusLast**：输入必须是持续状态（deviceInput 属性、varChange、timeRange、logic 节点、register、counter、statusLast），不能接 `signalOr` 等事件输出；持续为真只触发一次，要再触发需先翻回假。
- **register.output** 是上升沿：只在 false → true 那一刻发一次；接 `condition.condition` 当状态读。
- **logicNot**：输入条件不满足时它满足。
- **varChange**：只在值变化且比较为真时触发，比较本身就是过滤。
- **modeSwitch**：输出端口 `output0..N`；空分支仍占一个模式轮次；外部会改设备状态时优先用状态查询链。
- **用变量写设备属性**：数值属性 `dtype` 用 `number`，`min/max/step` 与属性范围一致；布尔属性 `dtype` 用 `boolean`，不带范围。`deviceInputSetVar` / `deviceGetSetVar` 的 `dtype` 用 `number`，不用 `int` / `float`。
- **定时与时间段**：省略 `days=` 表示「每天」（`"filter": {}`）。指定星期是「自定义」，七天全选也一样。只改时间时保留原来的[日期过滤](references/rule-text-format.md#日期过滤)。
- **delay**：`props.timeout` 是实际执行的整数毫秒；`cfg.unit` / `cfg.value` 只用于界面显示。

## 操作符与 dtype

| dtype | 允许的 operator | v1 值类型 |
|-------|----------------|----------|
| boolean | `=` | true/false |
| int | `>=`, `<=`, `=`, `!=`, `>`, `<`, `between`, `include` | 整数（`include` 时为整数数组；枚举属性必须用 `include`） |
| float | `>`, `<`, `between` | 数字 |
| string | `=` | 字符串 |

`include` 只用于整数型设备属性；`varGet` / `varChange` 不能用。

## 设备控制常见模式

常见取值（仍以目标设备 MIOT Spec 为准）：开关灯 `siid=2, piid=1, value=true/false`；亮度 `siid=2, piid=2, value=1-100`；窗帘开合 `siid=2, piid=1, value=0-100`。

## 详细参考

- [完整节点定义与校验规则](references/mijia-complete-reference.md)
- [规则文本格式](references/rule-text-format.md)
- [知识索引](references/index.md)
