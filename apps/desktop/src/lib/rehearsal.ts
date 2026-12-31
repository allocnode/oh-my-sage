import type { Card, Draft, Graph, Scenario, Event } from './model'
import { mins } from './model'
import { object, rows, text, type Data } from './home'
import { native } from './native'

export type Scalar = number | boolean | string
export type Input = {
  key: string
  kind: 'property' | 'variable' | 'register'
  address: Data
  definition?: Data
  refs: Card[]
  values: Scalar[]
  dtype: string
  read: boolean
  preload: boolean
}
export type Inputs = Map<string, Input>
export type Snapshot = {
  meta: Map<string, Data>
  devices: Map<string, Data>
  values: Map<string, Scalar>
  at?: number
}

export function emptySnapshot(): Snapshot {
  return { meta: new Map(), devices: new Map(), values: new Map() }
}

// Hub origin is local to this copy of a rule. Files and chat payloads cannot opt into automatic reads.
const fromHub = new WeakSet<Graph>()
export function hubDraft(draft: Draft, at = Date.now()): Draft {
  fromHub.add(draft.before)
  // Simulation::Clock uses the hub's UTC+8 wall clock for now() and calendar tests.
  const time = new Date(at + 8 * 60 * mins).toISOString()
  const scenario = {
    ...draft.scenario,
    date: time.slice(0, 10),
    start: time.slice(11, 19),
    untilMs: draft.before.nodes.some((n) => n.type === 'alarmClock')
      ? 24 * 60 * mins
      : draft.scenario.untilMs,
  }
  return { ...draft, scenario, initialScenario: scenario }
}
export function isHubRule(d: Draft) {
  return fromHub.has(d.before)
}
export function pristine(d: Draft) {
  return (
    isHubRule(d) && d.scenario === d.initialScenario && JSON.stringify(d.before) === JSON.stringify(d.after)
  )
}

export function scalar(x: unknown): x is Scalar {
  return typeof x === 'string' || typeof x === 'boolean' || (typeof x === 'number' && Number.isFinite(x))
}
function port(x: unknown) {
  return typeof x === 'number' && Number.isSafeInteger(x) && x > 0
}
export function propertyKey(p: Data) {
  return JSON.stringify([p.did, p.siid, p.piid])
}
export function variableKey(p: Data) {
  return text(p.scope) + '/' + text(p.id)
}
export function fieldOf(card: Card) {
  const p = card.props ?? {}
  if (card.type === 'register') return 'register:' + card.id
  if (p.did && p.piid) return propertyKey(p)
  if (p.scope && p.id) return variableKey(p)
  return ''
}
export function targetValues(p: Data) {
  return [...(Array.isArray(p.v1) ? p.v1 : [p.v1]), p.v2, p.value].filter(scalar)
}

export function inputsFor(before: Graph, after: Graph) {
  const map: Inputs = new Map()
  function add(
    key: string,
    kind: Input['kind'],
    address: Data,
    n: Card,
    read: boolean,
    source: Data = n.props ?? {},
  ) {
    let input = map.get(key)
    if (!input) {
      input = { key, kind, address, refs: [], dtype: '', values: [], read: false, preload: false }
      map.set(key, input)
    }
    input.read ||= read
    input.preload ||= source.preload === true
    if (!input.refs.some((r) => r.id === n.id)) input.refs.push(n)
    const constant = rows(source.elements)
    const fixed = constant.length === 1 && constant[0].type === 'const' ? text(constant[0].value) : ''
    const vs = targetValues(source)
    if (n.type === 'varSetNumber' && fixed.trim() && Number.isFinite(+fixed)) vs.push(+fixed)
    for (const value of vs) if (!input.values.includes(value)) input.values.push(value)
    input.dtype ||=
      kind === 'register'
        ? 'boolean'
        : (kind === 'variable' ? text(source.varType) : text(source.dtype)) || (vs.length ? typeof vs[0] : '')
  }
  function variable(p: Data, n: Card, read = true) {
    if (text(p.scope) && text(p.id)) add(variableKey(p), 'variable', { scope: p.scope, id: p.id }, n, read, p)
  }
  for (const n of [...after.nodes, ...before.nodes]) {
    const p = n.props ?? {}
    if (n.type === 'register') add(fieldOf(n), 'register', { id: n.id }, n, true)
    if (text(p.did) && port(p.siid) && port(p.piid)) {
      add(
        propertyKey(p),
        'property',
        { did: p.did, siid: p.siid, piid: p.piid },
        n,
        ['deviceInput', 'deviceGet', 'deviceInputSetVar', 'deviceGetSetVar'].includes(n.type),
      )
    }
    if (n.type === 'varGet' || n.type === 'varChange' || (n.type === 'deviceOutput' && p.value === undefined))
      variable(p, n)
    if (['varSetNumber', 'varSetString', 'deviceInputSetVar', 'deviceGetSetVar'].includes(n.type))
      variable(p, n, false)
    for (const part of [...rows(p.elements), ...rows(p.ins)])
      if (part.type === 'var' || part.value === undefined) variable(part, n)
  }
  return map
}
export function kindOf(i: Input, meta: Data = {}) {
  const type = text(meta.dtype || meta.type || i.dtype).toLowerCase()
  return /bool/.test(type) ? 'boolean' : /^(string|str|text)$/.test(type) ? 'string' : 'number'
}
export function accepts(i: Input, v: unknown, meta: Data = {}): v is Scalar {
  return scalar(v) && typeof v === kindOf(i, meta)
}
function addressOf(i: Input) {
  return text(i.address.siid) + '/' + text(i.address.piid)
}
function knownValue(row: Data) {
  return !row.error && row.stale !== true && row.source !== 'unavailable' && row.source !== 'ha_cache'
}

// Request only inputs to this rule. A failed value or device must not mask other successful reads.
export async function sampleRule(
  inputs: Inputs,
  devices: string[],
  active: () => boolean = () => true,
  read = native.read,
  progress?: (data: Snapshot) => void,
  labels?: Snapshot,
) {
  const out = emptySnapshot()
  if (labels) {
    out.meta = new Map(labels.meta)
    out.devices = new Map(labels.devices)
  }
  const deadline = Date.now() + 8000
  const live = () => active() && Date.now() < deadline
  const properties = new Map<string, Input[]>()
  const scopes = new Map<string, Input[]>()
  const jobs: Array<() => Promise<void>> = []
  for (const i of inputs.values()) {
    if (i.kind === 'register' || (i.kind === 'property' && !i.read)) continue
    const groups = i.kind === 'variable' ? scopes : properties
    const k = text(i.address.did ?? i.address.scope)
    if (!groups.has(k)) groups.set(k, [])
    groups.get(k)!.push(i)
  }
  function remember(d: Data) {
    if (!text(d.did)) return
    const did = text(d.did)
    const item = out.devices.get(did) ?? {}
    out.devices.set(did, { ...item, ...d })
    for (const p of rows(d.properties)) {
      const key = propertyKey({ ...p, did })
      if ((p.did === undefined || p.did === did) && inputs.has(key))
        out.meta.set(key, { ...out.meta.get(key), ...p })
    }
  }
  for (let k = 0; k < devices.length; k += 10) {
    const dids = devices.slice(k, k + 10)
    jobs.push(async () => {
      const v = await read('get_device', { dids, detail: 'full', response_format: 'json' })
      if (!live()) return
      for (const row of rows(v.devices))
        if (dids.includes(text(row.did)) && row.found !== false) remember(row)
    })
  }
  for (const [scope, group] of scopes)
    jobs.push(async () => {
      const v = await read('get_variables', { scope, response_format: 'json' }).catch(() => undefined)
      const vars = rows(v?.variables)
      for (const input of group) {
        if (!live()) return
        const id = input.address.id
        const local =
          v?.scope === scope
            ? vars.find((r) => r.id === id && (r.scope === undefined || r.scope === scope))
            : undefined
        if (local) out.meta.set(input.key, local)
        if (!input.read) continue
        if (!local && !out.meta.has(input.key)) {
          const entry = await read('get_variable_config', { scope, id }).catch(() => undefined)
          if (!live()) return
          if (entry?.scope === scope && entry.id === id) out.meta.set(input.key, object(entry.config))
        }
        const row =
          local && knownValue(local) && accepts(input, local.value, local)
            ? local
            : await read('get_variable_value', { scope, id }).catch(() => undefined)
        if (
          live() &&
          row &&
          knownValue(row) &&
          row.id === id &&
          (row.scope === scope || (row === local && row.scope === undefined)) &&
          accepts(input, row.value, out.meta.get(input.key))
        )
          out.values.set(input.key, row.value)
      }
    })
  async function observe(device: string, part: Input[]) {
    const reply = await read('get_properties', {
      device,
      properties: part.map(addressOf),
      allowHa: false,
      maxAgeSeconds: 0,
    }).catch(() => undefined)
    if (!live()) return
    const d = rows(reply?.devices).find((r) => r.did === device)
    if (d?.online === false || d?.error === 'device_offline') {
      out.devices.set(device, { ...out.devices.get(device), online: false })
      return
    }
    if (d && knownValue(d)) {
      remember(d)
      for (const p of rows(d.properties)) {
        if (p.did !== undefined && p.did !== device) continue
        const i = part.find((field) => field.address.siid === p.siid && field.address.piid === p.piid)
        if (!i || !knownValue(p) || p.online === false || !scalar(p.value)) continue
        if (!i.dtype && !out.meta.get(i.key)?.dtype) out.meta.set(i.key, { ...p, dtype: typeof p.value })
        out.values.set(i.key, p.value)
      }
    }
  }
  for (const [device, group] of properties) {
    for (let k = 0; k < group.length; k += 32) {
      const part = group.slice(k, k + 32)
      jobs.push(() => observe(device, part))
    }
  }
  const copy = (): Snapshot => ({
    meta: new Map(out.meta),
    values: new Map([...out.values].filter(([key, v]) => accepts(inputs.get(key)!, v, out.meta.get(key)))),
    devices: new Map(out.devices),
    at: out.at,
  })
  let cursor = 0
  async function worker() {
    while (live() && cursor < jobs.length) {
      const job = jobs[cursor++]
      let timer: ReturnType<typeof setTimeout> | undefined
      try {
        await Promise.race([
          job(),
          new Promise<void>((resolve) => {
            timer = setTimeout(resolve, Math.max(0, deadline - Date.now()))
          }),
        ])
      } catch {
        /* Missing reads stay editable. */
      } finally {
        clearTimeout(timer)
      }
      if (active()) progress?.(copy())
    }
  }
  await Promise.all(Array.from({ length: Math.min(jobs.length, 4) }, worker))
  // One short, sequential retry after the initial group settles. Keep good
  // readings and avoid sending another request to known offline devices.
  const received = copy().values
  const pending = [...properties].flatMap(([id, fields]) => {
    const wanted = fields.filter((i) => !received.has(i.key))
    return !wanted.length || out.devices.get(id)?.online === false ? [] : [{ id, wanted }]
  })
  if (pending.length && live()) {
    await new Promise((resolve) => setTimeout(resolve, 180))
    for (const { id, wanted } of pending) {
      for (let k = 0; k < wanted.length; k += 32) jobs.push(() => observe(id, wanted.slice(k, k + 32)))
    }
    await worker()
  }
  out.at = Date.now()
  return copy()
}

// Keep automatic observations separate from manual values. Re-reading never overwrites a user's choices.
export function initialValues(s: Scenario) {
  const initial = object(s.initial)
  const result = new Map<string, Scalar>()
  for (const [key, v] of Object.entries(object(initial.variables))) if (scalar(v)) result.set(key, v)
  for (const [key, v] of Object.entries(object(initial.registers)))
    if (typeof v === 'boolean') result.set('register:' + key, v)
  for (const p of rows(initial.properties)) if (scalar(p.value)) result.set(propertyKey(p), p.value)
  return result
}
export function withInitial(s: Scenario, field: Input, value?: Scalar): Scenario {
  const initial = { ...object(s.initial) }
  if (field.kind === 'property') {
    const properties = rows(initial.properties).filter((p) => propertyKey(p) !== field.key)
    if (value !== undefined) properties.push({ ...field.address, value })
    initial.properties = properties
  } else {
    const variables = field.kind === 'variable'
    const collection = variables ? 'variables' : 'registers'
    const k = variables ? field.key : text(field.address.id)
    const updated = { ...object(initial[collection]) }
    if (value === undefined) delete updated[k]
    else Object.defineProperty(updated, k, { value, enumerable: true, writable: true, configurable: true })
    initial[collection] = updated
  }
  return { ...s, initial }
}
export function sampledScenario(s: Scenario, inputs: Inputs, snap: Snapshot) {
  const manual = initialValues(s)
  const initial = { ...object(s.initial) }
  const properties = rows(initial.properties).slice()
  const variables = { ...object(initial.variables) }
  let sampled = false
  for (const [key, value] of snap.values) {
    const i = inputs.get(key)
    if (!i || !i.read || manual.has(key) || !accepts(i, value, snap.meta.get(key))) continue
    if (i.kind === 'property') properties.push({ ...i.address, value })
    if (i.kind === 'variable') variables[key] = value
    sampled = true
  }
  return sampled ? { ...s, initial: { ...initial, properties, variables } } : s
}
export function deviceIds(...graphs: Graph[]) {
  return [...new Set(graphs.flatMap((g) => g.nodes.map((n) => text(n.props?.did))).filter(Boolean))]
}
export function timerField(n: Card) {
  switch (n.type) {
    case 'delay':
    case 'statusLast':
    case 'eventSequence':
      return 'timeout'
    case 'loop':
      return 'interval'
  }
}
export function changeCard(g: Graph, id: string, patch: Data): Graph {
  return { ...g, nodes: g.nodes.map((n) => (n.id === id ? { ...n, props: { ...n.props, ...patch } } : n)) }
}

// Build a genuine simulated event, including all required arguments. Never
// jump over the rule's filters when offering the one-click test.
export function fixedValue(p: Data) {
  if (p.operator === '=' && scalar(p.v1)) return p.v1
  if (p.operator === 'include' && Array.isArray(p.v1) && p.v1.length === 1 && scalar(p.v1[0])) return p.v1[0]
}
export function eventSample(
  p: Data,
  at: number,
  values?: Record<string, Scalar | undefined>,
): Event | undefined {
  if (!text(p.did) || !port(p.siid) || !port(p.eiid)) return
  const args = rows(p.arguments).map((a) => ({
    piid: a.piid,
    value: values ? values[text(a.piid)] : fixedValue(a),
  }))
  if (args.some((a) => !port(a.piid) || a.value === undefined)) return
  return { at, did: text(p.did), siid: p.siid, eiid: p.eiid, ...(args.length ? { arguments: args } : {}) }
}

export function quickEvents(g: Graph) {
  const map = new Map<string, Event>()
  for (const n of g.nodes) {
    if (n.type !== 'deviceInput' || !n.props?.eiid) continue
    const sample = eventSample(n.props, 0)
    if (sample) map.set(JSON.stringify(sample), sample)
  }
  return [...map.values()]
}

// Collapse a read followed by two opposite writes only when both branches
// act on the same boolean and no additional effects would be hidden.
export function toggleBindings(g: Graph) {
  const cards = g.nodes.filter((n) => n.type !== 'nop')
  const triggers = cards.filter((n) => n.type === 'deviceInput')
  if (
    !triggers.length ||
    cards.length !== triggers.length * 4 ||
    new Set(triggers.map((n) => n.props?.did)).size !== 1
  )
    return
  const ids = new Map(cards.map((n) => [n.id, n]))
  const bindings: Array<{ event: Event; target: Card; whenOff: Card; whenOn: Card }> = []
  const covered = new Set<string>()
  function singleOutput(n: Card, key: string, port: string) {
    const path = n.outputs?.[key]
    if (
      !Array.isArray(path) ||
      path.length !== 1 ||
      typeof path[0] !== 'string' ||
      !path[0].endsWith('.' + port)
    )
      return
    return ids.get(path[0].slice(0, -port.length - 1))
  }
  function count(n: Card) {
    return Object.values(object(n.outputs)).reduce<number>(
      (k, v) => k + (Array.isArray(v) ? v.length : Infinity),
      0,
    )
  }
  for (const n of triggers) {
    const event = eventSample(n.props ?? {}, 0)
    const target = singleOutput(n, 'output', 'input')
    if (!event || !target || target.type !== 'deviceGet' || count(n) !== 1 || count(target) !== 2) return
    const p = target.props ?? {}
    if (
      !text(p.did) ||
      !port(p.siid) ||
      !port(p.piid) ||
      typeof p.v1 !== 'boolean' ||
      !['=', '!='].includes(text(p.operator))
    )
      return
    const yes = singleOutput(target, 'output', 'trigger'),
      no = singleOutput(target, 'output2', 'trigger')
    const afterMatch = p.operator === '=' ? !p.v1 : p.v1
    if (
      !yes ||
      !no ||
      [yes, no].some((x) => x.type !== 'deviceOutput' || fieldOf(x) !== fieldOf(target) || count(x) !== 0) ||
      yes.props?.value !== afterMatch ||
      no.props?.value === afterMatch ||
      typeof no.props?.value !== 'boolean'
    )
      return
    for (const x of [n, target, yes, no]) covered.add(x.id)
    bindings.push({ event, target, whenOff: afterMatch ? yes : no, whenOn: afterMatch ? no : yes })
  }
  if (
    covered.size === cards.length &&
    new Set(bindings.map((x) => JSON.stringify(x.event))).size === bindings.length
  )
    return bindings
}
