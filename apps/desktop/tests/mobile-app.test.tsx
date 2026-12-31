// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { Library } from '../src/components/Library'
import { native } from '../src/lib/native'
import { appScenes } from '../src/lib/appScenes'
import type { Catalog, MobileList, MobileReply } from '../src/lib/mobileScenes'
import { useSceneCatalog, useMobileSync } from '../src/lib/useMobileSync'

vi.mock('../src/lib/native')
declare const jsdom: { window: Window }
const api = vi.mocked(native)
const scene = { scene_id: '2', home_id: '1', name: 'Read a book' }
const saved = { success: true, data: [scene, { ...scene, home_id: '3', name: 'Night mode' }] }
const open = (connected = false) =>
  render(<Library devices={false} t={(_, en) => en} connected={connected} connect={vi.fn()} open={vi.fn()} />)
const tab = (name: string) => fireEvent.mouseDown(screen.getByRole('tab', { name }), { button: 0 })
const load = (content: string, name = 'scenes.json') =>
  fireEvent.change(screen.getByLabelText('Scene list file'), {
    target: { files: [{ name, size: content.length, text: async () => content }] },
  })
beforeEach(() => {
  vi.resetAllMocks()
  vi.stubGlobal('localStorage', jsdom.window.localStorage)
  window.localStorage.removeItem('sage.mobile.home.v1')
  api.mobileScenes.mockResolvedValue({ status: 'error', error: 'login_required' })
  api.rules.mockResolvedValue({ graphs: [{ id: 'hub-22', name: 'Hub timer', enable: true }] })
  api.features.mockResolvedValue([])
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(Error('unexpected network')))
})
afterEach(() => {
  cleanup()
  expect(fetch).not.toHaveBeenCalled()
  vi.unstubAllGlobals()
})

test('Xiaomi Home files can be opened without connecting, searched and closed', async () => {
  open()
  expect(screen.getByRole('tab', { name: 'Geek mode' }).getAttribute('aria-selected')).toBe('true')
  tab('Xiaomi Home app')
  expect(screen.queryByText('Connect to view your home')).toBeNull()
  load('\uFEFF' + JSON.stringify(saved))
  await screen.findByText(scene.name)
  expect(screen.getByText('Night mode')).toBeTruthy()
  fireEvent.change(screen.getByRole('textbox', { name: 'Search' }), { target: { value: '3' } })
  expect(screen.queryByText(scene.name)).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /Night mode/ }))
  await screen.findByText(/no condition or action details/)
  fireEvent.keyDown(document, { key: 'Escape' })
  tab('Geek mode')
  tab('Xiaomi Home app')
  expect(screen.getByText('Night mode')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Close list' }))
  expect(screen.queryByText('Night mode')).toBeNull()
  expect(api.rules).not.toHaveBeenCalled()
  expect(api.read).not.toHaveBeenCalled()
})

test('source tabs never mix graphs with mobile scenes or discard a good list after a failed import', async () => {
  open(true)
  await screen.findByText('Hub timer')
  tab('Xiaomi Home app')
  expect(screen.queryByText('Hub timer')).toBeNull()
  load(JSON.stringify(scene))
  await screen.findByText(scene.name)
  load(JSON.stringify({ id: 'wrong', name: 'Graph', nodes: [] }), 'wrong.json')
  await screen.findByRole('alert')
  expect(screen.getByText(scene.name)).toBeTruthy()
  expect(screen.queryByText(/wrong\.json/)).toBeNull()
  expect(api.rules).toHaveBeenCalledOnce()
  tab('Geek mode')
  await screen.findByText('Hub timer')
  expect(screen.queryByText(scene.name)).toBeNull()
  expect(api.graph).not.toHaveBeenCalled()
})

test('scene cache and CLI inventory preserve identifiers and only expose recognized metadata', () => {
  const [entry] = appScenes({
    scenes: [
      {
        ...scene,
        raw_data: {
          id: 2,
          enable: false,
          conditions: [{ name: 'After dark' }],
          action_list: [
            { method: 'set_properties', params: [{ did: 'lamp', siid: 2, piid: 1, private: 'unrelated' }] },
          ],
        },
      },
    ],
  })
  expect(entry.enabled).toBe(false)
  expect(entry.actions).toEqual([{ label: 'set_properties', device: 'lamp', address: '2/1' }])
  expect(entry.conditions[0].label).toBe('After dark')
  expect(
    appScenes({ scenes: [{ home: '4', id: '2', name: 'Lamp', devices: ['light'], actionCount: 2 }] })[0],
  ).toMatchObject({ home: '4', id: '2', devices: ['light'], actionCount: 2 })
  expect(appScenes({ success: true, data: [] })).toEqual([])
  expect(appScenes([scene])[0].enabled).toBeUndefined()
  expect(appScenes([{ ...scene, home_id: '' }])[0].home).toBe('')
  expect(() => appScenes([{ id: '1', home_id: '2', did: 'device' }])).toThrow()
})
test.each([
  { graphs: [] },
  { ...scene, raw_data: { id: '4' } },
  { ...scene, nodes: [] },
  { success: false, data: [scene] },
  { home_id: 1, id: 9007199254740992 },
  null,
])('malformed scenes and ambiguous IDs are rejected', (value) => {
  expect(() => appScenes(value)).toThrow()
})

const auto = {
  id: '9',
  name: 'Quiet hours',
  revision: 'v3',
  enabled: true,
  manual: false,
  triggers: [{ label: 'Daily', time: '07:00' }],
  conditions: [],
  actions: [{ label: 'Switch', device: 'Bed lamp', value: true }],
  otherwise: [],
}
const manual = {
  ...auto,
  id: '10',
  manual: true,
  name: 'Movie time',
  triggers: [],
  actions: [{ label: 'Dim', device: 'Living room', value: false }],
}
const cloud = {
  status: 'ok',
  scope: 'account',
  source: 'service' as const,
  home: '4',
  homes: [{ id: '4', name: 'Riverfront' }],
  scenes: [auto, manual],
}
async function openCloud() {
  open()
  tab('Xiaomi Home app')
  await screen.findByText(auto.name)
}
function click(name: string | RegExp) {
  fireEvent.click(screen.getByRole('button', { name }))
}
test('opens the live tab from the saved account, filters scenes and queries, and observes phone edits on focus', async () => {
  api.mobileScenes.mockResolvedValue(cloud)
  await openCloud()
  expect(api.mobileScenes).toHaveBeenCalledOnce()
  expect(api.login).not.toHaveBeenCalled()
  expect(screen.getByRole('switch', { name: auto.name }).getAttribute('aria-checked')).toBe('true')
  expect(screen.queryByRole('switch', { name: manual.name })).toBeNull()
  click('Tap-to-run')
  expect(screen.queryByText(auto.name)).toBeNull()
  click('All')
  fireEvent.change(screen.getByLabelText('Search'), { target: { value: 'Bed lamp' } })
  expect(screen.queryByText(manual.name)).toBeNull()
  api.mobileScenes.mockResolvedValue({ ...cloud, scenes: [{ ...auto, name: 'Updated by phone' }] })
  fireEvent.focus(window)
  await screen.findByText('Updated by phone')
  expect(api.mobileScenes).toHaveBeenLastCalledWith({ op: 'list', home: '4' })
  expect(screen.getByLabelText<HTMLInputElement>('Search').value).toBe('Bed lamp')
})

test('20-second sync pauses while hidden, coalesces foreground events and ignores late list replies', async () => {
  api.mobileScenes.mockResolvedValue(cloud)
  vi.useFakeTimers()
  const visibility = vi.spyOn(document, 'hidden', 'get')
  try {
    open()
    tab('Xiaomi Home app')
    await act(() => vi.advanceTimersByTimeAsync(20_000))
    expect(api.mobileScenes).toHaveBeenCalledTimes(2)
    visibility.mockReturnValue(true)
    await act(() => vi.advanceTimersByTimeAsync(20_000))
    expect(api.mobileScenes).toHaveBeenCalledTimes(2)
    visibility.mockReturnValue(false)
    let release!: (value: MobileReply) => void
    api.mobileScenes.mockReturnValueOnce(
      new Promise((resolve) => {
        release = resolve
      }),
    )
    fireEvent(document, new Event('visibilitychange'))
    fireEvent.focus(window)
    expect(api.mobileScenes).toHaveBeenCalledTimes(3)
    api.mobileScenes.mockResolvedValue({ ...cloud, scenes: [manual] })
    click('Refresh')
    await act(() => vi.advanceTimersByTimeAsync(1))
    await act(async () => release(cloud))
    expect(screen.queryByText(auto.name)).toBeNull()
    expect(screen.getByText(manual.name)).toBeTruthy()
  } finally {
    visibility.mockRestore()
    vi.useRealTimers()
  }
})

test('toggling and deleting carry stable revisions and sources, then reload only after confirmation', async () => {
  api.mobileScenes.mockResolvedValue(cloud)
  await openCloud()
  const target = { source: 'service', scope: 'account', home: '4', id: '9', revision: 'v3' }
  api.mobileScenes
    .mockResolvedValueOnce({ status: 'ok', id: '9' })
    .mockResolvedValue({ ...cloud, scenes: [{ ...auto, enabled: false, revision: 'v4' }, manual] })
  fireEvent.click(screen.getByRole('switch'))
  await waitFor(() => expect(screen.getByRole('switch').getAttribute('aria-checked')).toBe('false'))
  expect(api.mobileScenes).toHaveBeenCalledWith({ ...target, op: 'toggle', enabled: false })
  click('Delete Quiet hours')
  expect(screen.getByRole('dialog').textContent).toContain('Riverfront')
  click('Cancel')
  expect(api.mobileScenes).toHaveBeenCalledTimes(3)
  click('Delete Quiet hours')
  api.mobileScenes
    .mockResolvedValueOnce({ status: 'ok', id: '9' })
    .mockResolvedValue({ ...cloud, scenes: [manual] })
  click('Delete')
  await waitFor(() => expect(screen.queryByText(auto.name)).toBeNull())
  expect(api.mobileScenes).toHaveBeenCalledWith({ ...target, op: 'delete', revision: 'v4' })
  expect(screen.getByText(manual.name)).toBeTruthy()
})

test('an uncertain edit is reconciled by reading again, never by resubmitting', async () => {
  api.mobileScenes.mockResolvedValue(cloud)
  await openCloud()
  click(/^Quiet hours/)
  fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'After midnight' } })
  api.mobileScenes
    .mockResolvedValueOnce({ status: 'error', error: 'unconfirmed' })
    .mockResolvedValue({ ...cloud, scenes: [{ ...auto, name: 'After midnight' }] })
  click('Save to Xiaomi Home')
  await screen.findByText(/Change not confirmed/)
  await screen.findByText('After midnight')
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(api.mobileScenes.mock.calls.map(([r]) => r.op)).toEqual(['list', 'update', 'list'])
  expect(api.mobileScenes.mock.calls[1][0]).toMatchObject({
    name: 'After midnight',
    id: '9',
    revision: 'v3',
    scope: 'account',
    home: '4',
    source: 'service',
  })
})

test('separate login reuses Xiaomi QR and browser verification without rebinding the hub', async () => {
  const qr = 'https://account.xiaomi.com/test'
  let complete!: (value: MobileReply) => void
  api.xiaomi.mockResolvedValue()
  api.mobileScenes
    .mockResolvedValueOnce({ status: 'error', error: 'login_required' })
    .mockResolvedValueOnce({ status: 'pending', attempt: 'test', qr })
    .mockReturnValueOnce(
      new Promise((resolve) => {
        complete = resolve
      }),
    )
    .mockResolvedValue({ ...cloud, source: 'desktop' })
  open()
  tab('Xiaomi Home app')
  await screen.findByText('Sign in by SMS')
  click('Scan with Xiaomi Home')
  await screen.findByText('Cancel sign-in')
  click('Sign in by SMS')
  expect(api.xiaomi).toHaveBeenCalledWith(qr)
  await act(async () => complete({ status: 'authorized' }))
  await screen.findByText(auto.name)
  expect(api.login).not.toHaveBeenCalled()
  expect(api.mobileScenes.mock.calls.map(([r]) => r.op)).toEqual(['list', 'begin', 'wait', 'list'])
  click('Sign out of Xiaomi Home on this computer')
  api.mobileScenes
    .mockResolvedValueOnce({ status: 'cancelled' })
    .mockResolvedValue({ status: 'error', error: 'login_required' })
  click('Sign out')
  await screen.findByText('Scan with Xiaomi Home')
  expect(api.forget).not.toHaveBeenCalled()
  expect(api.disconnect).not.toHaveBeenCalled()
})

test('a stale home is replaced by the account default, network failures retain a marked list, lost access clears it', async () => {
  api.mobileScenes.mockResolvedValue(cloud)
  await openCloud()
  api.mobileScenes
    .mockResolvedValueOnce({ status: 'error', error: 'missing' })
    .mockResolvedValueOnce({ ...cloud, home: '5', homes: [{ id: '5', name: 'Hilltop' }], scenes: [manual] })
  click('Refresh')
  await screen.findByText('Hilltop')
  expect(api.mobileScenes).toHaveBeenLastCalledWith({ op: 'list', home: undefined })
  api.mobileScenes.mockResolvedValueOnce({ status: 'error', error: 'network' })
  click('Refresh')
  await screen.findByText(/Showing the last synced list/)
  expect(screen.getByText(manual.name)).toBeTruthy()
  api.mobileScenes.mockResolvedValueOnce({ status: 'error', error: 'login_required' })
  click('Refresh')
  await screen.findByText('Sign in by SMS')
  expect(screen.queryByText(manual.name)).toBeNull()
})

test('editing a rule pauses foreground sync; a rejected edit retains the form for review', async () => {
  api.mobileScenes.mockResolvedValue(cloud)
  await openCloud()
  click(/^Quiet hours/)
  fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Keep this draft' } })
  fireEvent.focus(window)
  expect(api.mobileScenes).toHaveBeenCalledOnce()
  api.mobileScenes
    .mockResolvedValueOnce({ status: 'error', error: 'conflict' })
    .mockResolvedValue({ ...cloud, scenes: [{ ...auto, name: 'Another title', revision: 'v4' }] })
  click('Save to Xiaomi Home')
  await screen.findByText(/This rule changed/)
  expect(screen.getByLabelText<HTMLInputElement>('Name').value).toBe('Keep this draft')
  click('Cancel')
  await screen.findByText('Another title')
})

test('a cancelled phone challenge cannot refresh a late authorization', async () => {
  let complete!: (value: MobileReply) => void
  api.mobileScenes
    .mockResolvedValueOnce({ status: 'error', error: 'login_required' })
    .mockResolvedValueOnce({ status: 'pending', attempt: 'ticket', qr: 'https://account.xiaomi.com/preview' })
    .mockReturnValueOnce(
      new Promise((resolve) => {
        complete = resolve
      }),
    )
    .mockResolvedValue({ status: 'cancelled' })
  open()
  tab('Xiaomi Home app')
  await screen.findByText('Scan with Xiaomi Home')
  click('Scan with Xiaomi Home')
  await screen.findByText('Cancel sign-in')
  click('Cancel sign-in')
  await act(async () => complete({ status: 'authorized' }))
  expect(api.mobileScenes.mock.calls.map(([r]) => r.op)).toEqual(['list', 'begin', 'wait', 'cancel'])
  expect(api.mobileScenes).toHaveBeenLastCalledWith({ op: 'cancel', attempt: 'ticket' })
  expect(screen.getByText('Scan with Xiaomi Home')).toBeTruthy()
})

test('changing a home remembers the choice, rejects missing entries, and recovers the default', async () => {
  const homes = [...cloud.homes, { id: 'second', name: 'Office' }]
  const first = { ...cloud, homes }
  const second = { ...first, home: 'second', scope: 'other' }
  api.mobileScenes.mockResolvedValueOnce(first).mockResolvedValueOnce(second)
  const hook = renderHook(() => useMobileSync(false))
  await waitFor(() => expect(hook.result.current.list?.home).toBe('4'))
  await act(async () => hook.result.current.refresh('second'))
  expect(window.localStorage.getItem('sage.mobile.home.v1')).toBe('second')
  hook.unmount()
  api.mobileScenes.mockResolvedValueOnce({ status: 'error', error: 'missing' }).mockResolvedValueOnce(cloud)
  const next = renderHook(() => useMobileSync(false))
  await waitFor(() => expect(next.result.current.list?.home).toBe('4'))
  expect(api.mobileScenes.mock.calls.slice(-2).map(([req]) => req)).toEqual([
    { op: 'list', home: 'second' },
    { op: 'list', home: undefined },
  ])
  expect(window.localStorage.getItem('sage.mobile.home.v1')).toBeNull()
})
test('an older catalogue cannot replace the new home or reload on every scene poll', async () => {
  let finish!: (catalog: Catalog) => void
  api.mobileCatalog
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve
      }),
    )
    .mockResolvedValue({ status: 'ok', devices: [] })
  const hook = renderHook((value: MobileList) => useSceneCatalog(value), {
    initialProps: cloud as MobileList,
  })
  const newer = { ...cloud, scope: 'other', home: 'new' }
  hook.rerender(newer)
  await waitFor(() => expect(hook.result.current.catalog?.status).toBe('ok'))
  await act(async () => finish({ status: 'error', devices: [] }))
  expect(hook.result.current.catalog?.status).toBe('ok')
  hook.rerender({ ...newer, scenes: [] })
  expect(api.mobileCatalog).toHaveBeenCalledTimes(2)
  expect(api.mobileCatalog).toHaveBeenLastCalledWith({ scope: 'other', home: 'new', source: 'service' })
  await act(async () => hook.result.current.reload())
  expect(api.mobileCatalog).toHaveBeenCalledTimes(3)
})
test('family catalogue failure retains the list and exposes a single device rather than raw commands', async () => {
  api.mobileScenes.mockResolvedValue({
    ...cloud,
    scenes: [{ ...auto, actions: [{ ...auto.actions[0], label: 'set_properties' }] }],
  })
  api.mobileCatalog
    .mockRejectedValueOnce(Error('unavailable'))
    .mockResolvedValue({ status: 'ok', devices: [] })
  await openCloud()
  click(/^Quiet hours/)
  await screen.findByText(/Could not load devices/)
  expect(screen.queryByText(/set_properties/)).toBeNull()
  click('Retry')
  await waitFor(() => expect(api.mobileCatalog).toHaveBeenCalledTimes(2))
  expect(screen.getByRole('button', { name: 'Bed lamp' })).toBeTruthy()
  expect(api.mobileScenes).toHaveBeenCalledOnce()
})

test('the summary names every affected device count without applying the first setting to the whole home', async () => {
  const actions = ['Living AC', 'Study AC', 'Bedroom AC', 'Dining AC', 'Guest AC'].flatMap((device, i) =>
    ['Power on', 'Heat', '26°C'].map((label) => ({ did: String(i + 1), device, label })),
  )
  const varied = actions.map((a, i) => (i === 14 ? { ...a, label: '22°C' } : a))
  api.mobileScenes.mockResolvedValue({
    ...cloud,
    scenes: [
      { ...auto, actions },
      { ...manual, actions: varied },
    ],
  })
  api.mobileCatalog.mockResolvedValue({ status: 'ok', devices: [] })
  await openCloud()
  expect(screen.getByText(/5 devices including Living AC · Power on · Heat · 26°C/)).toBeTruthy()
  expect(screen.getByText('Tap to run → 5 devices including Living AC')).toBeTruthy()
})
