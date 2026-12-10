# 实验索引与证据状态

## 状态机

```text
video
→ ui-sample
→ graph-diff
→ local-tested
→ gateway-roundtrip
→ runtime-verified
→ reusable-pattern
```

终止或限制状态：

- `conflicted`：来源内部矛盾，等待新证据。
- `rejected`：实验证明不成立。
- `private-only`：含家庭、门锁、人员或网络敏感信息。

状态只能凭证据向前升级。状态表示当前最高证据，不要求所有项目都从 `video` 开始；不适用步骤可记为 N/A。静态双校验不能替代运行验证；单次成功不能证明边界和跨设备通用性。`reusable-pattern` 还必须满足脱敏、跨场景适用和边界明确。

## 实验记录最小字段

- 实验 ID 和关联案例/模式 ID。
- 目标与预期行为。
- 来源与当前状态。
- 变量、节点角色和关键连接。
- UI 样本和规则 diff。
- 本地测试、网关回读和实机结果。
- 清理记录。
- 冲突、失败和适用边界。
- 隐私等级。

项目仓库只保存脱敏、可公开、可复现的实验。家庭级原始证据保留在私有案例库。

## 当前待验证主题

| 主题 | 当前状态 | 最小验证 |
|---|---|---|
| `deviceGet` 新鲜度 | video | 正常上报、刚断电、已离线、从未上报四种状态下记录两分支和日志 |
| trigger / condition / else 时序 | runtime-verified | 已确认先事件后状态不回补、false 走 unmet；未知状态仍需验证 |
| 空输入与空输出 | runtime-verified | 已确认 modeSwitch 空输出占用轮次；logicAnd、logicOr、signalOr 空输入仍待验证 |
| 枚举多选集合 | video | 执行集合外→内、集合内切换、离开后再进入，记录触发次数和真实图 JSON |
| 模式游标与状态查询链 | video | App 外部改档后立即/延迟触发，比较查询值、下一动作和异常兜底 |
| 虚拟事件协同 | runtime-verified | 已确认网关规则可产生并消费同名字符串事件；App 创建、通知往返及重复触发仍待验证 |
| 启动恢复动作 | video, conflicted | 用无害灯记录规则启用、设备上线、延迟动作和人工操作竞争的时间线 |
| 节律渐变 | video, conflicted | 三分钟短区间验证初始化、步长、终点夹紧、中途关灯、重启和停止 |
| 保存规则对 modeSwitch / register 的影响 | video | 置位后保存规则，回读 register 是否变为未知、modeSwitch 是否回到第一档 |
| 逻辑卡的边沿触发 | video | 三个状态依次成立，记录 logicOr / logicAnd 下游 condition 的执行次数 |
| statusLast 与 delay 的取消语义 | video | 状态持续 8 秒后消失，比较 `last 10s` 与 `delay 10s` 是否输出 |
| 离线设备的查询与动作 | video | 设备离线后分别记录 deviceGet 两出口与 deviceOutput 下游是否继续 |
| 区间比较的重复上报 | video | 窗帘连续移动时记录 `between` 触发的 deviceInput 次数 |

## 已验证命题

验证批次：`EXP-20260726-01`，当前中枢网关，临时规则创建、回读变量、删除规则及变量后确认无残留。

| 命题 | 状态 | 本轮结果 | 未覆盖边界 |
|---|---|---|---|
| `month()` 可在规则运行时返回月份 | runtime-verified | 返回 `7` | 时区、跨月 |
| `hours()` 可在规则运行时返回小时 | runtime-verified | 返回 `17` | 时区、夏令时 |
| `min()` 可夹紧渐变终点 | runtime-verified | 超调表达式被夹紧为 `25` | 下降段、设备步进 |
| `deviceGet` 按比较结果走双分支 | runtime-verified | 当前开关命中满足分支 | 离线、未知、旧值时长 |
| 事件先到、状态稍后变真不会回补 | runtime-verified | 事件早约 500 ms，`met` 未执行 | 不同状态源、固件 |
| 条件为 false 时执行 `unmet` | runtime-verified | `unmet` 分支执行一次 | 未知值 |
| counter 可在第 3 轮停止 loop | runtime-verified | 循环变量最终为 `3` | 重启、并发启动 |
| modeSwitch 空输出仍占一个轮次 | runtime-verified | A、B 各执行一次，第三空档终止链 | 重启后游标 |
| 网关虚拟事件可由规则产生并消费 | runtime-verified | 同名字符串事件被消费一次 | App 通知、重复触发、跨规则重启 |

验证批次：`EXP-20261210-01`，当前中枢网关，两条只用本规则变量、不碰设备的临时规则，读回变量后删除规则，确认作用域变量随之消失。

| 命题 | 状态 | 本轮结果 | 未覆盖边界 |
|---|---|---|---|
| 正在计时的 delay 再次被触发时重新计时，只输出一次 | runtime-verified | `delay 6s` 在第 0 秒和第 3 秒各收到一次，只输出一次，耗时 9003 ms | 两个不同 delay 卡串联时的组合行为 |
| 同一条执行链里连续写同一变量，`varChange` 收不到中间值 | runtime-verified | 值 1 → 写 0 → 写 1，`vchange = 1` 未触发 | 中间值是否单独产生事件、跨规则消费者 |
| 两次写之间加 10 ms delay，`varChange` 能看到变化 | runtime-verified | 同样写 0 再写 1，`vchange = 1` 触发一次 | 更短间隔、网关负载高时 |
| `onlyNTimes(1)` + `delay` 回到 `zero` 可做冷却 | runtime-verified | 1 秒一次共 8 次输入，冷却 3 秒，放行 3 次 | 冷却期间规则重新加载 |
| 同一输出端口的多条连线按 outputs 顺序执行 | runtime-verified（单次） | 先连 `=1` 后连 `=2`，最终值为 2 | 只观察一次；不要依赖连线顺序，需要先后时用串联 |

验证批次：`EXP-20261210-02`，同样只用本规则变量的临时规则，测完删除并确认无残留。

| 命题 | 状态 | 本轮结果 | 未覆盖边界 |
|---|---|---|---|
| `varChange` 的比较条件是过滤：只在比较为真时触发 | runtime-verified | 变量依次 0、3、1、9、1（间隔 300 ms）：`= 1` 触发 2 次，`between 2 5` 触发 1 次 | `deviceInput` 未单独实测；全局变量、跨规则消费者 |
