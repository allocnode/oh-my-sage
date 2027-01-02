import { object, rows, text, timestamp, value, type Data } from './home'
import type { Graph, Rule, Text, Device } from './model'
import { cardName } from './rehearsalText'
import { emptySnapshot, inputsFor } from './rehearsal'

export function issueName(code: unknown, t: Text) {
  const reasons: Record<string, string> = {
    online: t('在线', 'Online'),
    hub_unreachable: t(
      '极客版未连接该设备，设备可能仍在线',
      'Unreachable in Geek Mode. The device may still be online.',
    ),
    no_local_route: t('中枢没有读取通道，无法确认设备状态', 'No local read channel. Device state unknown.'),
    offline: t('中枢报告离线，请核对供电和网络', 'Offline at the hub. Check power and network.'),
    missing: t('当前清单中找不到设备', 'Device missing from inventory'),
    unknown_device: t('规则中的设备已不在清单里', 'Referenced device is missing'),
    unknown_variable: t('找不到规则使用的变量', 'Referenced variable is missing'),
    unknown_property_type: t('设备规格未标明属性类型', 'Missing property type in device specification'),
    urn_mismatch: t(
      '设备型号与卡片不一致，检查是否换过设备',
      'Card and device models differ. Check for a replacement.',
    ),
    device_offline: t('设备离线，请检查供电和网络', 'Offline. Check power and network.'),
    spec_unavailable: t('未读到设备规格', 'Missing device specification'),
    unreadable_graph: t('无法读取规则内容', 'Could not read the rule'),
    no_recent_activity: t('近期没有活动记录，核对触发条件', 'No recent activity. Check triggers.'),
    enable_unreported: t('中枢没有返回启用状态', 'Enable state not reported'),
    online_unreported: t('中枢没有返回在线状态', 'Online state not reported'),
    unreported: t('未上报', 'Not reported'),
    unverified: t('尚未核实', 'Unverified'),
    stale_property: t('读数已过期，请刷新设备状态', 'Stale reading. Refresh the device.'),
    stale_variable: t('变量值已过期', 'Stale variable value'),
    event_only: t('只上报事件，平时没有持续读数', 'Events only, no continuous reading'),
    runtime_state_required: t('需要运行中的计时或计数信息', 'Needs the running timer or counter'),
    holiday_calendar_unavailable: t('未取得节假日日历', 'Holiday calendar unavailable'),
    variable_unavailable: t('没有读到变量', 'Variable unavailable'),
    redacted: t('内容已隐藏', 'Value hidden'),
    timeout: t('读取超时', 'Read timed out'),
    missing_input: t('没有输入，检查卡片连线', 'Missing input. Check connections.'),
    unresolved_dependency: t('前面的条件还无法判断', 'Waiting on another condition'),
    type_mismatch: t('条件和实际值的类型不一致', 'Condition and reading types differ'),
    device_missing: t('未找到设备', 'Device missing'),
    device_unavailable: t('未读到设备状态', 'Device unavailable'),
    device_not_sampled: t('没有设备读数', 'No device sample'),
    variable_not_sampled: t('没有变量读数', 'No variable sample'),
    unverified_cache: t('暂时无法核实缓存值', 'Unverified cached value'),
  }
  return Object.hasOwn(reasons, text(code))
    ? reasons[text(code)]
    : t('信息不足，请核对设备和卡片配置', 'Check the device and card settings')
}

export type TraceSource = { rule: Rule; data: Data; graph?: Graph; devices: Device[] }

export function diagnostics({ rule, data, graph, devices }: TraceSource, t: Text) {
  const snap = emptySnapshot()
  for (const d of devices) snap.devices.set(d.did, { ...d })
  const names = new Map<string, string>()
  const kinds = new Map(graph?.nodes.map((n) => [n.id, n.type]))
  if (graph) {
    const inputs = inputsFor(graph, graph)
    for (const node of graph.nodes) names.set(node.id, cardName(node, { t, snap, inputs }))
  }
  const card = (id: unknown) => names.get(text(id)) || t('未命名卡片', 'Unnamed card')
  const history = object(data.history),
    current = object(data.current)
  const name = text(data.name) || rule.name
  const alerts: string[] = []
  if (data.enable === false || (data.enable == null && !rule.enable))
    alerts.push(
      t('当前已停用。如需继续运行，请先启用这条规则。', 'Disabled now. Enable this rule to run it again.'),
    )
  if (history.available === false || !Array.isArray(history.events))
    alerts.push(
      t('没有读到中枢日志，无法判断是否触发。', 'Hub log unavailable. Trigger activity is unknown.'),
    )
  else if (!history.events.length)
    alerts.push(
      t(
        '这段时间没有找到匹配记录。检查中枢是否收到触发事件，或扩大时间范围。',
        'No matching entries. Check trigger delivery or widen the time range.',
      ),
    )
  if (history.truncated === true)
    alerts.push(
      t(
        '记录较多，只列出最新的部分。可以缩短时间范围。',
        'Only recent entries are shown. Try a shorter window.',
      ),
    )
  if (Number(history.skipped) > 0 || data.complete === false)
    alerts.push(t('部分日志或当前读数不完整。', 'Some log entries or current values are missing.'))
  if (!graph)
    alerts.push(
      t(
        '没有匹配的卡片版本，只能查看记录类型。',
        'Matching rule revision unavailable. Only event types can be shown.',
      ),
    )
  const blockedCards = Array.isArray(current.blockingCards) ? current.blockingCards : []
  if (graph && blockedCards.length) {
    const label = blockedCards.slice(0, 3).map(card).join(' · ')
    alerts.push(t('当前条件未满足，请检查：' + label, 'Currently blocked at ' + label))
  }
  const afterReceipt = rows(current.comparisons).filter(
    (r) => r.matches === false && r.sampleAfterReceipt === true,
  )
  for (const r of afterReceipt.slice(0, 2))
    alerts.push(
      t(
        card(r.nodeId) + '：回执后的读数与目标不同。请核对同一时段是否有其他规则也操作了这台设备。',
        card(r.nodeId) +
          ': A later reading differs from the target. Check for other rules controlling this device.',
      ),
    )
  const describe = (row: Data) => {
    const port = text(row.fromPort)
    const kind = kinds.get(text(row.fromNode))
    const query = kind === 'deviceGet' || kind === 'varGet'
    const yes = (kind === 'condition' && port === 'met') || (query && port === 'output')
    const no = (kind === 'condition' && port === 'unmet') || (query && port === 'output2')
    const branch = yes ? t('满足', 'Met') : no ? t('不满足', 'Unmet') : ''
    if (row.kind === 'link')
      return graph
        ? [card(row.fromNode), branch, card(row.toNode)].filter(Boolean).join(' → ')
        : t('卡片间传递事件', 'Recorded link')
    return (
      (row.kind === 'receipt'
        ? t('收到回执', 'Receipt')
        : row.kind === 'input'
          ? t('收到输入', 'Input')
          : t('记录', 'Entry')) +
      ' · ' +
      card(row.nodeId)
    )
  }
  const events = rows(history.events).flatMap((e) =>
    typeof e.at === 'number' ? [{ at: e.at, name, label: describe(e) }] : [],
  )
  const states = [...rows(current.conditions), ...rows(current.comparisons)].map((r) => {
    const blocked = blockedCards.includes(r.nodeId)
    const status =
      r.met === true
        ? t('满足', 'Met')
        : r.met === false
          ? t('不满足', 'Unmet')
          : r.matches === true
            ? t('当前与目标一致', 'Matches target')
            : r.matches === false
              ? t('当前与目标不同', 'Differs from target')
              : issueName(r.reason, t)
    const evidence = blocked
      ? t('当前不会沿满足分支继续', 'Positive branch currently blocked')
      : r.sampleAfterReceipt === false
        ? t('读数不晚于回执，请重新读取', 'Reading is not newer than receipt. Refresh.')
        : r.sampleAfterReceipt === true
          ? t('回执后的读数', 'Sampled after receipt')
          : r.observedAt || r.readAt
            ? timestamp(r.observedAt ?? r.readAt, t)
            : ''
    const actual =
      typeof r.actual === 'number' || typeof r.actual === 'boolean'
        ? t('读到 ', 'Read ') + value(r.actual, t)
        : ''
    return [card(r.nodeId), status, [actual, evidence].filter(Boolean).join(' · ')]
  })
  return { name, events, states, alerts, now: current.evaluatedAt, minutes: history.minutes }
}
