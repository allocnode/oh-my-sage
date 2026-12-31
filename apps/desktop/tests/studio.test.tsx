// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react'
import { useState } from 'react'
import { useServiceMonitor } from '../src/lib/useServiceMonitor'
import type { Service } from '../src/lib/model'
import { beforeEach, afterEach, expect, test, vi } from 'vitest'
import { Library } from '../src/components/Library'
import { DeviceArt, devicePhotos } from '../src/components/DeviceArt'
import { native } from '../src/lib/native'
import { isHubRule } from '../src/lib/rehearsal'

vi.mock('../src/lib/native')
vi.mock('../src/components/AppScenes', () => ({ AppScenes: () => <p>Phone rules</p> }))
vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@tauri-apps/api/core')>()),
  convertFileSrc: (file: string, protocol: string) => 'http://' + protocol + '.localhost/' + file,
}))
const t = (_: string, en: string) => en
beforeEach(() => {
  const store = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
  })
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  devicePhotos({}, '')
})
function editor() {
  const open = vi.fn()
  const checkService = vi.fn()
  const port = {
    postMessage: vi.fn(),
    onmessage: vi.fn() as (e: { data: unknown }) => Promise<void>,
    close: vi.fn(),
  }
  vi.stubGlobal(
    'MessageChannel',
    class {
      port1 = port
      port2 = {}
    },
  )
  const view = (connected: boolean) => (
    <Library
      session="local-only"
      t={t}
      devices={false}
      connected={connected}
      connect={vi.fn()}
      open={open}
      checkService={checkService}
    />
  )
  const mount = render(view(true))
  const frame = screen.getByTitle('Xiaomi automation editor') as HTMLIFrameElement
  const send = vi.spyOn(frame.contentWindow!, 'postMessage').mockImplementation(() => {})
  fireEvent.load(frame)
  expect(send).toHaveBeenCalledTimes(1)
  const receive = async (data: unknown) => {
    await act(async () => {
      await port.onmessage({ data })
    })
  }
  return {
    open,
    frame,
    port,
    receive,
    unmount: mount.unmount,
    checkService,
    online: (value: boolean) => mount.rerender(view(value)),
  }
}
const connected: Service = {
  mode: 'shared',
  connected: true,
  responsive: true,
  editorSession: 'abc',
  platform: 'fnos',
}
test('a missed heartbeat shows a lost connection, retries and recovers the same editor', async () => {
  vi.useFakeTimers()
  const status = vi.mocked(native.status).mockReset()
  status.mockRejectedValueOnce('unavailable').mockResolvedValueOnce({ ...connected, platform: undefined })
  const { result } = renderHook(() => {
    const [service, update] = useState(connected)
    useServiceMonitor(service, update, false)
    return service
  })
  await act(() => vi.advanceTimersByTimeAsync(20000))
  expect(status).toHaveBeenCalledWith(true)
  expect(result.current).toMatchObject({
    unavailable: true,
    responsive: false,
    editorSession: 'abc',
  })
  await act(() => vi.advanceTimersByTimeAsync(8000))
  expect(result.current).toEqual(connected)
})
test('a late heartbeat cannot reconnect a service the user left', async () => {
  vi.useFakeTimers()
  let resolve!: (service: Service) => void
  vi.mocked(native.status)
    .mockReset()
    .mockReturnValueOnce(
      new Promise((ok) => {
        resolve = ok
      }),
    )
  const { result } = renderHook(() => {
    const [service, update] = useState(connected)
    const check = useServiceMonitor(service, update, false)
    return { service, update, check }
  })
  act(() => {
    result.current.check.current()
  })
  act(() =>
    result.current.update({
      mode: 'offline',
      connected: false,
      responsive: false,
    }),
  )
  await act(async () => {
    resolve(connected)
  })
  expect(result.current.service.mode).toBe('offline')
})
test('connection errors trigger a probe and leave the existing canvas in place', async () => {
  const { receive, frame, online, checkService } = editor()
  await receive({ kind: 'mounted' })
  vi.mocked(native.editor).mockRejectedValueOnce('unavailable')
  await receive({
    kind: 'request',
    method: 'getGraph',
    params: { id: '7' },
    id: 1,
  })
  expect(checkService).toHaveBeenCalledTimes(1)
  online(false)
  fireEvent.click(screen.getByRole('button', { name: 'Check connection' }))
  expect(checkService).toHaveBeenCalledTimes(2)
  online(true)
  expect(screen.getByTitle('Xiaomi automation editor')).toBe(frame)
  expect(screen.queryByText(/Connection lost/)).toBeNull()
})
test('connected automation opens the real editor in an isolated frame and retains it across app tabs', async () => {
  localStorage.setItem('sage.editor.setting-mode', '2')
  localStorage.setItem('sage.editor.setting-color', '-2')
  const { frame, receive, unmount, port } = editor()
  expect(frame.src).toBe('http://sage-geek.localhost/index.html#setting-mode=2')
  expect(frame.getAttribute('sandbox')).not.toContain('allow-same-origin')
  expect(frame.getAttribute('sandbox')).not.toContain('allow-top-navigation')
  expect(frame.getAttribute('referrerpolicy')).toBe('no-referrer')
  await receive({ kind: 'mounted' })
  expect(screen.queryByRole('status')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Preview' })).toBeNull()
  await receive({ kind: 'canvas', open: true })
  fireEvent.click(screen.getByRole('button', { name: 'Preview' }))
  expect(port.postMessage).toHaveBeenLastCalledWith({ kind: 'preview' })
  fireEvent.click(screen.getByRole('button', { name: 'Edit full screen' }))
  expect(screen.getByRole('button', { name: 'Exit full screen' })).toBeTruthy()
  fireEvent.mouseDown(screen.getByRole('tab', { name: 'Xiaomi Home app' }), { button: 0 })
  expect(await screen.findByText('Phone rules')).toBeTruthy()
  expect(frame.closest('[data-slot="tabs-content"]')?.getAttribute('data-state')).toBe('inactive')
  fireEvent.mouseDown(screen.getByRole('tab', { name: 'Geek mode' }), { button: 0 })
  expect(screen.getByTitle('Xiaomi automation editor')).toBe(frame)
  expect(screen.getByRole('button', { name: 'Edit full screen' })).toBeTruthy()
  unmount()
  expect(port.close).toHaveBeenCalled()
})
test('the bridge scopes requests to the current session and drops replies to closed frames', async () => {
  const { receive, port, unmount } = editor()
  const call = vi.mocked(native.editor)
  call.mockResolvedValueOnce(['entry'])
  await receive({ kind: 'request', id: 1, method: 'getGraphList', params: {} })
  expect(call).toHaveBeenLastCalledWith('local-only', 'getGraphList', {})
  expect(port.postMessage).toHaveBeenLastCalledWith({ id: 1, value: ['entry'] })
  let finish!: (v: unknown) => void
  call.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve
    }),
  )
  const job = port.onmessage({ data: { kind: 'request', id: 2, method: 'getGraph', params: { id: '7' } } })
  unmount()
  finish({ id: '7' })
  await job
  expect(port.postMessage).toHaveBeenCalledTimes(1)
})
test('preview compares saved cards with edits and recognizes an unsaved drawing as local', async () => {
  const { open, receive } = editor()
  const drawing = (seconds: number) => ({
    id: '7',
    cfg: { userData: { name: 'Light' } },
    nodes: [{ id: 'a', type: 'delay', props: { seconds } }],
  })
  await receive({ kind: 'graph', value: drawing(8), original: drawing(3) })
  const [draft] = open.mock.calls[0]
  expect(draft.before.nodes[0].props.seconds).toBe(3)
  expect(draft.after.nodes[0].props.seconds).toBe(8)
  expect(isHubRule(draft)).toBe(true)
  await receive({ kind: 'graph', value: drawing(5) })
  expect(isHubRule(open.mock.calls[1][0])).toBe(false)
})
test('the original appearance control survives a reload without exposing the session in the page URL', async () => {
  const { receive, frame } = editor()
  await receive({ kind: 'setting', key: 'setting-line', value: '2' })
  await receive({ kind: 'setting', key: 'setting-mode', value: '2' })
  await receive({ kind: 'setting', key: 'private', value: '7' })
  await receive({ kind: 'appearance' })
  const next = screen.getByTitle('Xiaomi automation editor') as HTMLIFrameElement
  expect(next).not.toBe(frame)
  expect(next.src).toContain('#setting-mode=2&setting-line=2')
  expect(next.src).not.toContain('local-only')
  expect(localStorage.getItem('sage.editor.private')).toBeNull()
})
test('a missing editor can retry or fall back to the existing rule list', async () => {
  vi.mocked(native.features).mockResolvedValue([])
  vi.mocked(native.rules).mockResolvedValue({ graphs: [] })
  const { frame, receive } = editor()
  await receive({ kind: 'unavailable' })
  fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
  expect(screen.getByTitle('Xiaomi automation editor')).not.toBe(frame)
  fireEvent.load(screen.getByTitle('Xiaomi automation editor'))
  await receive({ kind: 'unavailable' })
  fireEvent.click(screen.getByRole('button', { name: 'Open the rule list' }))
  expect(screen.getByRole('tab', { name: 'Rule list' }).getAttribute('aria-selected')).toBe('true')
})
test('device lists share hub image keys and fall back to the product illustration offline', () => {
  const model = 'example.switch.sample'
  const rows = {
    devList: {
      a: { model, name: 'Switch', icon: './product/' + 'f'.repeat(64), placeholder: '' },
      b: { model: 'example.bhf_light.x', name: '浴霸', icon: 'https://example.invalid/' },
    },
  }
  const { container } = render(<DeviceArt model={model} />)
  act(() => {
    devicePhotos(rows, 'http://sage-geek.localhost/index.html')
  })
  const img = container.querySelector('img')!
  expect(img.src).toBe('http://sage-geek.localhost/product/' + 'f'.repeat(64))
  expect(rows.devList.a.placeholder.startsWith('data:image/svg+xml')).toBe(true)
  expect(rows.devList.b.icon.startsWith('data:image/svg+xml')).toBe(true)
  expect(rows.devList.b.icon).not.toBe(rows.devList.a.placeholder)
  fireEvent.error(img)
  expect(container.querySelector('svg')).toBeTruthy()
})
