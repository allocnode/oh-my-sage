// @vitest-environment jsdom
import { useState } from 'react'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { Preview } from '../src/components/Preview'
import {
  draftFrom,
  serializeDraft,
  type Comparison,
  type Draft,
  type Graph,
  type Report,
} from '../src/lib/model'
import {
  hubDraft,
  initialValues,
  inputsFor,
  isHubRule,
  deviceIds,
  propertyKey,
  sampledScenario,
  sampleRule,
  withInitial,
  toggleBindings,
  changeCard,
} from '../src/lib/rehearsal'
import { explanation } from '../src/lib/rehearsalText'

const { read, compare } = vi.hoisted(() => ({
  read: vi.fn<(name: string, args?: Record<string, unknown>) => Promise<Record<string, unknown>>>(),
  compare: vi.fn<(d: Draft) => Promise<Comparison>>(),
}))
vi.mock('../src/lib/native', () => ({ native: { read, compare } }))

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.resetAllMocks()
})
const t = (zh: string) => zh
const lamp = { did: 'lamp', siid: 2, piid: 1 }
const person = { did: 'presence', siid: 2, piid: 3 }
const lampKey = propertyKey(lamp)
const motionKey = propertyKey(person)
function graph(): Graph {
  return {
    cfg: { enable: true },
    nodes: [
      {
        id: 'lightOn',
        type: 'deviceInput',
        props: { ...lamp, dtype: 'bool', operator: '=', v1: true, preload: true },
      },
      {
        id: 'vacant',
        type: 'deviceInput',
        props: { ...person, dtype: 'uint8', operator: 'include', v1: [0], preload: true },
      },
      {
        id: 'recheck',
        type: 'deviceGet',
        props: { ...person, dtype: 'uint8', operator: 'include', v1: [1] },
      },
      {
        id: 'bootFlag',
        type: 'varGet',
        props: { scope: 'local', id: 'flag', operator: '=', v1: 1, varType: 'number' },
      },
      { id: 'off', type: 'deviceOutput', props: { ...lamp, value: false } },
      { id: 'wait', type: 'statusLast', props: { timeout: 5000 } },
      { id: 'wait2', type: 'delay', props: { timeout: 60000 } },
    ],
  }
}
const devices = [
  { did: 'lamp', name: '玄关灯', properties: [{ ...lamp, dtype: 'bool', name: 'on' }] },
  {
    did: 'presence',
    name: '人体传感器',
    properties: [
      {
        ...person,
        name: 'occupancy-status',
        dtype: 'uint8',
        list: [
          { value: 0, comment: '无人' },
          { value: 1, comment: '有人' },
        ],
      },
    ],
  },
]
const metadata = { scope: 'local', id: 'flag', type: 'number', userData: { name: '关灯标记' } }
async function respond(name: string, args: Record<string, unknown> = {}) {
  if (name === 'get_device') return { devices }
  if (name === 'get_variables') return { scope: 'local', variables: [{ ...metadata, value: 0 }] }
  if (name !== 'get_properties') throw Error('unknown read')
  const p = args.device === 'lamp' ? { ...lamp, value: false } : { ...person, value: 0 }
  return { devices: [{ did: p.did, properties: [{ ...p, source: 'hub' }] }] }
}
function compareAsNeeded(d: Draft): Comparison {
  const v = initialValues(d.scenario)
  const warnings = [
    ...(!v.has(lampKey) ? [{ node: 'lightOn', code: 'missing_preload' }] : []),
    ...(!v.has(motionKey) ? [{ node: 'vacant', code: 'missing_preload' }] : []),
    ...(!v.has('local/flag') ? [{ node: 'bootFlag', code: 'missing_or_invalid_sample' }] : []),
  ]
  const report: Report = {
    complete: !warnings.length,
    windowSufficient: true,
    disabled: false,
    timelineTruncated: false,
    timeline: [],
    actions: [],
    warnings,
  }
  return {
    before: report,
    after: report,
    complete: report.complete,
    changed: false,
    equivalent: null,
    execute: false,
  }
}
function mount(d: Draft) {
  compare.mockImplementation(async (v) => compareAsNeeded(v))
  function Host() {
    const [draft, update] = useState(d)
    return (
      <Preview d={draft} t={t} connection="connected" change={update} replace={update} discuss={() => {}} />
    )
  }
  return render(<Host />)
}
function latest() {
  return initialValues(compare.mock.lastCall![0].scenario)
}
test('coalesces addressed reads across versions, including false and zero; manual takes precedence', async () => {
  const d = hubDraft(draftFrom(graph(), '走廊'), Date.parse('2026-12-31T16:00:01Z'))
  expect(d.scenario).toMatchObject({ date: '2027-01-01', start: '00:00:01' })
  const inputs = inputsFor(d.before, d.after)
  read.mockImplementation(respond)
  const snap = await sampleRule(inputs, deviceIds(d.before, d.after), undefined, read)
  expect(snap.values).toEqual(
    new Map<string, number | boolean>([
      [lampKey, false],
      [motionKey, 0],
      ['local/flag', 0],
    ]),
  )
  expect(read).toHaveBeenCalledTimes(4)
  expect(read).toHaveBeenCalledWith('get_properties', {
    device: 'lamp',
    properties: ['2/1'],
    maxAgeSeconds: 0,
    allowHa: false,
  })
  expect(read).toHaveBeenCalledWith('get_variables', { scope: 'local', response_format: 'json' })
  const changed = withInitial(d.scenario, inputs.get(lampKey)!, true)
  expect(initialValues(sampledScenario(changed, inputs, snap)).get(lampKey)).toBe(true)
  expect(
    initialValues(sampledScenario(withInitial(changed, inputs.get(lampKey)!), inputs, snap)).get(lampKey),
  ).toBe(false)
  expect(d.scenario.initial).toBeUndefined()
})
test('discards stale, mismatched and mistyped readings, with scoped variable fallback', async () => {
  const g = graph()
  const inputs = inputsFor(g, g)
  read.mockImplementation(async (name, args) => {
    if (name === 'get_device') return { devices }
    if (name === 'get_variables') return { scope: 'other', variables: [{ id: 'flag', value: 2 }] }
    if (name === 'get_variable_value') return { id: 'flag', scope: 'local', value: 0 }
    return {
      devices: [
        {
          did: args?.device,
          properties: [
            { ...lamp, did: 'other', value: true },
            { ...lamp, value: false, stale: true },
            { ...lamp, value: 1 },
            { ...person, value: 1, source: 'ha_cache' },
            { ...person, value: 1, error: 'timeout' },
          ],
        },
      ],
    }
  })
  const snap = await sampleRule(inputs, deviceIds(g), undefined, read)
  expect(snap.values).toEqual(new Map([['local/flag', 0]]))
  expect(read).toHaveBeenCalledWith('get_variable_value', { id: 'flag', scope: 'local' })
})
test('timeout bounds the whole read and prevents a late variable response from starting more reads', async () => {
  vi.useFakeTimers()
  const g = graph()
  let finish!: (d: Record<string, unknown>) => void
  read.mockImplementation(async (name, args) =>
    name === 'get_variables'
      ? new Promise<Record<string, unknown>>((resolve) => {
          finish = resolve
        })
      : respond(name, args),
  )
  const result = sampleRule(inputsFor(g, g), deviceIds(g), undefined, read)
  await vi.advanceTimersByTimeAsync(8050)
  expect((await result).values.size).toBe(2)
  finish({})
  await vi.advanceTimersByTimeAsync(50)
  expect(read.mock.calls.map(([name]) => name)).not.toContain('get_variable_value')
})
test('the saved scenario is replayable without automatic reads and cannot opt into sampling', async () => {
  const d = hubDraft(draftFrom(graph(), '测试灯'))
  const imported = draftFrom(JSON.parse(serializeDraft(d)), 'copy')
  expect(isHubRule(imported)).toBe(false)
  read.mockImplementation(respond)
  const ui = mount(imported)
  await screen.findByText('请先补充预演条件')
  expect(read).not.toHaveBeenCalled()
  expect(ui.container.textContent).not.toMatch(/missing_|bootFlag|lightOn|vacant/)
  fireEvent.click(screen.getByRole('button', { name: '读取当前状态' }))
  await waitFor(() => expect(latest().size).toBe(3))
  expect(read).toHaveBeenCalledTimes(4)
})
test('renders human labels, missing fields remain operable, custom settings win on refresh', async () => {
  read.mockImplementation(async (name, args) => {
    if (name === 'get_properties') throw Error('device_offline')
    if (name === 'get_variables') return { scope: 'local', variables: [metadata] }
    if (name === 'get_variable_value') throw Error('missing')
    return respond(name, args)
  })
  const ui = mount(hubDraft(draftFrom(graph(), '走廊')))
  await screen.findByText('请先补充预演条件')
  expect(ui.container.textContent).not.toMatch(/missing_|bootFlag|lightOn|vacant|device_offline/)
  expect(ui.container.querySelectorAll('.starting-row[data-missing="true"]')).toHaveLength(3)
  const select = (label: string, action: string) =>
    fireEvent.click(within(screen.getByRole('group', { name: label })).getByRole('button', { name: action }))
  select('玄关灯', '开')
  select('人体传感器', '无人')
  const flag = await screen.findByLabelText('关灯标记')
  fireEvent.change(flag, { target: { value: '0' } })
  fireEvent.blur(flag)
  await waitFor(() => expect(latest().size).toBe(3))
  expect(latest().get(lampKey)).toBe(true)
  read.mockImplementation(respond)
  const beforeRefresh = compare.mock.calls.length
  fireEvent.click(screen.getByRole('button', { name: '刷新状态' }))
  await waitFor(() => expect(compare.mock.calls.length).toBeGreaterThan(beforeRefresh))
  expect(latest().get(lampKey)).toBe(true)
  fireEvent.click(screen.getByRole('button', { name: '还原玄关灯' }))
  await waitFor(() => expect(latest().get(lampKey)).toBe(false))
  const calls = read.mock.calls.length
  const time = screen.getByLabelText('条件持续')
  fireEvent.change(time, { target: { value: '8' } })
  fireEvent.blur(time)
  await waitFor(() =>
    expect(compare.mock.lastCall![0].after.nodes.find((n) => n.id === 'wait')!.props?.timeout).toBe(8000),
  )
  expect(compare.mock.lastCall![0].before.nodes.find((n) => n.id === 'wait')!.props?.timeout).toBe(5000)
  expect(read).toHaveBeenCalledTimes(calls)
})
test('timer defaults, unsupported steps and disabled rules describe what happens locally', async () => {
  const g: Graph = {
    cfg: { enable: false },
    nodes: [{ id: 'timer', type: 'alarmClock', props: { type: 'periodicAlarm', hour: 7, minute: 30 } }],
  }
  const d = hubDraft(draftFrom(g, '早餐'))
  expect(d.scenario.untilMs).toBe(86400000)
  expect(explanation('unknown_code', t)).not.toContain('unknown_code')
  expect(changeCard(g, 'timer', { minute: 45 }).nodes[0].props?.hour).toBe(7)
  mount(d)
  fireEvent.click(screen.getByRole('button', { name: '仅在预演里启用' }))
  await waitFor(() => expect(compare).toHaveBeenCalled())
  expect(compare.mock.lastCall![0].after.cfg?.enable).toBe(true)
  expect(d.before.cfg?.enable).toBe(false)
  expect(read).not.toHaveBeenCalled()
})
test('a slow first reading retries only the missing input, keeping zero and false', async () => {
  let first = true
  read.mockImplementation(async (name, args) => {
    if (name === 'get_properties' && args?.device === 'lamp' && first) {
      first = false
      throw Error('temporarily busy')
    }
    return respond(name, args)
  })
  const g = graph()
  const result = await sampleRule(inputsFor(g, g), deviceIds(g), undefined, read)
  expect(result.values.get(lampKey)).toBe(false)
  expect(result.values.get(motionKey)).toBe(0)
  expect(read.mock.calls.filter(([n]) => n === 'get_properties').map(([, a]) => a?.device)).toEqual([
    'lamp',
    'presence',
    'lamp',
  ])
})
function shortcutGraph(): Graph {
  return {
    nodes: [1, 2].flatMap((k): Graph['nodes'] => {
      const key = String(k)
      const prop = { did: k === 1 ? 'fan' : 'wall', siid: 2, piid: 4 }
      return [
        {
          id: 'tap' + key,
          type: 'deviceInput',
          props: { did: 'pad', siid: 2, eiid: 3, arguments: [{ piid: 2, operator: 'include', v1: [k] }] },
          outputs: { output: [key + '.input'] },
        },
        {
          id: key,
          type: 'deviceGet',
          props: { ...prop, dtype: 'boolean', operator: '=', v1: false },
          outputs: { output2: ['stop' + key + '.trigger'], output: ['start' + key + '.trigger'] },
        },
        { id: 'start' + key, type: 'deviceOutput', props: { ...prop, value: true } },
        { id: 'stop' + key, type: 'deviceOutput', props: { ...prop, value: false } },
      ]
    }),
  }
}
test('only complete pairs of opposite writes can be described as toggles', () => {
  const g = shortcutGraph()
  const bindings = toggleBindings(g)
  expect(bindings?.map((b) => [b.whenOff.id, b.whenOn.id])).toEqual([
    ['start1', 'stop1'],
    ['start2', 'stop2'],
  ])
  expect(toggleBindings(changeCard(g, 'stop1', { value: true }))).toBeUndefined()
  expect(toggleBindings(changeCard(g, 'stop1', { did: 'different' }))).toBeUndefined()
  expect(
    toggleBindings(changeCard(g, 'tap1', { arguments: [{ piid: 2, operator: 'include', v1: [1, 2] }] })),
  ).toBeUndefined()
  g.nodes[2].outputs = { output: ['2.input'] }
  expect(toggleBindings(g)).toBeUndefined()
})
test('event argument metadata identifies the keys in Chinese, and presses go through the actual rule filters', async () => {
  const events = [
    {
      siid: 2,
      eiid: 3,
      name: 'click',
      desc: 'Switch Sensor For BLE-Click',
      arguments: [
        {
          piid: 2,
          name: 'button-type',
          list: [
            { value: 1, comment: '左键' },
            { value: 2, comment: '右键' },
          ],
        },
      ],
    },
  ]
  const properties = [
    { siid: 2, piid: 4, dtype: 'bool', name: 'ventilation', desc: 'PTC Bath Heater-Ventilation' },
  ]
  read.mockImplementation(async (name, args) => {
    if (name === 'get_device')
      return {
        devices: [
          { did: 'pad', name: '吸顶灯开关', model: 'test.remote.wall', events },
          { did: 'fan', name: '浴霸', properties },
          { did: 'wall', name: '镜前灯' },
        ],
      }
    return { devices: [{ did: args?.device, properties: [{ siid: 2, piid: 4, value: true }] }] }
  })
  const ui = mount(hubDraft(draftFrom(shortcutGraph(), '双键开关')))
  const pad = within(await screen.findByRole('group', { name: '选择要模拟的操作' }))
  const left = await pad.findByRole('button', { name: '单击左键' })
  const right = pad.getByRole('button', { name: '单击右键' })
  expect(ui.container.textContent).not.toMatch(/BLE-Click|Bath Heater|不会操作设备|tap1/)
  expect(ui.container.querySelectorAll('.key-map')).toHaveLength(2)
  expect(ui.container.querySelector('.key-device svg')?.getAttribute('data-kind')).toBe('switch')
  expect(ui.container.querySelector('.key-map b')?.textContent).toBe('浴霸换气')
  for (const [i, button] of [left, right].entries()) {
    fireEvent.click(button)
    await waitFor(() =>
      expect(compare.mock.lastCall?.[0].scenario.events).toEqual([
        { at: 0, did: 'pad', siid: 2, eiid: 3, arguments: [{ piid: 2, value: i + 1 }] },
      ]),
    )
  }
  expect(read.mock.calls.map(([name]) => name)).toEqual(['get_device', 'get_properties', 'get_properties'])
})
