import { object, rows, text, type Data } from './home'
import {
  clock,
  type Action,
  type Card,
  type Comparison,
  type Entry,
  type Event,
  type Graph,
  type Scenario,
  type Text,
} from './model'
import {
  fieldOf,
  variableKey,
  kindOf,
  scalar,
  timerField,
  type toggleBindings,
  type Input,
  type Inputs,
  type Snapshot,
} from './rehearsal'
import { unitLabel } from './sceneCards'

export type Labels = {
  t: Text
  inputs: Inputs
  snap: Snapshot
  note?: string
  bindings?: ReturnType<typeof toggleBindings>
}
export function localTime(value: string, t: Text) {
  return value
    .replace(/\.000$/, '')
    .replace(/^D\+0 /, '')
    .replace(/^D\+1 /, t('次日 ', 'Next day '))
    .replace(/^D\+(\d+) /, (_, day) => t('第 ' + (+day + 1) + ' 天 ', 'Day ' + (+day + 1) + ' '))
}

export function duration(ms: number, t: Text) {
  if (ms === 0) return t('立即', 'Now')
  if (!Number.isFinite(ms) || ms < 0) return t('时间未设置', 'Time not set')
  const h = Math.floor(ms / 3600000),
    m = Math.floor((ms % 3600000) / 60000),
    sec = (ms % 60000) / 1000
  return [h ? h + t(' 小时', ' h') : '', m ? m + t(' 分钟', ' min') : '', sec ? sec + t(' 秒', ' s') : '']
    .filter(Boolean)
    .join(' ')
}
export function plainName(s: unknown) {
  const value = text(s).trim()
  return /[\u3400-\u9fff]|\s/.test(value) || /^[A-Z][a-z]+$/.test(value) ? value : ''
}
export function deviceName(did: string, { snap, t }: Labels) {
  const d = snap.devices.get(did)
  return text(d?.name) || text(d?.modelName) || t('设备 ', 'Device ') + did.slice(-4)
}
function localized(p: Data, t: Text) {
  const label = [p.comment, p.desc, p.name].map(text).find((x) => /[\u3400-\u9fff]/.test(x))
  return t(label || '', plainName(p.desc) || text(p.name).replaceAll('-', ' '))
}
export function nameFor(p: Data, t: Text) {
  const labels: Record<string, string> = {
    on: t('开关', 'Power'),
    'occupancy-status': t('有人或无人', 'Presence'),
    'motion-state': t('移动状态', 'Motion'),
    'contact-state': t('开合状态', 'Contact'),
    'target-temperature': t('设定温度', 'Target temperature'),
    temperature: t('温度', 'Temperature'),
    'relative-humidity': t('湿度', 'Humidity'),
    illumination: t('光照', 'Illuminance'),
    brightness: t('亮度', 'Brightness'),
    'battery-level': t('电量', 'Battery'),
    'color-temperature': t('色温', 'Color temperature'),
    'fan-level': t('风速', 'Fan speed'),
    mode: t('模式', 'Mode'),
    'electric-power': t('功率', 'Power use'),
    ventilation: t('换气', 'Ventilation'),
    heating: t('取暖', 'Heating'),
    blow: t('吹风', 'Fan'),
    'active-fav-area': t('常看位置', 'Saved position'),
    'zoom-ratio': t('变焦倍数', 'Zoom'),
    'water-shortage-status': t('缺水提醒', 'Low water'),
    'filter-life-level': t('滤芯剩余寿命', 'Filter life'),
    status: t('工作状态', 'Status'),
    volume: t('音量', 'Volume'),
  }
  const key = text(p.name)
  if (/^von-[a-z]$/.test(key)) return t('虚拟开关 ', 'Virtual switch ') + key.slice(-1).toUpperCase()
  return Object.hasOwn(labels, key) ? labels[key] : localized(p, t)
}
export function fieldName(i: Input, c: Labels) {
  const { snap, t, inputs } = c
  const meta = i.definition ?? snap.meta.get(i.key) ?? {}
  if (i.kind === 'property') {
    const name = deviceName(text(i.address.did), c)
    const detail = nameFor(meta, t)
    // A wall switch can power a light, a fan, or something else. Use an explicit description from the rule.
    if (
      meta.name === 'on' &&
      !name.endsWith('灯') &&
      [name + '独立灯', name + '的灯', name + '灯'].some((v) => c.note?.includes(v))
    )
      return t(name + '灯', name + ' light')
    if (['ventilation', 'heating', 'blow'].includes(text(meta.name)))
      return t(name + detail, name + ' · ' + detail)

    const peers = [...inputs.values()].filter(
      (other) => other.kind === 'property' && other.address.did === i.address.did,
    )
    const sub = detail || (peers.length > 1 ? t('状态 ', 'State ') + (peers.indexOf(i) + 1) : '')
    return sub && sub !== name && !['on', 'occupancy-status'].includes(text(meta.name))
      ? name + ' · ' + sub
      : name
  }
  const label = text(object(meta.userData).name) || plainName(i.address.id)
  if (label) return label
  const index = [...inputs.values()].filter((other) => other.kind === i.kind).indexOf(i) + 1
  return (i.kind === 'register' ? t('记忆开关 ', 'Memory switch ') : t('规则变量 ', 'Rule variable ')) + index
}

export function choices(i: Input, meta: Data = {}) {
  if (kindOf(i, meta) === 'boolean') return [true, false]
  const options = rows(meta.list)
    .map((v) => v.value)
    .filter(scalar)
  if (options.length) return [...new Set(options)]
  const values = i.values.filter((v) => typeof v === kindOf(i, meta))
  if (values.length === 2 && values.includes(0) && values.includes(1)) return [0, 1]
  return []
}
export function formatValue(i: Input, v: unknown, c: Labels) {
  const { snap, t } = c
  if (v === undefined || v === null) return t('待选择', 'Choose a value')
  const meta = i.definition ?? snap.meta.get(i.key) ?? {}
  const item = rows(meta.list).find((row) => row.value === v)
  if (item && optionLabel(item, t)) return optionLabel(item, t)
  if (typeof v === 'boolean') {
    if (meta.name === 'water-shortage-status')
      return v ? t('缺水', 'Low water') : t('水量正常', 'Water level OK')
    return v ? t('开', 'On') : t('关', 'Off')
  }
  if (typeof v === 'number') {
    if (
      i.kind === 'variable' &&
      (v === 0 || v === 1) &&
      i.values.includes(0) &&
      i.values.includes(1) &&
      /标记|窗口|允许|启用|开关|enabled|flag|window/i.test(fieldName(i, c))
    )
      return v ? t('开启', 'On') : t('关闭', 'Off')
    if (v > 946684800000 && v < 4102444800000 && i.kind === 'variable')
      return new Date(v).toLocaleString(t('zh-CN', 'en-US'), { timeZone: 'Asia/Shanghai', hour12: false })
    return String(v) + unitLabel(text(meta.unit))
  }
  return text(v) || t('空文本', 'Empty text')
}
export function condition(i: Input, n: Card, c: Labels) {
  const p = n.props ?? {}
  const { t } = c
  const show = (v: unknown) => formatValue(i, v, c)
  if (p.operator === 'include' && Array.isArray(p.v1)) return p.v1.map(show).join(t(' 或 ', ' or '))
  if (p.operator === 'between') return show(p.v1) + ' – ' + show(p.v2)
  const op: Record<string, string> = {
    '=': '',
    '!=': t('不等于 ', 'Not '),
    '>': t('高于 ', 'Above '),
    '<': t('低于 ', 'Below '),
    '>=': t('至少 ', 'At least '),
    '<=': t('至多 ', 'At most '),
  }
  if (scalar(p.v1)) return (op[text(p.operator)] ?? '') + show(p.v1)
  if (scalar(p.value)) return show(p.value)
  return t('状态发生变化', 'State changes')
}

// The same event ID may represent several physical buttons. Its argument
// definition gives the key names, while the rule gives the allowed values.
export function eventSpec(p: Data, c: Labels) {
  return rows(c.snap.devices.get(text(p.did))?.events).find((e) => e.siid === p.siid && e.eiid === p.eiid)
}
export function argumentSpec(p: Data, arg: Data, c: Labels) {
  return rows(eventSpec(p, c)?.arguments).find((a) => a.piid === arg.piid)
}
export function eventLabel(p: Data, c: Labels) {
  const { t } = c
  const action = eventSpec(p, c) ?? {}
  const labels: Record<string, string> = {
    click: t('单击', 'Press'),
    'double-click': t('双击', 'Double-press'),
    'long-press': t('长按', 'Hold'),
    'switch-click': t('按下', 'Press'),
    'on-click': t('按下「开」键', 'Press on'),
    'off-click': t('按下「关」键', 'Press off'),
    'motion-detected': t('检测到移动', 'Motion detected'),
    'doorbell-ring': t('门铃响起', 'Doorbell rings'),
    'low-battery': t('电量低', 'Low battery'),
    'someone-at-the-door': t('有人在门口', 'Visitor at the door'),
    'someone-appeared': t('检测到有人', 'Person detected'),
    'pet-appeared': t('检测到宠物', 'Pet detected'),
  }
  const name = text(action.name)
  const verb = Object.hasOwn(labels, name)
    ? labels[name]
    : localized(action, t) || t('设备事件', 'Device event')
  const pieces = rows(p.arguments)
    .map((arg) => {
      const def = argumentSpec(p, arg, c)
      const selected = scalar(arg.value) ? [arg.value] : Array.isArray(arg.v1) ? arg.v1 : [arg.v1]
      const labels = selected.filter(scalar).map((value) => {
        const item = rows(def?.list).find((x) => x.value === value)
        if (item) return optionLabel(item, t)
        if (def?.name === 'button-type' || text(def?.name).endsWith('switch-id'))
          return t('按键 ' + value, 'key ' + value)
        return text(value)
      })
      return labels.join(t('或', ' or '))
    })
    .filter(Boolean)
  if (!pieces.length) {
    const others = rows(c.snap.devices.get(text(p.did))?.events).filter((e) => e.name === name)
    const k = others.findIndex((e) => e.siid === p.siid && e.eiid === p.eiid)
    return others.length > 1 && k >= 0 ? t('第 ' + (k + 1) + ' 路 · ' + verb, verb + ' · ' + (k + 1)) : verb
  }
  return verb + t('', ' ') + pieces.join(t('、', ', '))
}
function optionLabel(item: Data, t: Text) {
  const zh = text(item.comment),
    en = text(item.description)
  return t(zh || en, en || zh)
}
function serviceAction(p: Data, t: Text) {
  const actions: Record<string, string> = {
    toggle: t('切换开关', 'Toggle power'),
    'execute-text-directive': t('执行语音指令', 'Run voice command'),
    'play-text': t('播报文字', 'Speak text'),
    'ptz-calibrate': t('校准云台', 'Calibrate camera'),
    play: t('播放', 'Play'),
    pause: t('暂停', 'Pause'),
    stop: t('停止', 'Stop'),
  }
  const name = text(p.name)
  return Object.hasOwn(actions, name) ? actions[name] : localized(p, t) || t('执行设备动作', 'Run action')
}
const two = (v: unknown) => text(v).padStart(2, '0')
function time(p: Data) {
  return two(p.hour) + ':' + two(p.minute) + (Number(p.second) ? ':' + two(p.second) : '')
}
export function cardName(n: Card | undefined, c: Labels) {
  const { t } = c
  if (!n) return t('规则步骤', 'Rule step')
  const p = n.props ?? {}
  const input = c.inputs.get(fieldOf(n))
  const label =
    input && (!p.did || input.kind === 'property')
      ? fieldName(input, c)
      : p.did
        ? deviceName(text(p.did), c)
        : ''
  if (n.type === 'deviceOutput' && p.aiid) {
    const a = rows(c.snap.devices.get(text(p.did))?.actions).find(
      (a) => a.siid === p.siid && a.aiid === p.aiid,
    )
    return label + ' · ' + serviceAction(a ?? {}, t)
  }
  if (n.type === 'deviceInput' && p.eiid) return label + ' · ' + eventLabel(p, c)
  if (n.type === 'alarmClock')
    return p.type === 'sunrise' || (p.type === 'sunset' && p.isSunset === false)
      ? t('日出', 'Sunrise')
      : p.type === 'sunset'
        ? t('日落', 'Sunset')
        : t('定时 ', 'Schedule ') + time(p)
  if (n.type === 'timeRange') return time(object(p.start)) + ' – ' + time(object(p.end))
  if (n.type === 'varSetNumber' || n.type === 'varSetString') {
    const parts = rows(p.elements)
    if (parts.length === 1 && parts[0].type === 'const') {
      const v = text(parts[0].value)
      if (v === 'now()') return t('记录当前时间', 'Record time') + ' · ' + label
      if (n.type === 'varSetNumber' && input && v !== '' && Number.isFinite(+v)) {
        const state = formatValue(input, +v, c)
        if (state === t('开启', 'On') || state === t('关闭', 'Off'))
          return t(state + '「' + label + '」', 'Turn ' + label + ' ' + state.toLowerCase())
        return label + ' → ' + state
      }
    }
    return t('更新', 'Update ') + label
  }
  if (input && ['deviceGet', 'deviceInput', 'varChange', 'varGet'].includes(n.type))
    return label + ' · ' + condition(input, n, c)
  if (input && n.type === 'deviceOutput')
    return (
      label + ' · ' + (scalar(p.value) ? formatValue(input, p.value, c) : t('按变量设置', 'Use variable'))
    )
  if (n.type === 'register') return label
  if (n.type === 'onlyNTimes')
    return t('最多触发 ' + text(p.n) + ' 次', 'Trigger at most ' + text(p.n) + ' times')
  if (n.type === 'counter')
    return t('累计 ' + text(p.n) + ' 次后触发', 'Trigger after ' + text(p.n) + ' times')
  if (n.type === 'deviceInputSetVar' || n.type === 'deviceGetSetVar') {
    const target = c.inputs.get(variableKey(p))
    const device = label
    return (
      (n.type === 'deviceInputSetVar' ? t('收到', 'When receiving ') : t('查询', 'Read ')) +
      device +
      (target ? t('，记为', ' → ') + fieldName(target, c) : t('的数据', ' data'))
    )
  }
  const types: Record<string, string> = {
    onLoad: t('规则启用时', 'When the rule starts'),
    logicAnd: t('同时满足', 'All conditions'),
    logicOr: t('任一满足', 'Any condition'),
    logicNot: t('条件不成立', 'Condition is false'),
    signalOr: t('任一路径触发', 'Any path'),
    condition: t('判断条件', 'Check condition'),
    delay: t('延时执行', 'Wait'),
    statusLast: t('连续满足', 'Hold for'),
    loop: t('循环间隔', 'Repeat every'),
    eventSequence: t('先后触发', 'Within'),
    deviceOutput: t('操作设备', 'Device command'),
    varGet: t('检查变量', 'Check variable'),
    modeSwitch: t('切换模式', 'Change mode'),
    nop: t('备注', 'Note'),
  }
  const name = Object.hasOwn(types, n.type) ? types[n.type] : t('规则步骤', 'Rule step')
  const timer = timerField(n)
  return timer ? name + ' ' + duration(Number(p[timer] ?? 0), t) : [label, name].filter(Boolean).join(' · ')
}
export function actionName(a: Action, c: Labels) {
  if (a.aiid) return cardName({ id: a.node, type: 'deviceOutput', props: { ...a } }, c)
  const i = c.inputs.get(fieldOf({ type: 'deviceOutput', id: a.node, props: { ...a } }))
  if (i) {
    const name = fieldName(i, c)
    const value = formatValue(i, a.value, c)
    if (
      typeof a.value === 'boolean' &&
      ['on', 'ventilation', 'blow', 'heating'].includes(text(c.snap.meta.get(i.key)?.name))
    )
      return a.value ? c.t('打开' + name, 'Turn on ' + name) : c.t('关闭' + name, 'Turn off ' + name)
    return name + ' · ' + value
  }
  return [deviceName(a.did, c), text(a.value)].filter(Boolean).join(' · ')
}
export function eventName(e: Event, g: Graph, c: Labels) {
  if (e.node)
    return cardName(
      g.nodes.find((n) => n.id === e.node),
      c,
    )
  if (e.eiid) return cardName({ id: '', type: 'deviceInput', props: e }, c)
  const i = c.inputs.get(fieldOf({ id: '', type: '', props: e }))
  if (!i) return c.t('状态变化', 'State change')
  return fieldName(i, c) + ' · ' + formatValue(i, e.value, c)
}

export function explanation(code: unknown, t: Text): string {
  switch (code) {
    case 'missing_preload':
    case 'missing_or_invalid_sample':
    case 'unknown_variable':
      return t('请选择开始时的状态', 'Choose a starting value')
    case 'invalid_count':
      return t('次数应为大于零的整数', 'Enter a positive whole number of times')
    case 'no_modes':
    case 'unknown_mode':
      return t('没有找到可切换的模式，请检查连接的动作', 'Check the actions connected to this mode')
    case 'event_cannot_supply_state':
      return t('这里需要持续的状态，单次事件无法判断', 'Choose a state instead of a single event')
    case 'unsupported_output':
    case 'unsupported_event_destination':
      return t('这条连线还无法模拟，结果可能不完整', 'This connection cannot be simulated yet')
    case 'invalid_timer':
      return t('请检查等待时间是否有效', 'Check the duration')
    case 'device_offline':
      return t('设备在这个场景中离线', 'Offline in this scenario')
    case 'unknown_time_filter':
    case 'unknown_alarm_or_calendar':
      return t('缺少这一天的日历或日出日落时间', 'Calendar or daylight information is missing')
    case 'unknown_condition':
    case 'unknown_property_condition':
    case 'unknown_variable_condition':
      return t('条件无法判断，请检查状态和取值范围', 'Check the value and comparison range')
    case 'event_argument_missing':
    case 'invalid_event_filter':
    case 'unknown_event_condition':
    case 'too_many_event_filters':
      return t('设备事件的参数不完整，请换一个事件', 'Check the event details or try another event')
    case 'invalid_variable_value':
    case 'unknown_assignment':
      return t('无法计算这个值，请检查用到的变量', 'Check the source values for this calculation')
    case 'invalid_action_address':
    case 'invalid_output_value':
    case 'invalid_action_argument':
    case 'invalid_action_arguments':
      return t('检查设备和动作的取值', 'Check the device and its action settings')
    default:
      return t('这一步还无法模拟', 'This step cannot be simulated yet')
  }
}
export function warningLines(report: Comparison, before: Graph, after: Graph, c: Labels) {
  const entries = new Set<string>()
  for (const [r, g] of [
    [report.before, before],
    [report.after, after],
  ] as const) {
    for (const w of r.warnings) {
      const n = g.nodes.find((n) => n.id === w.node)
      const i = n && c.inputs.get(fieldOf(n))
      entries.add((i ? fieldName(i, c) : cardName(n, c)) + ' · ' + explanation(w.code, c.t))
    }
  }
  return Array.from(entries)
}
export function traceText(e: Entry, s: Scenario, t: Text) {
  switch (e.event) {
    case 'assumed_feedback':
      return t('假设设备已更新状态', 'Assumed device update')
    case 'armed':
      return t('开始计时，预计到 ', 'Timer set for ') + clock(s, Number(e.detail))
    case 'stopped':
      return t('已停止计时', 'Timer stopped')
    case 'state':
      return e.detail === true
        ? t('满足', 'True')
        : e.detail === false
          ? t('不满足', 'False')
          : t('还不知道', 'Unknown')
    case 'receive':
      return t('开始处理', 'Started')
    case 'emit':
      return ['unmet', 'output2'].includes(text(e.detail))
        ? t('未满足，走另一条分支', 'Condition not met, taking alternate path')
        : t('触发下一步', 'Triggered next step')
    case 'injected':
      return t('按设定触发', 'Triggered by test')
    case 'intent':
      return t('预计执行', 'Would run')
    case 'ignored_offline':
    case 'blocked_offline':
      return t('模拟离线，已跳过', 'Skipped while offline')
    case 'variable_write':
      return t('已更新模拟值', 'Simulated value updated')
    case 'variable_unchanged':
      return t('数值没有变化', 'Value unchanged')
    case 'unknown':
      return explanation(e.detail, t)
    default:
      return t('已处理', 'Processed')
  }
}
export function blankResult(r: Comparison, t: Text) {
  if (r.after.disabled) return t('这条规则已停用', 'This rule is disabled')
  if (!r.after.complete) return t('还缺少预演条件', 'Check the missing inputs')
  if (!r.after.windowSufficient) return t('还有步骤在等待', 'A timer is still running')
  return t('这段时间内不会操作设备', 'No device actions in this time window')
}
export function timerName(n: Card, c: Labels) {
  const { t } = c
  return n.type === 'statusLast'
    ? t('条件持续', 'Condition holds for')
    : n.type === 'eventSequence'
      ? t('两次触发间隔不超过', 'Within')
      : n.type === 'loop'
        ? t('每隔', 'Every')
        : t('延时', 'Wait')
}
export function readableNote(g: Graph) {
  return g.nodes
    .filter((n) => n.type === 'nop')
    .map((n) =>
      rows(object(n.cfg).contents)
        .map((line) => text(line.insert))
        .join('')
        .trim(),
    )
    .filter(Boolean)
    .join('\n\n')
}
