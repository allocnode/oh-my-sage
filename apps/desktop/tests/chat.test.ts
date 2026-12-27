import {afterEach, beforeEach, expect, test, vi} from 'vitest'
import {streamChat, type ChatEvent, type ChatMessage, type ChatOptions} from '../src/lib/chat'
import {example} from '../src/lib/model'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({
  Channel: class { onmessage?: (block: number[]) => void },
  invoke,
  isTauri: () => true,
}))

const config = {model: 'test', apiKey: 'fixture-key', baseURL: 'https://fixture.invalid/v1'}
const turn: ChatOptions = {locale: 'zh', messages: [], message: '列出设备', config}
const send = async (opts: Partial<ChatOptions> = {}) => {
  const events: ChatEvent[] = []
  for await (const e of streamChat({...turn, ...opts})) events.push(e)
  return events
}
const tool = (name: string, args = {}) => ({
  tool_calls: [{index: 0, id: 'call_1', type: 'function', function: {name, arguments: JSON.stringify(args)}}],
})
function mock(...replies: Array<string | ReturnType<typeof tool>>) {
  invoke.mockImplementation(async (command, {channel}) => {
    if (command === 'agent_read') return {devices: [{did: 'lamp'}]}
    if (command === 'compare_rules') return {execute: false, complete: true, changed: true, equivalent: false,
      before: {actions: []}, after: {actions: [], warnings: []}}
    const reply = replies.shift()
    if (!reply || command !== 'model_stream') throw Error('unexpected request')
    const text = typeof reply === 'string'
    const event = (delta: object, finish_reason: string | null) =>
      'data: ' + JSON.stringify({choices: [{index: 0, delta, finish_reason}]}) + '\n\n'
    const sse = event(text ? {content: reply} : reply, null)
      + event({}, text ? 'stop' : 'tool_calls') + 'data: [DONE]\n\n'
    // The IPC promise can resolve before the final channel frame.
    setTimeout(() => {
      const bytes = new TextEncoder().encode(sse)
      for (let i = 0; i < bytes.length; i += 3) channel.onmessage(Array.from(bytes.slice(i, i + 3)))
      channel.onmessage([])
    }, 1)
  })
}
beforeEach(() => {
  invoke.mockReset()
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(Error('unexpected network')))
})
afterEach(() => {
  expect(fetch).not.toHaveBeenCalled()
  vi.unstubAllGlobals()
})

test('the default chat sends no private draft, previous tool payload or key to the model', async () => {
  const draft = {...example(zh => zh), example: false, title: 'private-draft'}
  const messages: ChatMessage[] = [{role: 'assistant', seq: 0, timestamp: '', content: 'OK',
    toolCalls: [{tool: 'get_devices', success: true, args: {}, result: 'private-result'}]}]
  mock('你好')
  const events = await send({messages, draft})
  expect(events).toEqual([{type: 'thinking', content: '你好'}, {type: 'complete', message: '你好'}])
  expect(invoke).toHaveBeenCalledTimes(1)
  const payload = invoke.mock.calls[0][1]
  expect(payload.body).not.toMatch(/private-|fixture-key/)
  expect(JSON.parse(payload.body).tools).toBeUndefined()
  expect(payload).toMatchObject({apiKey: config.apiKey, baseUrl: config.baseURL})
})

test('an opted-in read uses the native allowlist, returns the result and persists a single turn', async () => {
  mock(tool('get_devices'), '完成')
  const onMessages = vi.fn()
  const events = await send({allowReads: true, onMessages})
  expect(events.map(e => e.type)).toEqual(['tool_start', 'tool_result', 'thinking', 'complete'])
  expect(invoke.mock.calls[1]).toEqual(['agent_read', {name: 'mijia_get_devices', args: {}}])
  const request = JSON.parse(invoke.mock.calls[0][1].body)
  expect(request.tools.map((item: {function: {name: string}}) => item.function.name).sort()).toEqual([
    'check_layout', 'get_device', 'get_devices', 'get_graph', 'get_graphs', 'get_log',
    'get_variable_config', 'get_variable_value', 'get_variables', 'query_rules', 'validate_graph',
    'validate_graph_capabilities',
  ])
  expect(invoke.mock.calls[2][1].body).toContain('lamp')
  expect(onMessages).toHaveBeenCalledTimes(2)
  expect(onMessages.mock.lastCall?.[0]).toMatchObject([{role: 'user'}, {role: 'assistant', content: '完成',
    toolCalls: [{tool: 'get_devices', success: true}]}])
})

test('the delay preview runs locally and never mutates the original or calls a gateway', async () => {
  const draft = example(zh => zh)
  const onDraft = vi.fn()
  mock(tool('preview_delay', {node: 'wait', timeoutMs: 420000}), '预演完毕')
  const events = await send({draft, onDraft})
  expect(events.at(-1)).toEqual({type: 'complete', message: '预演完毕'})
  expect(invoke.mock.calls.map(([command]) => command)).toEqual(['model_stream', 'compare_rules', 'model_stream'])
  expect(onDraft.mock.calls[0][0].after.nodes[1].props.timeout).toBe(420000)
  expect(draft.after.nodes[1].props?.timeout).toBe(300000)
})

test('new automations are marked as local, with a distinct initial snapshot and no real-device reads', async () => {
  const {after: graph, scenario} = example(zh => zh)
  const onDraft = vi.fn()
  mock(tool('create_draft', {title: 'New hallway', graph, scenario}), 'New preview')
  const events = await send({onDraft})
  expect(events.at(-1)).toEqual({type: 'complete', message: 'New preview'})
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['model_stream', 'compare_rules', 'model_stream'])
  const [draft] = onDraft.mock.calls[0]
  expect(draft).toMatchObject({title: 'New hallway', created: true, example: false, before: graph, after: graph, scenario})
  expect(draft.before.nodes).not.toBe(draft.after.nodes)
  const names = JSON.parse(invoke.mock.calls[0][1].body).tools.map((item: {function: {name: string}}) => item.function.name)
  expect(names).toEqual(['create_draft'])
})

test('a revision replaces only candidate nodes and keeps the original snapshot, rule identity and scenario', async () => {
  const draft = example(zh => zh)
  draft.after.id = 'existing'
  const nodes = structuredClone(draft.after.nodes)
  nodes[2].props!.value = true
  const onDraft = vi.fn()
  mock(tool('revise_draft', {graph: {nodes}}), 'Revised preview')
  await send({draft, onDraft})
  const [updated] = onDraft.mock.calls[0]
  expect(updated.before).toEqual(draft.before)
  expect(updated.scenario).toEqual(draft.scenario)
  expect(updated.after).toMatchObject({id: 'existing', nodes})
  expect(updated.created).not.toBe(true)
  expect(updated.example).toBe(false)
  expect(draft.after.nodes[2].props!.value).toBe(false)
})

test('malformed inputs and incomplete comparisons never publish a candidate', async () => {
  const {after: graph, scenario} = example(zh => zh)
  const onDraft = vi.fn()
  mock(tool('create_draft', {title: 'Invalid', graph, scenario: {...scenario, start: '25:00'}}), 'Retry')
  await send({onDraft})
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['model_stream', 'model_stream'])
  mock(tool('create_draft', {title: 'Uncertain', graph, scenario}), 'Retry')
  const reply = invoke.getMockImplementation()!
  invoke.mockImplementation((name, args) => name === 'compare_rules'
    ? {complete: false, execute: false, before: {}, after: {warnings: ['missing_input']}}
    : reply(name, args))
  const events = await send({onDraft})
  expect(events.find(e => e.type === 'tool_result')?.result).toMatchObject({success: false, error: 'incomplete_simulation'})
  expect(onDraft).not.toHaveBeenCalled()
})

test.each(['update_graph', 'call_gateway_api', 'get_device'])('a disallowed %s request never reaches the gateway', async name => {
  mock(tool(name, {local: true}), 'Cannot do that')
  await send({allowReads: true})
  expect(invoke.mock.calls.map(([command]) => command)).not.toContain('agent_read')
})

test('summary and answer both stream, and later turns can reuse the summary', async () => {
  const messages: ChatMessage[] = Array.from({length: 7}, (_, seq) => ({
    seq, role: 'user', content: 'turn-' + seq, timestamp: '',
  }))
  mock('earlier summary', 'answer')
  const onMessages = vi.fn()
  await send({messages, config: {...config, contextTokens: 1}, onMessages})
  expect(invoke.mock.calls.map(([, req]) => JSON.parse(req.body).stream)).toEqual([true, true])
  expect(invoke.mock.calls[1][1].body).toContain('earlier summary')
  expect(invoke.mock.calls[1][1].body).not.toContain('turn-0')
  expect(onMessages.mock.lastCall?.[0].at(-2)).toMatchObject({role: 'compressed', keepFromSeq: 4})
})

test('abort cancels only this model request and ignores late data', async () => {
  const controller = new AbortController()
  invoke.mockImplementation(async command => {
    if (command === 'model_stream') setTimeout(() => controller.abort(), 1)
  })
  const events = await send({signal: controller.signal})
  expect(events).toEqual([])
  expect(invoke.mock.calls[1]).toEqual(['cancel_stream', {id: invoke.mock.calls[0][1].id}])
})

test('provider rejection is never reported or persisted verbatim', async () => {
  invoke.mockRejectedValue(new Error('Bearer ' + config.apiKey))
  const onMessages = vi.fn()
  const events = await send({onMessages})
  expect(events.at(-1)?.type).toBe('error')
  expect(JSON.stringify([events, onMessages.mock.calls])).not.toContain(config.apiKey)
})
