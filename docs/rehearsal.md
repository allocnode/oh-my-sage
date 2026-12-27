# 规则预演 · Offline rule simulation

使用 0.8 试用版的原生 CLI。命令读取本地 JSON，不需要中枢登录。桌面版的「规则预演」复用同一个 Rust 引擎。

The native CLI reads JSON files locally. The desktop timeline uses the same Rust engine.

**before.json**

```json
{"nodes":[
  {"id":"motion","type":"deviceInput","props":{"did":"sensor","siid":2,"eiid":1},"outputs":{"output":["wait.input"]}},
  {"id":"wait","type":"delay","props":{"timeout":120000},"outputs":{"output":["off.trigger"]}},
  {"id":"off","type":"deviceOutput","props":{"did":"lamp","siid":2,"piid":1,"value":false}}
]}
```

另存为 **after.json**，将 `120000` 改为 `300000`。Copy the file and change the two-minute timeout to five minutes.

**scenario.json**

```json
{"start":"23:59:00","weekday":1,"untilMs":600000,"events":[
  {"at":0,"did":"sensor","siid":2,"eiid":1},
  {"at":180000,"did":"sensor","siid":2,"eiid":1}
]}
```

```sh
mijia-geek-mcp rules simulate before.json scenario.json
mijia-geek-mcp rules compare before.json after.json scenario.json
```

两次触发相隔三分钟。原规则预计次日 00:01 和 00:04 各发送一次关灯指令。改成五分钟后，第二次触发重置计时，预计只在 00:07 发送一次。模拟不会改变灯的状态。

With two events three minutes apart, the original rule sends off commands at 00:01 and 00:04 the next day. The second event restarts the five-minute timer in the edited rule. Only one off command remains, at 00:07.

- `at` 和 `untilMs` 为相对开始时刻的毫秒数。直接注入 `{"at":0,"node":"motion"}` 跳过该节点的触发判断。Direct injection bypasses that trigger's condition.
- `execute=false` 表示无设备操作。No command is dispatched.
- `complete=false` 时检查警告、外部输入和等待中的计时器。Investigate warnings and pending timers before drawing conclusions.
- `equivalent=true` 只在本次输入和观察时段内成立。Equivalence is scoped to the tested scenario.
