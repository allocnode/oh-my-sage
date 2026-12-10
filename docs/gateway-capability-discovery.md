# 网关能力发现方法

> 维护者文档：需要本仓库的 `ref/` 参考代码和 `src/` 源码，不随 Skill 分发。用户侧 Agent 需要的固件变化结论在 Skill 的 [gateway-firmware.md](../.agents/skills/mijia-automation/references/gateway-firmware.md)。

这套流程用于发现网关已经支持、但当前 Core/MCP 尚未封装的能力。目标是形成可复核的证据链，而不是试猜接口名。

## 证据优先级

1. **米家前端参考代码**：搜索仓库 `ref/` 中前端 bundle 实际调用的方法名、参数和响应处理。
2. **项目现有封装**：搜索 `src/core/` 和 `src/mcp/`，确认该方法是已封装、部分封装还是完全缺失。
3. **真实规则与设备能力**：读取现有规则和 `mijia_get_device`，从网关已保存对象反推节点结构、URN、字段和值域。
4. **安全的原始 API 验证**：只读方法可通过 `mijia_call_api` 验证。写入、删除和未知方法不能通过放宽白名单试探。
5. **专用工具的最小可逆实验**：确认写 API 后先实现类型化 Core 包装和专用 MCP 工具，再用临时对象验证完整生命周期并清理。

`getApiList` 在部分网关固件上可能报内部错误，不能把它当成唯一的能力清单。猜测的 API 返回“方法不存在”也只能否定该名称，不能否定整类能力。

## 从证据到实现

1. 在 `ref/` 搜索功能关键词及候选方法名，例如 `createVar`、`deleteVar`、`getVarConfig`、`getVarValue`。
2. 搜索所有 `gateway.callApi(...)` 和 `server.registerTool(...)`，列出现有 API 与 MCP 工具。
3. 对两份清单做差集，确认缺口，不要重复实现已有功能。
4. 从前端调用点提取真实参数结构，不凭方法名猜参数。
5. 在 `src/core/tools/` 添加最小包装，遵循 `{ success, data/error }` 返回约定。
6. 在 `src/mcp/tools/` 注册专用工具并做输入校验。高风险写操作不要加入通用 `mijia_call_api` 白名单。
7. 导出新函数、运行类型检查和 MCP 构建，然后重启 MCP。工具列表在进程启动时固定，旧进程看不到新注册工具。
8. 用临时对象执行创建、读取配置、读取值、修改、回读、删除、确认不存在的完整测试。
9. 把实测约束写入 Schema、测试和 Skill，避免后续模型重复试错。

## 变量能力的发现实例

历史实现遵循了上述路径：

1. 在米家前端参考 JS 中找到 `createVar`、`deleteVar`、`getVarConfig`、`getVarValue`、`setVarConfig` 和 `setVarValue`。
2. 对比代码发现 MCP 当时只封装了变量列表和 `setVarValue`，因此确认是封装缺口，而不是网关缺少变量能力。
3. 新增 Core 包装和 `mijia_create_variable`、`mijia_delete_variable`、`mijia_get_variable_config`、`mijia_get_variable_value`。
4. 编译并重启 MCP 后，第一次使用带下划线的临时 ID 返回 `Invalid id format`。
5. 改用纯字母数字 ID 后创建成功，随后删除成功，由此确认变量 ID 必须匹配 `^[a-zA-Z0-9]+$`。
6. 后续完整生命周期测试再次确认创建、读取、修改和删除均可用。

这里最重要的结论不是某个变量 API，而是诊断边界：

- 当前工具列表只说明当前 MCP 进程暴露了什么。
- `mijia_call_api` 白名单只说明通用维护入口允许什么。
- 规则节点失败只说明节点运行语义，不代表底层配置 API 不存在。
- 网关能力需要由前端调用证据、源码实现和真实网关实验共同确认。

## 回归排查

如果某项能力以前成功、现在工具消失：

1. 查 Git 历史和当前分支，确认代码是否在整理其他 PR 时被误删。
2. 对比 `src` 与实际运行的 `dist`，确认是否只缺构建。
3. 重启 MCP，排除旧进程仍在使用旧工具清单。
4. 若普通日志不足以证明历史行为，可查询 MCP 客户端会话记录中的原始 tool 调用；成功调用的输入和输出比文字总结更可靠。
5. 恢复后补自动测试和 Skill 说明，不只恢复代码。

## 中枢固件版本带来的能力变化

固件更新会改变「哪些自动化在本地执行」和个别节点的运行结果，但不一定改变极客版的节点集合。判断有没有新能力，先对比网关当前加载的前端：网关首页 `http://<网关 IP>/` 列出的 `ai-config-v5.*.js`、`gateway.*.js` 文件名，与仓库 `ref/` 中的版本比较节点类型和卡片文字。

中枢软件 0.10.8 → 0.11.5（官方更新说明）：

| 更新项 | 对极客版规则的影响 |
|---|---|
| 米家 App 普通自动化里的「属性状态持续」「否则」「循环」改为本地执行 | 极客版一直在本地执行，节点（`statusLast`、`condition.unmet` / `deviceGet.output2`、`loop`）没有变化。只影响用户在 App 普通自动化和极客版之间的选择 |
| App 普通自动化新增「品类快捷开关」，并支持嵌套执行其他自动化 | 实测（视频作者）仍未显示本地图标。极客版前端的 26 种节点类型与升级前完全相同，没有新增「执行其他自动化」节点；跨规则联动仍用全局变量或虚拟事件 |
| 修复节假日生效时间段跨天判断错误 | 影响 `timeRange` / `alarmClock` 的 `days=workday` / `days=holiday` 跨午夜窗口，见 [时间与时长模式](../.agents/skills/mijia-automation/references/patterns/time-and-duration.md) |
| 修复旋钮调光跳变 | 设备侧修复，与规则编写无关 |

2026-12 对一台中枢网关的核对：前端节点类型 26 种，与仓库 `ref/` 一致；卡片名「状态与 / 状态或 / 状态非」只是 `logicAnd` / `logicOr` / `logicNot` 的简化显示名。
