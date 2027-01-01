import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import { expect, test } from 'vitest'

// Run the exact browser adapter with a fake parent. No editor download, account,
// filesystem other than source, or live Tauri IPC is used in this suite.
type Data = Record<string, unknown>
type Call = (method: string, params?: Data) => Promise<unknown>
type Restore = (parse: () => Promise<void>) => Promise<void>
const id = '1234567890123'
const cfg = {
  id,
  enable: true,
  uiType: 'test',
  userData: { name: 'Morning', tags: ['Hall'], lastUpdateTime: 15 },
}
const graph = {
  id,
  cfg,
  nodes: [
    {
      id: 'a',
      type: 'delay',
      cfg: { pos: { x: 2, y: 33 } },
      props: { seconds: 60 },
    },
  ],
}
const revision = { baseHash: 'a'.repeat(16), baseLayoutHash: 'b'.repeat(16) }
const source = readFileSync(new URL('../src-tauri/src/studio/surface.js', import.meta.url), 'utf8')
async function setup(overrides: Data = {}, measure?: (nodes: typeof graph.nodes) => void) {
  const events: Record<string, (event: Data) => void> = {}
  const parent = {}
  const classes = new Set<string>()
  let percent = 0
  let changed: () => void = () => {}
  class ImageNode {
    constructor(public src: string) {}
  }
  const scope = {
    parent,
    location: {
      hash: '#setting-mode=2',
      href: 'http://sage-geek.localhost/index.html',
    },
    HTMLImageElement: ImageNode,
    requestAnimationFrame: (apply: () => void) => apply(),
    cancelAnimationFrame: () => {},
    URL,
    URLSearchParams,
    structuredClone,
    setTimeout,
    clearTimeout,
    MutationObserver: class {
      constructor(change: () => void) {
        changed = change
      }
      observe() {}
    },
    document: {
      documentElement: {
        classList: {
          toggle: (name: string, on: boolean) => (on ? classes.add(name) : classes.delete(name)),
        },
      },
      querySelector: (select: string) =>
        select.startsWith('.graph-toolbar') && percent ? { textContent: percent + '%' } : null,
    },
    window: {
      addEventListener: (name: string, fn: (event: Data) => void) => (events[name] = fn),
      removeEventListener: (name: string) => delete events[name],
      mountSageEditor: undefined as unknown as (arg: Data) => Promise<void>,
      sageDeviceType: undefined as unknown as (source: object, row: Data) => Data,
      sageDetailFailed: undefined as unknown as (row: Data) => Data,
      sageDeviceImages: undefined as unknown as (
        library: object,
        react: object,
      ) => { Z: (props: Data) => Data },
      sageViewport: undefined as unknown as (
        raw: { x: number; y: number; scale: number },
        size: { width: number; height: number },
        nodes: unknown[],
      ) => { x: number; y: number; scale: number },
    },
  }
  runInNewContext(source, scope)
  const calls: { method: string; params: Data }[] = []
  const notices: Data[] = []
  const results: Data = {
    getGraphList: [cfg],
    getGraph: { ...graph, revision },
    getVarList: {},
    getDevList: { devList: {} },
    changeGraphConfig: revision,
    setGraph: revision,
    ...overrides,
  }
  const port = {
    onmessage: undefined as unknown as (e: { data: Data }) => void,
    postMessage: (msg: Data) => {
      if (msg.kind !== 'request') {
        notices.push(msg)
        return
      }
      const method = String(msg.method)
      calls.push({ method, params: msg.params as Data })
      const value = results[method] ?? {}
      port.onmessage({
        data:
          value instanceof Error
            ? { id: msg.id, error: value.message }
            : { id: msg.id, value: structuredClone(value) },
      })
    },
  }
  const event = { data: 'sage:editor', ports: [port] }
  events.message({ ...event, source: {} })
  expect(port.onmessage).toBeUndefined()
  events.message({ ...event, source: parent })
  let call!: Call, restore!: Restore, exportRead!: Call
  const current = structuredClone(graph)
  await scope.window.mountSageEditor({
    measure,
    start: ({ callAPI }: { callAPI: Call }, load: Restore, read: Call) => {
      exportRead = read
      call = callAPI
      restore = load
    },
    current: () => current,
  })
  expect(notices.at(-1)).toEqual({ kind: 'mounted' })
  const preview = () => {
    port.onmessage({ data: { kind: 'preview' } })
    return notices.at(-1)
  }
  return {
    calls,
    notices,
    events,
    call,
    restore,
    preview,
    current,
    results,
    exportRead,
    viewport: scope.window.sageViewport,
    deviceType: scope.window.sageDeviceType,
    detailFailed: scope.window.sageDetailFailed,
    image: scope.window.sageDeviceImages(
      { Z: 'picture' },
      { createElement: (_: string, props: Data) => props },
    ).Z,
    classes,
    resize(value: number) {
      percent = value
      changed()
    },
    failImage(src: string) {
      const target = new ImageNode(src)
      let stopped = false
      events.error({
        target,
        stopImmediatePropagation: () => (stopped = true),
      })
      expect(stopped).toBe(target.src !== src)
      return target.src
    },
  }
}
test('keeps the saved drawing for rehearsal and forwards exact card geometry plus both revisions', async () => {
  const { call, calls, preview, current } = await setup()
  await call('getGraph', { id })
  current.nodes[0].props.seconds = 40
  current.nodes[0].cfg.pos.x = -16
  expect(preview()).toEqual({ kind: 'graph', original: graph, value: current })
  await call('setGraph', current)
  expect(calls.at(-1)).toEqual({
    method: 'setGraph',
    params: { ...current, base: revision },
  })
  expect(preview()).toEqual({
    kind: 'graph',
    original: current,
    value: current,
  })
})
test('local backup reads the original geometry without replacing the revision of an open draft', async () => {
  const { call, calls, exportRead, results } = await setup({}, (nodes) =>
    Object.assign(nodes[0].cfg.pos, { width: 280, height: 124 }),
  )
  const shown = await call('getGraph', { id })
  expect(shown).toMatchObject({
    nodes: [{ cfg: { pos: { width: 280, height: 124 } } }],
  })
  const changed = { ...revision, baseHash: 'c'.repeat(16) }
  results.getGraph = { ...graph, revision: changed }
  expect(await exportRead('getGraph', { id })).toEqual({
    ...graph,
    revision: changed,
  })
  await call('setGraph', graph)
  expect(calls.at(-1)?.params.base).toEqual(revision)
})
test('list edits refuse stale metadata and a failed request never becomes a new rule', async () => {
  const { call, calls, notices } = await setup({
    getGraphList: [{ id, userData: { lastUpdateTime: 10 } }],
  })
  await call('getGraphList')
  await expect(call('changeGraphConfig', cfg)).rejects.toThrow()
  await expect(call('setGraph', graph)).rejects.toThrow()
  expect(notices.at(-1)).toEqual({ kind: 'conflict' })
  expect(calls.map((x) => x.method)).toEqual(['getGraphList', 'getGraph', 'getGraph'])
})
test('keeps local variables with a new drawing, retries retain them, removal requests only one scope cleanup', async () => {
  const { call, calls, results } = await setup({
    getGraphList: [],
    setGraph: new Error('write_unknown'),
  })
  const scope = 'R' + id
  const v = {
    scope,
    id: 'timer',
    type: 'number',
    value: 12,
    userData: { name: 'Time' },
  }
  await call('createVar', v)
  await call('setVarValue', { scope, id: v.id, value: 13 })
  expect(await call('getVarValue', { scope, id: v.id })).toEqual({ value: 13 })
  expect(calls).toHaveLength(0)
  await expect(call('setGraph', graph)).rejects.toThrow('write_unknown')
  expect(calls).toHaveLength(1)
  results.setGraph = revision
  await call('setGraph', graph)
  expect(calls[1].params.variables).toEqual([{ scope, id: 'timer', type: 'number', value: 13, name: 'Time' }])
  expect(calls[1].params.base).toBeUndefined()
  await Promise.all([call('deleteGraph', { id }), call('deleteVar', { scope, all: true })])
  expect(calls.map((x) => x.method)).toEqual(['setGraph', 'setGraph', 'deleteGraph'])
})
test('catalog readers can label existing cards and variables without enabling new device actions', async () => {
  const { call } = await setup({
    getDevList: {
      catalogOnly: true,
      legacyEditor: true,
      devList: { switch: { name: 'Light', specV2Access: false } },
    },
  })
  const result = await call('getDevList')
  expect(result).toMatchObject({
    devList: {
      switch: { name: 'Light', specV2Access: false, sageCatalog: true },
    },
  })
  await call('getGraphList')
  expect(await call('getVarScopeList')).toEqual({
    scopes: ['global', 'R' + id],
  })
})
test('legacy copy keeps one tab while saving, reading variables and replaying with its assigned ID', async () => {
  const real = '4444444444444'
  const { call, calls, preview, results, notices, exportRead } = await setup({
    getDevList: { devList: {}, legacyEditor: true },
    setGraph: { ...revision, graphId: real },
    getGraphList: [{ ...cfg, id: real }],
    getVarScopeList: ['global', 'R' + real],
    getVarList: [{ id: 'v', scope: 'R' + real }],
  })
  await call('getDevList')
  const draft = {
    ...graph,
    nodes: [
      {
        ...graph.nodes[0],
        props: {
          data: [{ scope: 'R' + id }, { scope: 'global' }],
          label: 'R' + id,
        },
      },
    ],
  }
  await call('createVar', {
    id: 'v',
    scope: 'R' + id,
    type: 'number',
    value: 2,
  })
  await call('setGraph', draft)
  expect(calls.at(-1)?.params).toMatchObject({
    id,
    create: true,
    cfg: { id, userData: { tags: [] } },
    variables: [{ id: 'v', scope: 'R' + id }],
  })
  expect(notices.at(-1)).toEqual({ kind: 'update', action: 'copy-tags' })
  expect(preview()).toMatchObject({
    value: { id: real },
    original: { id: real },
  })
  expect(await call('getGraphList')).toMatchObject([{ id }])
  expect(await exportRead('getGraphList')).toMatchObject([{ id: real }])
  expect(await call('getVarScopeList')).toEqual({
    scopes: ['global', 'R' + id],
  })
  expect(await call('getVarList', { scope: 'R' + id })).toEqual({
    v: { id: 'v', scope: 'R' + id },
  })
  expect(calls.at(-1)?.params.scope).toBe('R' + real)
  results.setGraph = revision
  await call('setGraph', draft)
  const submitted = calls.at(-1)?.params
  expect(submitted?.create).toBeUndefined()
  expect(submitted).toMatchObject({
    id: real,
    base: revision,
    cfg: { id: real },
    nodes: [
      {
        props: {
          data: [{ scope: 'R' + real }, { scope: 'global' }],
          label: 'R' + id,
        },
      },
    ],
  })
  results.getGraph = { ...submitted, revision }
  expect(await call('getGraph', { id })).toMatchObject({
    id,
    cfg: { id },
    nodes: draft.nodes,
  })
  expect(calls.at(-1)?.params.id).toBe(real)
  await call('deleteGraph', { id })
  expect(calls.at(-1)?.params).toEqual({ id: real, base: revision })
})
test('a legacy creation with an uncertain receipt cannot create a second copy', async () => {
  const { call, calls } = await setup({
    getDevList: { devList: {}, legacyEditor: true },
    setGraph: new Error('write_unknown'),
  })
  await call('getDevList')
  await expect(call('setGraph', graph)).rejects.toThrow('write_unknown')
  await expect(call('setGraph', graph)).rejects.toThrow()
  expect(calls.filter((c) => c.method === 'setGraph')).toHaveLength(1)
})
test('a legacy creation with failed readback needs a fresh revision before further edits', async () => {
  const real = '4444444444444'
  const { call, calls, results } = await setup({
    getDevList: { devList: {}, legacyEditor: true },
    setGraph: { graphId: real, refreshRequired: true },
    getGraph: { ...graph, id: real, cfg: { ...cfg, id: real }, revision },
  })
  await call('getDevList')
  await call('setGraph', graph)
  await expect(call('setGraph', graph)).rejects.toThrow()
  results.setGraph = revision
  await call('getGraph', { id })
  await call('setGraph', graph)
  expect(calls.at(-1)?.params).toMatchObject({ id: real, base: revision })
  expect(calls.filter((c) => c.params.create)).toHaveLength(1)
})
test('the expression help anchor opens through the desktop help command', async () => {
  const { events, calls } = await setup()
  let prevented = false
  const href = 'https://web.vip.miui.com/page/info/mio/mio/detail?postId=44320897'
  events.click({
    target: { closest: () => ({ href }) },
    preventDefault: () => {
      prevented = true
    },
  })
  await Promise.resolve()
  expect(prevented).toBe(true)
  expect(calls.at(-1)).toEqual({ method: 'help', params: { link: href } })
})
test('a missing revision cannot turn an existing rule into a create request', async () => {
  const { call, calls } = await setup({ getGraph: graph })
  await call('getGraphList')
  await expect(call('setGraph', graph)).rejects.toThrow()
  expect(calls.map((v) => v.method)).toEqual(['getGraphList', 'getGraph'])
})
test('a failed restore leaves old rules in place and older servers never start deleting', async () => {
  const { call, calls, restore, results } = await setup({
    setGraph: new Error('invalid'),
  })
  const replace = () =>
    restore(async () => {
      await call('getGraphList')
      await call('deleteGraph', { id })
      await call('deleteVar', { scope: 'global', all: true })
      await call('setGraph', {
        ...graph,
        id: '9999999999999',
        cfg: { ...cfg, id: '9999999999999' },
      })
    })
  await expect(replace()).rejects.toThrow('invalid')
  expect(calls.some((v) => v.method.startsWith('delete'))).toBe(false)
  results.getDevList = { devList: {}, legacyEditor: true }
  await call('getDevList')
  const n = calls.length
  await expect(replace()).rejects.toThrow()
  expect(calls).toHaveLength(n)
})
test('restoring a retained rule updates it in place and removes only stale variables at the end', async () => {
  const { call, calls, restore } = await setup({
    getVarList: {
      old: { type: 'number' },
      keep: { type: 'string', value: 'before' },
    },
  })
  await restore(async () => {
    await call('getGraphList')
    await call('deleteGraph', { id })
    await call('deleteVar', { scope: 'global', all: true })
    await call('createVar', {
      scope: 'global',
      id: 'keep',
      type: 'string',
      value: 'after',
    })
    await call('setGraph', graph)
  })
  expect(calls.slice(-3)).toEqual([
    {
      method: 'setVarValue',
      params: { scope: 'global', id: 'keep', value: 'after' },
    },
    { method: 'setGraph', params: { ...graph, base: revision } },
    { method: 'deleteVar', params: { scope: 'global', id: 'old' } },
  ])
})

test('only canvas transitions notify the shell and reduced views enlarge card text', async () => {
  const { resize, classes, notices } = await setup()
  resize(100)
  resize(70)
  resize(60)
  expect(classes.has('sage-overview')).toBe(true)
  resize(80)
  expect(classes.has('sage-overview')).toBe(false)
  resize(0)
  expect(notices.filter((v) => v.kind === 'canvas')).toEqual([
    { kind: 'canvas', open: true, graph: '1234567890123' },
    { kind: 'canvas', open: false },
  ])
})

test('auto-fit only changes the displayed view until the user pans', async () => {
  const { viewport } = await setup()
  const raw = { x: 0, y: 0, scale: 1 }
  const nodes = [
    {
      type: 'deviceInput',
      cfg: { pos: { x: 300, y: 500, width: 360, height: 185 } },
    },
    {
      type: 'deviceOutput',
      cfg: { pos: { x: 1440, y: 620, width: 360, height: 170 } },
    },
  ]
  const start = JSON.stringify(nodes)
  const big = viewport(raw, { width: 1410, height: 900 }, nodes)
  expect(big.scale).toBeLessThan(1)
  expect(300 * big.scale + big.x).toBeGreaterThanOrEqual(0)
  expect(1800 * big.scale + big.x).toBeLessThanOrEqual(1410)
  const small = viewport(raw, { width: 330, height: 510 }, nodes)
  expect(300 * small.scale + small.x).toBeGreaterThanOrEqual(0)
  expect(660 * small.scale + small.x).toBeLessThanOrEqual(330)
  expect(raw).toEqual({ x: 0, y: 0, scale: 1 })
  expect(JSON.stringify(nodes)).toBe(start)
  small.x += 5
  expect(raw.scale).toEqual(small.scale)
  expect(viewport(raw, { width: 1400, height: 800 }, nodes)).toBe(raw)
  const manual = { x: 17, y: -33, scale: 0.9 }
  expect(viewport(manual, { width: 400, height: 300 }, nodes)).toBe(manual)
})

test('a failed hub picture tries the product library and then the matching illustration', async () => {
  const icon = './product/' + 'c'.repeat(64)
  const model = 'maker.camera.test'
  const placeholder = 'data:image/svg+xml,x'
  const { call, image, failImage } = await setup({
    getDevList: { devList: { test: { icon, model, placeholder } } },
  })
  await call('getDevList')
  const root = 'http://sage-geek.localhost/'
  const next = failImage(new URL(icon, root).href)
  expect(next).toEqual(root + 'catalog/' + model)
  expect(image({ src: icon, fallback: 'transparent' }).fallback).toBe(next)
  expect(image({ src: next, fallback: 'transparent' }).fallback).toBe(placeholder)
  expect(image({ src: './other', fallback: 'normal' }).fallback).toBe('normal')
  expect(failImage(next)).toBe(placeholder)
  expect(failImage(placeholder)).toBe(placeholder)
})

test('the editor can list a device before the V2 card schema is available', async () => {
  const { call, deviceType } = await setup({
    getDevList: {
      devList: {
        one: {
          urn: 'urn:aiot-spec-v3:com.mi.iot:device:combo:1.0.1',
          specV3Access: true,
          sageCategory: '环境电器',
        },
        two: { urn: 'urn:miot-spec-v2:device:future-device:0123:maker:7' },
        three: { urn: 'urn:miot-spec-v2:device:lamp:123:some:8' },
        four: { name: 'Box' },
      },
    },
  })
  const { devList } = (await call('getDevList')) as {
    devList: Record<string, Data>
  }
  const dictionary = {
    getDeviceType: (urn: string) => {
      const key = urn.split(':')[3]
      return {
        deviceType: key,
        deviceTypeDescription: key === 'lamp' ? '台灯' : key,
      }
    },
  }
  expect(devList.one.sageDetailNotice).toContain('新版协议')
  expect(devList.four.sageDetailNotice).toContain('功能清单')
  expect(devList.one.specV2Access).toBe(false)
  expect(devList.four).toMatchObject({
    online: false,
    pushAvailable: false,
    roomName: '',
    roomId: '',
    urn: '',
  })
  expect(deviceType(dictionary, devList.one).deviceTypeDescription).toBe('环境电器')
  expect(deviceType(dictionary, devList.two).deviceTypeDescription).not.toContain('future-device')
  expect(deviceType(dictionary, devList.three).deviceTypeDescription).toBe('台灯')
  expect(devList.three.sageDetailNotice).toBeUndefined()
})

test('failure to load a new device offers retry and does not invent an empty action list', async () => {
  const { detailFailed } = await setup()
  const cached = { action: [{ description: 'Turn on' }] }
  expect(detailFailed(cached)).toBe(cached)
  const first = detailFailed({ sageNotice: 'loading' })
  expect(first.sageRetry).toBe(true)
  expect(first.sageNotice).toContain('没读到')
  expect(first.action).toBeUndefined()
  expect(detailFailed(first)).toEqual(first)
})

test('device insertion waits for the spec and rejects a late response on a different canvas', async () => {
  const urn = 'urn:miot-spec-v2:device:light:0000A001:demo-lamp:1'
  const urnMap: Record<string, Data> = {}
  const graphTool = { id: 'one' }
  const added: Data[] = []
  let insert!: (arg: Data) => Promise<boolean>
  let release!: () => void
  const gateway = {
    data: { devList: [{ urn, did: 'lamp' }], urnMap },
    getDeviceDetail: () =>
      new Promise<void>((resolve) => {
        release = () => {
          urnMap[urn] = { action: [] }
          resolve()
        }
      }),
  }
  const Jd = {
    graphTool,
    gateway,
    settings: {},
    data: [],
    appendInstance: (arg: Data) => {
      added.push(arg)
      return { id: 'new' }
    },
  }
  runInNewContext(readFileSync(new URL('../src-tauri/src/studio/mount.js', import.meta.url), 'utf8'), {
    window: {
      sageGraphId: (id: string) => id,
      mountSageEditor: (api: { insert: typeof insert }) => {
        insert = api.insert
      },
    },
    Jd,
    document: { querySelector: () => true },
    requestAnimationFrame: () => {},
  })
  const args = { role: 'deviceOutput', did: 'lamp', siid: 2, piid: 1 }
  const late = insert(args)
  expect(added).toHaveLength(0)
  graphTool.id = 'two'
  release()
  expect(await late).toBe(false)
  expect(await insert(args)).toBe(true)
  expect(added).toHaveLength(1)
  const ac = {
    role: 'vrfPreset',
    variable: 'pulse',
    label: 'AC',
    graph: 'one',
  }
  expect(await insert(ac)).toBe(false)
  expect(await insert({ ...ac, graph: 'two' })).toBe(true)
  expect(added[1]).toMatchObject({
    type: 'varSetNumber',
    isTiHuan: {
      props: {
        scope: 'Rtwo',
        id: 'pulse',
        elements: [{ type: 'const', value: 'now()' }],
      },
    },
  })
  expect(added[0]).toMatchObject({
    type: 'deviceOutput',
    did: 'lamp',
    isTiHuan: { props: { siid: 2, piid: 1 } },
  })
})
