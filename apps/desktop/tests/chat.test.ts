import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { streamChat, type ChatEvent, type ChatMessage, type ChatOptions } from '../src/lib/chat'
import { localAgents } from '../src/lib/agent'
import { example } from '../src/lib/model'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({
  Channel: class {
    onmessage?: (block: number[]) => void
  },
  invoke,
  isTauri: () => true,
}))

const config = { model: 'test', apiKey: 'fixture-key', baseURL: 'https://fixture.invalid/v1' }
const turn: ChatOptions = { locale: 'zh', messages: [], message: '列出设备', config }
const send = async (opts: Partial<ChatOptions> = {}) => {
  const events: ChatEvent[] = []
  for await (const e of streamChat({ ...turn, ...opts })) events.push(e)
  return events
}
const tool = (name: string, args = {}) => ({
  tool_calls: [
    { index: 0, id: 'call_1', type: 'function', function: { name, arguments: JSON.stringify(args) } },
  ],
})
const toolNames = (body: string): string[] =>
  JSON.parse(body)
    .tools.map((item: { function: { name: string } }) => item.function.name)
    .sort()
function interrupted(delta: object, finish_reason: string | null) {
  invoke.mockImplementation(async (command, { channel }) => {
    if (command !== 'model_stream') throw Error('unexpected request')
    const data = 'data: ' + JSON.stringify({ choices: [{ index: 0, delta, finish_reason }] }) + '\n\n'
    channel.onmessage(Array.from(new TextEncoder().encode(data)))
    channel.onmessage([])
  })
}
function mock(...replies: Array<string | ReturnType<typeof tool>>) {
  invoke.mockImplementation(async (command, { channel }) => {
    if (command === 'agent_read') return { devices: [{ did: 'lamp' }] }
    if (command === 'compare_rules')
      return {
        execute: false,
        complete: true,
        changed: true,
        equivalent: false,
        before: { actions: [] },
        after: { actions: [], warnings: [] },
      }
    const reply = replies.shift()
    if (!reply || command !== 'model_stream') throw Error('unexpected request')
    const text = typeof reply === 'string'
    const event = (delta: object, finish_reason: string | null) =>
      'data: ' + JSON.stringify({ choices: [{ index: 0, delta, finish_reason }] }) + '\n\n'
    const sse =
      event(text ? { content: reply } : reply, null) +
      event({}, text ? 'stop' : 'tool_calls') +
      'data: [DONE]\n\n'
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
  const draft = { ...example((zh) => zh), example: false, title: 'private-draft' }
  const messages: ChatMessage[] = [
    { role: 'compressed', seq: 0, timestamp: '', content: 'private-summary' },
    {
      role: 'assistant',
      seq: 1,
      timestamp: '',
      content: 'OK',
      toolCalls: [{ tool: 'get_devices', success: true, args: {}, result: 'private-result' }],
    },
  ]
  mock('你好')
  const events = await send({ messages, draft })
  expect(events).toEqual([
    { type: 'thinking', content: '你好' },
    { type: 'complete', message: '你好', userSeq: 2 },
  ])
  expect(invoke).toHaveBeenCalledTimes(1)
  const payload = invoke.mock.calls[0][1]
  expect(payload.body).not.toMatch(/private-|fixture-key/)
  expect(toolNames(payload.body)).toEqual(['read_skill_file'])
  expect(payload).toMatchObject({ apiKey: config.apiKey, baseUrl: config.baseURL })
})

test('built-in card documentation is available without home access or arbitrary file reads', async () => {
  const filePath = 'references/mijia-complete-reference.md'
  mock(
    tool('read_skill_file', { filePath }),
    tool('read_skill_file', { filePath: '../package.json' }),
    'Done',
  )
  const results = (await send()).filter((e) => e.type === 'tool_result')
  expect(results[0]?.result).toMatchObject({
    success: true,
    filePath,
    content: expect.stringContaining('米家自动化'),
  })
  expect(results[1]?.result).toMatchObject({ success: false, error: 'unknown_reference' })
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['model_stream', 'model_stream', 'model_stream'])
})

test('an opted-in read uses the native allowlist, returns the result and persists a single turn', async () => {
  mock(tool('get_devices'), '完成')
  const onMessages = vi.fn()
  const events = await send({ allowReads: true, onMessages })
  expect(events.map((e) => e.type)).toEqual(['tool_start', 'tool_result', 'thinking', 'complete'])
  expect(invoke.mock.calls[1]).toEqual(['agent_read', { name: 'mijia_get_devices', args: {} }])
  expect(toolNames(invoke.mock.calls[0][1].body)).toEqual([
    'check_layout',
    'compare_snapshot',
    'control_capabilities',
    'get_data_sources',
    'get_device',
    'get_devices',
    'get_graph',
    'get_graphs',
    'get_history',
    'get_log',
    'get_properties',
    'get_rooms',
    'get_variable_config',
    'get_variable_value',
    'get_variables',
    'health_check',
    'query_rules',
    'read_skill_file',
    'snapshot',
    'trace',
    'validate_graph',
    'validate_graph_capabilities',
  ])
  expect(invoke.mock.calls[2][1].body).toContain('lamp')
  expect(onMessages).toHaveBeenCalledTimes(2)
  expect(onMessages.mock.lastCall?.[0]).toMatchObject([
    { role: 'user' },
    { role: 'assistant', content: '完成', toolCalls: [{ tool: 'get_devices', success: true }] },
  ])
})

test('sharing only the attached draft never authorizes gateway access or prior private context', async () => {
  const draft = { ...example((zh) => zh), example: false, title: 'chosen-draft' }
  const messages: ChatMessage[] = [
    { role: 'compressed', seq: 0, timestamp: '', content: 'other-draft' },
    {
      role: 'assistant',
      seq: 1,
      timestamp: '',
      content: 'OK',
      toolCalls: [{ tool: 'get_draft', success: true, args: {}, result: 'other-draft' }],
    },
  ]
  mock(tool('get_draft'), 'Done')
  await send({ allowDraft: true, messages, draft })
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['model_stream', 'model_stream'])
  expect(toolNames(invoke.mock.calls[0][1].body)).toEqual(['get_draft', 'read_skill_file'])
  expect(invoke.mock.calls[1][1].body).toContain('chosen-draft')
  expect(invoke.mock.calls.map(([, req]) => req.body).join('')).not.toContain('other-draft')
})

test('the delay preview runs locally and never mutates the original or calls a gateway', async () => {
  const draft = example((zh) => zh)
  const onDraft = vi.fn()
  mock(tool('preview_delay', { node: 'wait', timeoutMs: 420000 }), '预演完毕')
  const events = await send({ draft, onDraft })
  expect(events.at(-1)).toEqual({ type: 'complete', message: '预演完毕', userSeq: 0 })
  expect(invoke.mock.calls.map(([command]) => command)).toEqual([
    'model_stream',
    'compare_rules',
    'model_stream',
  ])
  expect(onDraft.mock.calls[0][0].after.nodes[1].props.timeout).toBe(420000)
  expect(draft.after.nodes[1].props?.timeout).toBe(300000)
})

test('new automations are marked as local, with a distinct initial snapshot and no real-device reads', async () => {
  const { after: graph, scenario } = example((zh) => zh)
  const onDraft = vi.fn()
  mock(tool('create_draft', { title: 'New hallway', graph, scenario }), 'New preview')
  const events = await send({ onDraft })
  expect(events.at(-1)).toEqual({ type: 'complete', message: 'New preview', userSeq: 0 })
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['model_stream', 'compare_rules', 'model_stream'])
  const [draft] = onDraft.mock.calls[0]
  expect(draft).toMatchObject({
    title: 'New hallway',
    created: true,
    example: false,
    before: graph,
    after: graph,
    scenario,
  })
  expect(draft.before.nodes).not.toBe(draft.after.nodes)
  expect(toolNames(invoke.mock.calls[0][1].body)).toEqual(['create_draft', 'read_skill_file'])
})

test('a revision replaces only candidate nodes and keeps the original snapshot, rule identity and scenario', async () => {
  const draft = example((zh) => zh)
  draft.after.id = 'existing'
  const nodes = structuredClone(draft.after.nodes)
  nodes[2].props!.value = true
  const onDraft = vi.fn()
  mock(tool('revise_draft', { graph: { nodes } }), 'Revised preview')
  await send({ draft, onDraft })
  const [updated] = onDraft.mock.calls[0]
  expect(updated.before).toEqual(draft.before)
  expect(updated.scenario).toEqual(draft.scenario)
  expect(updated.after).toMatchObject({ id: 'existing', nodes })
  expect(updated.created).not.toBe(true)
  expect(updated.example).toBe(false)
  expect(draft.after.nodes[2].props!.value).toBe(false)
})

test('malformed inputs and incomplete comparisons never publish a candidate', async () => {
  const { after: graph, scenario } = example((zh) => zh)
  const onDraft = vi.fn()
  mock(tool('create_draft', { title: 'Invalid', graph, scenario: { ...scenario, start: '25:00' } }), 'Retry')
  await send({ onDraft })
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['model_stream', 'model_stream'])
  mock(tool('create_draft', { title: 'Uncertain', graph, scenario }), 'Retry')
  const reply = invoke.getMockImplementation()!
  invoke.mockImplementation((name, args) =>
    name === 'compare_rules'
      ? { complete: false, execute: false, before: {}, after: { warnings: ['missing_input'] } }
      : reply(name, args),
  )
  const events = await send({ onDraft })
  expect(events.find((e) => e.type === 'tool_result')?.result).toMatchObject({
    success: false,
    error: 'incomplete_simulation',
  })
  expect(onDraft).not.toHaveBeenCalled()
})

test('requested local state is read only after opting in and never enables write or fallback parameters', async () => {
  mock(tool('get_properties', { device: 'lamp', allProperties: true }), 'done')
  await send({ allowReads: true })
  expect(invoke.mock.calls[1]).toEqual([
    'agent_read',
    { name: 'mijia_get_properties', args: { device: 'lamp', allProperties: true } },
  ])
  const names = toolNames(invoke.mock.calls[0][1].body)
  for (const name of [
    'control',
    'climate',
    'device_preferences',
    'calibrate_camera',
    'camera_ptz',
    'camera_presets',
  ]) {
    expect(names).not.toContain(name)
  }
  invoke.mockReset()
  mock(tool('get_properties', { device: 'lamp', allowHa: true }), 'done')
  await send({ allowReads: true })
  expect(invoke.mock.calls.map(([name]) => name)).not.toContain('agent_read')
})

test.each(['update_graph', 'call_gateway_api', 'get_device'])(
  'a disallowed %s request never reaches the gateway',
  async (name) => {
    mock(tool(name, { local: true }), 'Cannot do that')
    await send({ allowReads: true })
    expect(invoke.mock.calls.map(([command]) => command)).not.toContain('agent_read')
  },
)

test('without home access only this turn’s fresh summary reaches the answer request', async () => {
  const messages: ChatMessage[] = Array.from({ length: 7 }, (_, seq) => ({
    seq,
    role: 'user',
    content: 'turn-' + seq,
    timestamp: '',
  }))
  messages.push({ seq: 7, role: 'compressed', content: 'hidden-home-id', timestamp: '', keepFromSeq: 1 })
  mock('earlier summary', 'answer')
  const onMessages = vi.fn()
  await send({ messages, config: { ...config, contextTokens: 1 }, onMessages })
  expect(invoke.mock.calls.map(([, req]) => JSON.parse(req.body).stream)).toEqual([true, true])
  expect(invoke.mock.calls.map(([, req]) => req.body).join('')).not.toContain('hidden-home-id')
  expect(invoke.mock.calls[1][1].body).toContain('earlier summary')
  expect(invoke.mock.calls[1][1].body).not.toContain('turn-0')
  expect(onMessages.mock.lastCall?.[0].at(-2)).toMatchObject({ role: 'compressed', keepFromSeq: 4 })
})

test.each([null, 'length'])(
  'a partial response with finish_reason=%s cannot finish a turn',
  async (reason) => {
    interrupted({ content: 'Partial' }, reason)
    const events = await send()
    expect(events.at(-1)?.type).toBe('error')
    expect(events.some((e) => e.type === 'complete')).toBe(false)
  },
)

test('a complete-looking tool call from an interrupted stream cannot trigger a gateway read', async () => {
  interrupted(tool('get_devices'), null)
  const events = await send({ allowReads: true })
  expect(events.at(-1)?.type).toBe('error')
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['model_stream'])
})

test('abort cancels only this model request and ignores late data', async () => {
  const controller = new AbortController()
  invoke.mockImplementation(async (command) => {
    if (command === 'model_stream') setTimeout(() => controller.abort(), 1)
  })
  const events = await send({ signal: controller.signal })
  expect(events).toEqual([])
  expect(invoke.mock.calls[1]).toEqual(['cancel_stream', { id: invoke.mock.calls[0][1].id }])
})

test.each(['agent_read', 'compare_rules'])(
  'stop leaves a pending %s without waiting or publishing late results',
  async (command) => {
    const controller = new AbortController()
    const onDraft = vi.fn()
    const draft = example((zh) => zh)
    mock(
      command === 'agent_read'
        ? tool('get_devices')
        : tool('preview_delay', { node: 'wait', timeoutMs: 10000 }),
    )
    const reply = invoke.getMockImplementation()!
    let started!: () => void
    const ready = new Promise<void>((resolve) => {
      started = resolve
    })
    let release!: () => void
    const pending = new Promise<void>((resolve) => {
      release = resolve
    })
    invoke.mockImplementation(async (name, args) => {
      if (name === command) {
        started()
        await pending
      }
      return reply(name, args)
    })
    const result = send({ allowReads: true, draft, onDraft, signal: controller.signal })
    await ready
    controller.abort()
    let timer: ReturnType<typeof setTimeout> | undefined
    try {
      const limit = new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(Error('stop waited for the tool')), 500)
      })
      const events = await Promise.race([result, limit])
      expect(events.some((e) => ['complete', 'error', 'tool_result'].includes(e.type))).toBe(false)
    } finally {
      clearTimeout(timer)
      release()
      await result
    }
    expect(onDraft).not.toHaveBeenCalled()
    expect(invoke.mock.calls.map(([name]) => name)).toEqual(['model_stream', command])
  },
)

test('provider rejection is never reported or persisted verbatim', async () => {
  invoke.mockRejectedValue(new Error('Bearer ' + config.apiKey))
  const onMessages = vi.fn()
  const events = await send({ onMessages })
  expect(events.at(-1)?.type).toBe('error')
  expect(JSON.stringify([events, onMessages.mock.calls])).not.toContain(config.apiKey)
})

const local = { agent: 'codex' as const, model: '', apiKey: '', baseURL: '' }
test.each(localAgents)(
  'routes %s through the CLI without carrying API keys or hidden tool history',
  async (agent) => {
    invoke.mockResolvedValue('Hello')
    const events = await send({
      config: { ...config, agent, model: '' },
      messages: [
        { seq: 1, timestamp: '', role: 'user', content: 'earlier question' },
        {
          seq: 2,
          timestamp: '',
          role: 'assistant',
          content: 'earlier reply',
          toolCalls: [{ tool: 'get_graphs', args: {}, result: 'private-result', success: true }],
        },
        { seq: 3, timestamp: '', role: 'compressed', content: 'private-summary' },
      ],
    })
    expect(events.at(-1)).toEqual({ type: 'complete', message: 'Hello', userSeq: 4 })
    expect(invoke).toHaveBeenCalledTimes(1)
    const [[cmd, args]] = invoke.mock.calls
    expect(cmd).toEqual('agent_stream')
    expect(args).toMatchObject({ agent, model: '' })
    expect(args.prompt).toContain('earlier question')
    expect(args.prompt).toContain('earlier reply')
    expect(JSON.stringify(args)).not.toMatch(/private-|fixture-key|fixture.invalid|get_devices/)
  },
)

test('CLI turns use the existing read policy and committed tool history', async () => {
  invoke
    .mockResolvedValueOnce(JSON.stringify({ tool: 'get_devices', args: {} }))
    .mockResolvedValueOnce({ devices: [{ did: 'fixture-lamp' }] })
    .mockResolvedValueOnce('One lamp')
  const onMessages = vi.fn()
  const events = await send({ config: local, allowReads: true, onMessages })
  expect(events.map((e) => e.type)).toEqual(['tool_start', 'tool_result', 'thinking', 'complete'])
  expect(invoke.mock.calls[1]).toEqual(['agent_read', { name: 'mijia_get_devices', args: {} }])
  expect(invoke.mock.calls[2][1].prompt).toContain('fixture-lamp')
  expect(onMessages.mock.lastCall?.[0].at(-1)).toMatchObject({
    content: 'One lamp',
    toolCalls: [{ tool: 'get_devices', success: true }],
  })
})

test('a CLI-selected edit must pass the offline rehearsal before it can be attached', async () => {
  const draft = example((zh) => zh)
  const onDraft = vi.fn()
  invoke
    .mockResolvedValueOnce(
      JSON.stringify({ tool: 'preview_delay', args: { node: 'wait', timeoutMs: 12000 } }),
    )
    .mockResolvedValueOnce({
      execute: false,
      complete: true,
      before: { actions: [] },
      after: { actions: [] },
    })
    .mockResolvedValueOnce('Rehearsed')
  const events = await send({ config: local, draft, onDraft })
  expect(events.at(-1)).toMatchObject({ type: 'complete', message: 'Rehearsed' })
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['agent_stream', 'compare_rules', 'agent_stream'])
  expect(onDraft.mock.lastCall?.[0].after.nodes[1].props.timeout).toEqual(12000)
  expect(draft.after.nodes[1].props?.timeout).toEqual(300000)
})

test.each([
  '{"tool":"get_devices","args":{}}',
  '{"tool":"mijia_delete_graph","args":{}}',
  '{"tool":"read_skill_file","args":[]}',
  '{"tool":"__proto__","args":{}}',
  '{"tool":"read_skill_file"',
])('refuses a malformed or unavailable CLI tool packet %s', async (packet) => {
  invoke.mockResolvedValue(packet)
  const events = await send({ config: local })
  expect(events.at(-1)?.type).toEqual('error')
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['agent_stream'])
})

test('cancelling a CLI request calls the scoped native cancellation and ignores any later result', async () => {
  const controller = new AbortController()
  invoke.mockImplementationOnce(() => new Promise(() => {})).mockResolvedValue(undefined)
  const result = send({ config: local, signal: controller.signal })
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledOnce())
  controller.abort()
  expect(await result).toEqual([])
  expect(invoke.mock.calls[1]).toEqual(['cancel_stream', { id: invoke.mock.calls[0][1].id }])
})

test('a local CLI error neither exposes stderr nor silently falls back to the key provider', async () => {
  invoke.mockRejectedValue(Error('private failure'))
  const events = await send({ config: local })
  expect(events.at(-1)).toMatchObject({ type: 'error', error: expect.stringContaining('本机助手') })
  expect(JSON.stringify(events)).not.toContain('private')
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['agent_stream'])
})

test('local options reach the CLI and API defaults remain unset', async () => {
  invoke.mockResolvedValueOnce('ok')
  await send({ config: { ...config, agent: 'opencode', model: 'demo/test', options: { effort: 'max' } } })
  expect(invoke.mock.calls[0][1]).toMatchObject({
    agent: 'opencode',
    model: 'demo/test',
    options: { effort: 'max' },
  })
  mock('ok', 'test')
  await send()
  const body = JSON.parse(invoke.mock.calls[1][1].body)
  for (const key of ['temperature', 'max_tokens', 'top_p', 'reasoning_effort'])
    expect(body).not.toHaveProperty(key)
  await send({ config: { ...config, temperature: 0, topP: 0.5, maxTokens: 512, reasoningEffort: 'low' } })
  expect(JSON.parse(invoke.mock.calls[2][1].body)).toMatchObject({
    temperature: 0,
    top_p: 0.5,
    max_tokens: 512,
    reasoning_effort: 'low',
  })
})
test('custom API reports header rate and last real usage across fragmented SSE', async () => {
  const onRateLimit = vi.fn()
  const onUsage = vi.fn()
  const rate = { name: 'tokens', remaining: 42.5, at: 1700000000000 }
  invoke.mockImplementation(async (command, { channel }) => {
    expect(command).toEqual('model_stream')
    channel.onmessage(rate)
    const events = [
      { choices: [{ index: 0, delta: { content: '你好' }, finish_reason: null }] },
      { choices: [{ index: 0, delta: {}, finish_reason: 'stop' }] },
      { usage: { prompt_tokens: 101, completion_tokens: 9 }, choices: [] },
    ]
    const input =
      events.map((v) => 'data: ' + JSON.stringify(v) + '\r\n\r\n').join('') + 'data: [DONE]\r\n\r\n'
    for (const b of new TextEncoder().encode(input)) channel.onmessage([b])
    channel.onmessage([])
  })
  const events = await send({ onUsage, onRateLimit })
  expect(events.at(-1)).toMatchObject({ message: '你好' })
  expect(onUsage).toHaveBeenCalledWith(110)
  expect(onRateLimit).toHaveBeenCalledWith(rate)
})
