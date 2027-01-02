export type Text = (zh: string, en: string) => string
export type Card = {
  id: string
  type: string
  cfg?: Record<string, unknown>
  props?: Record<string, unknown>
  outputs?: Record<string, string[]>
}
export type Graph = { id?: string; nodes: Card[]; cfg?: { enable?: boolean; userData?: { name?: string } } }
export type Event = { at: number; node?: string; did?: string; [key: string]: unknown }
export type Scenario = { start?: string; untilMs: number; events: Event[]; [key: string]: unknown }
export type Draft = {
  title: string
  example: boolean
  created?: boolean
  initialScenario?: Scenario
  before: Graph
  after: Graph
  scenario: Scenario
}
export type Action = {
  at: number
  time: string
  node: string
  did: string
  siid: number
  piid?: number
  aiid?: number
  value?: unknown
  ins?: { piid: number; value: unknown }[]
}
export type Entry = { at: number; time: string; node: string; type: string; event: string; detail: unknown }
export type Report = {
  complete: boolean
  windowSufficient: boolean
  disabled: boolean
  timelineTruncated: boolean
  actions: Action[]
  timeline: Entry[]
  warnings: Array<{ node?: string; code: string }>
}
export type Comparison = {
  before: Report
  after: Report
  complete: boolean
  changed: boolean
  equivalent: boolean | null
  variableChanges?: unknown
  execute: false
}
export type WorkerReport = {
  state: 'running' | 'recovering' | 'failed' | 'stopped'
  attempt: number
  service?: Service
}
export type Service = {
  editorSession?: string
  restoring?: boolean
  recovery?: 'failed' | 'recovering'
  attempt?: number
  platform?: 'fnos' | 'synology'
  mode: 'offline' | 'local' | 'shared'
  managed?: boolean
  endpoint?: string
  connected: boolean
  responsive: boolean
  unavailable?: boolean
  latencyMs?: number
  autoLogin?: string
  retryAfterSeconds?: number
  loginDiagnostic?: {
    stage: 'grant' | 'connect' | 'persist' | 'verify'
    code: string
    elapsedMs: number
  }
}
export const offline: Service = { mode: 'offline', connected: false, responsive: false }
export type Rule = { id: string; name: string; enable: boolean }
export type Device = {
  did: string
  name?: string
  roomName?: string
  modelName?: string
  model?: string
  urn?: string
  icon?: string
  online?: boolean
}
export type Evidence = {
  siid: number
  piid?: number
  eiid?: number
  aiid?: number
  desc?: string
  visibility?: string
  cards?: string[]
  unconfirmedCards?: string[]
  stored?: unknown[]
}
export type Agents = {
  cli: boolean
  agents: Array<{ id: string; installed: boolean; skill: boolean; callable?: boolean }>
}
export type Target = {
  host: string
  port: number
  user: string
  fingerprint: string
  project?: string
  expectedPort?: number
  password?: string
  keyPath?: string
}
export type Plan = {
  project: string
  endpoint: string
  pairCode: string
  yaml?: string
  platform?: Service['platform']
}
export type Hub = { did: string; name: string; home?: string; ip: string; model: string; online: boolean }
export type Login = {
  status: string
  desktop?: boolean
  reuse?: boolean
  error?: string
  attempt?: string
  qr?: string
  expiresIn?: number
  hubs?: Hub[]
  code?: string
}
export type Probe = {
  project?: string
  existing?: boolean
  version?: string
  targetVersion?: string
  kind?: 'managed' | 'custom' | 'external'
  action?: 'repair' | 'upgrade'
  resume?: boolean
  arch: string
  docker: string
  compose: string
  imageReady: boolean
  port: number
}
export const pretty = (input: unknown) => JSON.stringify(input, null, 2)
export const maxBytes = 8 * 1024 * 1024
export const maxBundleBytes = 26 * 1024 * 1024
function bounded(value: unknown, limit: number) {
  if (new Blob([JSON.stringify(value)]).size > limit) throw Error('too_large')
}
export function serializeDraft(d: Draft) {
  const { initialScenario: _initial, ...fields } = d
  const file = { ...fields, format: 'oh-my-sage/preview-1' }
  const readable = pretty(file)
  return new Blob([readable]).size <= maxBundleBytes ? readable : JSON.stringify(file)
}
export const mins = 60000

export function example(t: Text): Draft {
  const before: Graph = {
    nodes: [
      {
        id: 'motion',
        type: 'deviceInput',
        props: { did: 'sensor', siid: 2, eiid: 1 },
        outputs: { output: ['wait.input'] },
      },
      { id: 'wait', type: 'delay', props: { timeout: 2 * mins }, outputs: { output: ['off.trigger'] } },
      { id: 'off', type: 'deviceOutput', props: { did: 'lamp', siid: 2, piid: 1, value: false } },
    ],
  }
  return {
    title: t('走廊感应灯', 'Hallway light'),
    example: true,
    before,
    after: delay(before, 'wait', 5 * mins),
    scenario: {
      start: '23:59:00',
      weekday: 1,
      untilMs: 10 * mins,
      events: [0, 3 * mins].map((at) => ({ at, did: 'sensor', siid: 2, eiid: 1 })),
    },
  }
}

function record(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}
// The MCP contract validates the evidence envelope, but allows open-ended
// item objects. Check fields used by React before rendering a remote result.
export function evidenceFrom(v: unknown) {
  const validId = (id: unknown) => typeof id === 'number' && Number.isSafeInteger(id) && id > 0
  const names = (list: unknown) =>
    list === undefined || (Array.isArray(list) && list.every((n) => typeof n === 'string'))
  const device = record(v) && Array.isArray(v.devices) && v.devices.length === 1 ? v.devices[0] : null
  const items: unknown = record(device) && record(device.evidence) ? device.evidence.items : null
  if (
    !Array.isArray(items) ||
    !items.every(
      (e) =>
        record(e) &&
        validId(e.siid) &&
        [e.piid, e.eiid, e.aiid].filter((id) => id !== undefined).length === 1 &&
        validId(e.piid ?? e.eiid ?? e.aiid) &&
        (e.desc === undefined || typeof e.desc === 'string') &&
        (e.visibility === undefined || typeof e.visibility === 'string') &&
        names(e.cards) &&
        names(e.unconfirmedCards) &&
        (e.stored === undefined || Array.isArray(e.stored)),
    )
  )
    throw Error('invalid_response')
  return {
    items: items as Evidence[],
    complete: record(v) && record(v.evidenceScan) && v.evidenceScan.complete === true,
  }
}
export function parseGraph(v: unknown): Graph {
  const raw = record(v) && 'graph' in v ? v.graph : v
  const g = Array.isArray(raw) ? { nodes: raw } : raw
  if (!record(g) || !Array.isArray(g.nodes) || g.nodes.length === 0 || g.nodes.length > 2048)
    throw Error('invalid_graph')
  bounded(g, maxBytes)
  const ids = new Set<string>()
  for (const n of g.nodes) {
    if (
      !record(n) ||
      typeof n.id !== 'string' ||
      !n.id.trim() ||
      ids.has(n.id) ||
      typeof n.type !== 'string' ||
      (n.props != null && !record(n.props))
    )
      throw Error('invalid_graph')
    ids.add(n.id)
  }
  return g as Graph
}
export function parseScenario(s: unknown): Scenario {
  if (
    !record(s) ||
    !Array.isArray(s.events) ||
    s.events.length > 4096 ||
    typeof s.untilMs !== 'number' ||
    !Number.isSafeInteger(s.untilMs) ||
    s.untilMs < 0 ||
    s.untilMs > 31 * 86400000
  )
    throw Error('invalid_scenario')
  if (
    s.start !== undefined &&
    (typeof s.start !== 'string' || !/^([01]?\d|2[0-3]):[0-5]\d(:[0-5]\d)?$/.test(s.start))
  )
    throw Error('invalid_scenario')
  bounded(s, 2 * 1024 * 1024)
  if (
    s.date !== undefined &&
    (typeof s.date !== 'string' ||
      !/^\d{4}-\d{2}-\d{2}$/.test(s.date) ||
      !Number.isFinite(Date.parse(s.date)) ||
      new Date(s.date).toISOString().slice(0, 10) !== s.date)
  )
    throw Error('invalid_scenario')
  let last = 0
  for (const e of s.events) {
    if (
      !record(e) ||
      typeof e.at !== 'number' ||
      !Number.isSafeInteger(e.at) ||
      e.at < last ||
      e.at > s.untilMs ||
      (e.node !== undefined && typeof e.node !== 'string') ||
      (e.did !== undefined && typeof e.did !== 'string')
    )
      throw Error('invalid_scenario')
    last = e.at
  }
  return s as Scenario
}
export function draftFrom(v: unknown, fallback: string): Draft {
  if (record(v) && v.format === 'oh-my-sage/preview-1') {
    return {
      title: typeof v.title === 'string' ? v.title : fallback,
      example: false,
      created: v.created === true,
      before: parseGraph(v.before),
      after: parseGraph(v.after),
      scenario: parseScenario(v.scenario),
    }
  }
  const g = parseGraph(v)
  const name = g.cfg?.userData?.name
  return {
    title: typeof name === 'string' && name.trim() ? name : fallback,
    example: false,
    before: g,
    after: structuredClone(g),
    scenario: { start: '08:00:00', untilMs: 10 * mins, events: [] },
  }
}
export function delay(g: Graph, id: string, ms: number): Graph {
  return {
    ...g,
    nodes: g.nodes.map((n) =>
      n.id === id && n.type === 'delay' ? { ...n, props: { ...n.props, timeout: ms } } : n,
    ),
  }
}
export function clock(s: Scenario, offset: number): string {
  const [h, m, sec = 0] = (s.start || '00:00').split(':').map(Number)
  const n = h * 3600 + m * 60 + sec + Math.floor(offset / 1000)
  const fmt = (v: number) => String(v).padStart(2, '0')
  return (
    fmt(Math.floor(n / 3600) % 24) + ':' + fmt(Math.floor(n / 60) % 60) + (n % 60 ? ':' + fmt(n % 60) : '')
  )
}
export function grouped(actions: Action[]) {
  const batches = new Map<number, number>()
  for (const a of actions) batches.set(a.at, (batches.get(a.at) ?? 0) + 1)
  return Array.from(batches, ([at, count]) => ({ at, count }))
}
export function errorLabel(t: Text, error: unknown) {
  const code = error instanceof Error ? error.message : String(error)
  const labels: Record<string, string> = {
    preview_unauthorized: t(
      '服务没有开放这项操作，未发送指令。',
      'This action is disabled on the service. No command was sent.',
    ),
    export_failed: t(
      '保存失败，请选择可写入的文件夹并重试。',
      'Unable to save. Choose a writable folder and try again.',
    ),
    preview_rejected: t(
      '无法预览，已停止。请核对本地授权、设备和参数。',
      'Preview refused. Check local permissions, device and values.',
    ),
    preview_expired: t(
      '预览已失效。请重新核对设备状态。',
      'Preview expired. Check the current device state.',
    ),
    preference_unconfirmed: t(
      '未确认偏好已保存。请重新读取，并检查服务版本是否支持此设置。',
      'Preference not confirmed. Read it again and check whether your service supports this setting.',
    ),
    write_unknown: t(
      '没有收到可靠回执。请先核对实际状态，不要重复提交。',
      'No reliable receipt. Check the actual state before doing anything else.',
    ),
    busy: t('正在处理另一项操作。', 'Another operation is in progress.'),
    invalid_endpoint: t(
      '服务地址无效，请使用完整的 HTTP 或 HTTPS 地址。',
      'Enter the full HTTP or HTTPS service URL.',
    ),
    invalid_token: t('令牌不可用，请检查专用授权。', 'Check your access token.'),
    offline: t('请先连接已有服务。', 'Connect to a service first.'),
    unavailable: t(
      '服务暂时不可用，请检查地址、权限和网络。',
      'Check the address, credentials and connection.',
    ),
    invalid_response: t('服务返回的数据不完整。', 'The service returned incomplete data.'),
    evidence_unsupported: t(
      '当前服务或访问令牌未开放原生卡片查询。请核对服务版本和读取权限。',
      'This service or token does not expose card evidence. Check the service version and read permissions.',
    ),
    invalid_graph: t(
      '请使用包含 nodes 的单条规则 JSON。',
      'Choose a single rule JSON file with a nodes array.',
    ),
    invalid_scenario: t(
      '检查起始时间、事件顺序和预演时长。',
      'Check the start time, event order and duration.',
    ),
    simulation_failed: t('预演未完成，请检查卡片参数和场景输入。', 'Check the graph and scenario inputs.'),
    too_large: t(
      '单条规则最多 8 MiB，场景 2 MiB，完整草稿 26 MiB。',
      'Limits are 8 MiB per rule, 2 MiB per scenario and 26 MiB per draft.',
    ),
    desktop_only: t('请在桌面程序中打开此功能。', 'Open this feature in the desktop app.'),
  }
  return Object.hasOwn(labels, code)
    ? labels[code]
    : t('请求未完成，请检查输入与服务版本。', 'Check the input and service version.')
}
