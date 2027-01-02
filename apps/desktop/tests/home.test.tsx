// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { Library } from '../src/components/Library'
import { native } from '../src/lib/native'
import catalog from '../../../tests/fixtures/mcp/native-catalog.json'

vi.mock('../src/lib/native')
const api = vi.mocked(native)
const lamp = { did: '1234', name: 'Floor light', roomName: 'Lounge', online: true }
const camera = { did: '2345', name: 'Desk camera', roomName: 'Office', model: 'chuangmi.camera.061a01' }
const info = { siid: 2, piid: 1, name: 'Power', dtype: 'bool', allowed: true }
const sample = { ...info, value: true, readAt: 1712838000000, source: 'hub' }
const providers = [...catalog.tools.map((v) => v.name), 'mijia_query_rules']
const button = (name: string | RegExp) => screen.getByRole('button', { name })
const click = (name: string | RegExp) => fireEvent.click(button(name))
const find = (name: string | RegExp) => screen.findByRole('button', { name })
const confirm = () => find('Confirm action')
function open(devices = true) {
  render(<Library t={(_, v) => v} devices={devices} connected connect={vi.fn()} open={vi.fn()} />)
}
async function inspect(tab: string, target = /Floor light/) {
  open()
  fireEvent.click(await find(target))
  fireEvent.click(await find(tab))
}
beforeEach(() => {
  vi.resetAllMocks()
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(Error('unexpected network')))
  api.features.mockResolvedValue(providers)
  api.devices.mockResolvedValue({ devices: [lamp, camera] })
  api.device.mockResolvedValue({
    devices: [{ evidence: { items: [{ ...info, desc: 'Switch' }] } }],
    evidenceScan: { complete: true },
  })
  api.rules.mockResolvedValue({ graphs: [{ id: 'rule', name: 'Auto', enable: true }] })
  api.preview.mockResolvedValue({ token: 'fresh-token', report: {} })
  api.confirm.mockResolvedValue({ items: [{ status: 'verified' }] })
})
afterEach(() => {
  cleanup()
  expect(fetch).not.toHaveBeenCalled()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

test('old service keeps its device list and card evidence when discovery fails', async () => {
  api.features.mockRejectedValue(Error('unavailable'))
  open()
  fireEvent.click(await find(/Floor light/))
  await screen.findByText('Switch')
  expect(screen.queryByRole('button', { name: 'Controls' })).toBeNull()
  expect(api.read).not.toHaveBeenCalled()
})
test('a hidden window never initiates a library scan or control', async () => {
  vi.spyOn(document, 'hidden', 'get').mockReturnValue(true)
  open()
  expect(api.devices).not.toHaveBeenCalled()
  expect(api.features).not.toHaveBeenCalled()
  expect(api.read).not.toHaveBeenCalled()
  expect(api.confirm).not.toHaveBeenCalled()
})
test('rooms filter the existing inventory locally and the filter can be cleared', async () => {
  api.read.mockResolvedValue({ rooms: [{ name: 'Office', count: 1, online: 1, offline: 0, unreported: 0 }] })
  open()
  fireEvent.click(await find('Rooms'))
  fireEvent.click(await find('Office'))
  expect(screen.queryByText(lamp.name)).toBeNull()
  expect(button(/Desk camera/)).toBeTruthy()
  click(/Office ×/)
  expect(button(/Floor light/)).toBeTruthy()
  expect(api.devices).toHaveBeenCalledOnce()
})
test('readings, stored samples and related automations remain usable when card evidence is unavailable', async () => {
  api.device.mockRejectedValue('evidence_unsupported')
  api.read
    .mockResolvedValueOnce({ devices: [{ properties: [sample] }] })
    .mockResolvedValueOnce({ readings: [{ ...sample, stale: true }] })
    .mockResolvedValueOnce({ hits: [{ name: 'Wake up', graphId: 'r', lines: 'light.input' }] })
  await inspect('Readings')
  await screen.findByText('On')
  expect(api.read).toHaveBeenCalledWith('get_properties', {
    device: lamp.did,
    allProperties: true,
    maxAgeSeconds: 0,
    allowHa: false,
  })
  click('History')
  await screen.findByText('On Stale')
  click('Rules')
  await screen.findByText('Wake up')
  expect(api.read).toHaveBeenLastCalledWith('query_rules', { device: lamp.did })
  expect(api.preview).not.toHaveBeenCalled()
})
test('rule trace and two captures are separate explicit actions using the same rule and connection', async () => {
  api.read
    .mockResolvedValueOnce({
      history: { events: [{ at: sample.readAt, nodeId: 'sensor', kind: 'input' }] },
      current: { conditions: [] },
    })
    .mockResolvedValueOnce({ snapshotId: 'one' })
    .mockResolvedValueOnce({ snapshotId: 'two' })
    .mockResolvedValueOnce({
      changes: [{ did: 'plug', before: { value: false }, after: { value: true }, status: 'changed' }],
    })
  api.graph.mockRejectedValueOnce('unavailable')
  open(false)
  fireEvent.click(await find('Trace'))
  await screen.findByText('Input · Unnamed card')
  expect(screen.getByText(/Matching rule revision unavailable/)).toBeTruthy()
  click('Compare')
  expect(api.read).toHaveBeenCalledOnce()
  click('Capture baseline')
  fireEvent.click(await find('Read and compare'))
  await screen.findByText('plug')
  expect(api.read.mock.calls.slice(1)).toEqual([
    ['snapshot', { id: 'rule', allowHa: false, maxAgeSeconds: 0 }],
    ['snapshot', { id: 'rule', allowHa: false, maxAgeSeconds: 0 }],
    ['compare_snapshot', { before: 'one', after: 'two', onlyChanges: true }],
  ])
})
test('a denied control has no button, an allowed target previews before a one-use confirmation', async () => {
  api.read.mockResolvedValue({
    devices: [{ ...lamp, properties: [info, { ...info, name: 'Locked', allowed: false, piid: 2 }] }],
  })
  await inspect('Controls')
  await screen.findByText('Unavailable or not authorized')
  click('On')
  click('Preview')
  await confirm()
  expect(api.preview).toHaveBeenCalledWith('control', {
    items: [{ device: lamp.did, property: '2/1', value: true }],
  })
  expect(api.confirm).not.toHaveBeenCalled()
  click('Cancel')
  expect((await screen.findByRole('button', { name: 'On' })).getAttribute('aria-pressed')).toBe('true')
  expect(api.read).toHaveBeenCalledTimes(1)
  expect(api.confirm).not.toHaveBeenCalled()
  click('Off')
  click('Preview')
  fireEvent.click(await confirm())
  await screen.findByText('Device state verified.')
  expect(api.confirm.mock.calls).toEqual([['fresh-token']])
})
test('VRF preview shows the old target and failure to receive a reply never resends', async () => {
  api.read.mockResolvedValue({
    devices: [{ name: 'Office', temperature: 26, online: true, allowed: ['temperature'] }],
  })
  api.preview.mockResolvedValue({ token: 'ac', report: { change: { before: 26 } } })
  api.confirm.mockRejectedValue(Error('unavailable'))
  open()
  fireEvent.click(await find('Central AC'))
  fireEvent.click(await within(await screen.findByRole('dialog')).findByText('Office'))
  fireEvent.change(screen.getByRole('spinbutton'), { target: { value: '25' } })
  click('Preview')
  await screen.findByText('Current · 26')
  expect(api.preview).toHaveBeenCalledWith('climate', {
    device: 'Office',
    property: 'temperature',
    value: 25,
  })
  expect(api.confirm).not.toHaveBeenCalled()
  click('Confirm action')
  await screen.findByText(/No reliable receipt/)
  expect(api.confirm.mock.calls).toEqual([['ac']])
  expect(screen.queryByRole('button', { name: 'Confirm action' })).toBeNull()
})
test('camera tools do not open a camera on selection and rejected previews never dispatch', async () => {
  api.preview.mockRejectedValue('preview_rejected')
  await inspect('Camera', /Desk camera/)
  expect(api.read).not.toHaveBeenCalled()
  expect(api.preview).not.toHaveBeenCalled()
  click('Preview calibration')
  await screen.findByText(/Preview refused/)
  expect(api.preview).toHaveBeenCalledWith('calibrate_camera', { did: camera.did })
  expect(api.confirm).not.toHaveBeenCalled()
})
test('3 Pro shows the phone calibration route even without a calibration tool', async () => {
  api.features.mockResolvedValue([])
  await inspect('Camera', /Desk camera/)
  expect(screen.getByText(/Camera settings → Pan\/tilt calibration/)).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Preview calibration' })).toBeNull()
  expect(api.preview).not.toHaveBeenCalled()
  expect(api.read).not.toHaveBeenCalled()
})
test('camera presets preserve the exact table revision and keep protected positions undeletable', async () => {
  const baseHash = 'a'.repeat(64)
  api.read.mockResolvedValue({
    baseHash,
    presets: [1, 2, 3].map((index) => ({ index, name: 'Window ' + index })),
  })
  await inspect('Camera', /Desk camera/)
  click('List presets')
  fireEvent.click(await find('Preview delete'))
  await confirm()
  expect(api.preview).toHaveBeenCalledWith('camera_presets', {
    did: camera.did,
    op: 'delete',
    index: 3,
    baseHash,
  })
  expect(api.confirm).not.toHaveBeenCalled()
})
test('health explains separately reported exceptions without making a fresh attribute request', async () => {
  api.read.mockResolvedValue({
    summary: { deviceCount: 2, graphCount: 1, affectedGraphs: 0 },
    devices: [],
    exceptions: [{ name: 'Portable plug', kind: 'removable' }],
  })
  open()
  fireEvent.click(await find('Health'))
  await screen.findByText('Portable plug')
  expect(screen.getByText(/No alert when unplugged/)).toBeTruthy()
  expect(api.read.mock.calls).toEqual([['health_check', {}]])
})
test('local routes report eligibility separately from a successful reading', async () => {
  api.read.mockResolvedValue({
    devices: [{ did: lamp.did, route: 'hub_event', hubRead: false, hubPush: true }],
    localReadDevices: 0,
    localPushDevices: 1,
  })
  open()
  fireEvent.click(await find('Local routes'))
  await screen.findByText('Hub event')
  expect(api.read.mock.calls).toEqual([['get_data_sources', {}]])
})
test('static groups and favorites use exact device IDs and leave the hub untouched', async () => {
  api.read.mockResolvedValue({
    devices: { [camera.did]: { favorite: true } },
    groups: { Studio: { dids: [lamp.did] } },
  })
  open()
  fireEvent.click(await find('Favorites & groups'))
  fireEvent.click(await find('Studio · 1'))
  expect(button(/Floor light/)).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Desk camera/ })).toBeNull()
  expect(api.read).toHaveBeenCalledWith('device_preferences', { action: 'list' })
  expect(api.preview).not.toHaveBeenCalled()
})
test.each([
  ['normal', 'removable'],
  ['removable', 'local_unreachable'],
  ['local_unreachable', 'event_only'],
  ['event_only', 'normal'],
])('a %s health exception previews %s before saving service preferences', async (saved, choice) => {
  api.read.mockResolvedValue({ devices: { [lamp.did]: saved === 'normal' ? {} : { offlineReason: saved } } })
  await inspect('Preferences')
  const selection = await screen.findByRole('combobox', { name: 'Health checks' })
  expect(selection).toHaveProperty('value', saved)
  expect(button('Preview')).toHaveProperty('disabled', true)
  fireEvent.change(selection, { target: { value: choice } })
  click('Preview')
  await confirm()
  expect(api.preview).toHaveBeenCalledWith('device_preferences', {
    action: 'set_device',
    did: lamp.did,
    offlineReason: choice,
  })
  expect(api.confirm).not.toHaveBeenCalled()
  click('Confirm action')
  await screen.findByText('Preferences saved on the service.')
  expect(api.confirm.mock.calls).toEqual([['fresh-token']])
})
test('preference changes are separate from device controls and require confirmation too', async () => {
  api.read.mockResolvedValue({ devices: {}, groups: {} })
  await inspect('Preferences')
  fireEvent.click(await find('Add favorite'))
  await confirm()
  expect(api.preview).toHaveBeenCalledWith('device_preferences', {
    action: 'set_device',
    did: lamp.did,
    favorite: true,
  })
  expect(api.confirm).not.toHaveBeenCalled()
  api.confirm.mockRejectedValueOnce('preference_unconfirmed')
  click('Confirm action')
  await screen.findByText(/Preference not confirmed/)
  expect(api.confirm).toHaveBeenCalledOnce()
})

test('moving to a preset submits the same listed revision', async () => {
  const baseHash = 'a'.repeat(64)
  api.read.mockResolvedValue({ baseHash, presets: [{ index: 3, name: 'Shelf' }] })
  await inspect('Camera', /Desk camera/)
  click('List presets')
  fireEvent.click(await find('Preview move'))
  await confirm()
  expect(api.preview).toHaveBeenCalledWith('camera_presets', {
    did: camera.did,
    op: 'goto',
    index: 3,
    baseHash,
  })
  expect(api.confirm).not.toHaveBeenCalled()
})

test('a failed preview preserves edits, punctuation and separate aliases', async () => {
  api.read.mockResolvedValue({ devices: { [lamp.did]: { aliases: ['Lamp, left'] } }, groups: {} })
  api.preview.mockRejectedValue('preview_rejected')
  await inspect('Preferences')
  fireEvent.change(await screen.findByDisplayValue('Lamp, left'), { target: { value: 'Lamp, left\n东，侧' } })
  click('Preview aliases')
  await screen.findByText(/Preview refused/)
  expect(api.preview).toHaveBeenCalledWith('device_preferences', {
    action: 'set_device',
    did: lamp.did,
    aliases: ['Lamp, left', '东，侧'],
  })
  click('Back')
  expect(await screen.findByLabelText('One alias per line')).toHaveProperty('value', 'Lamp, left\n东，侧')
  expect(api.confirm).not.toHaveBeenCalled()
})
test('reports an actual false readback as Off when a requested change did not take effect', async () => {
  api.read.mockResolvedValue({ devices: [{ ...lamp, properties: [info] }] })
  api.confirm.mockResolvedValue({ items: [{ status: 'mismatch', actual: false }] })
  await inspect('Controls')
  fireEvent.click(await find('On'))
  click('Preview')
  fireEvent.click(await confirm())
  await screen.findByText(/Actual value: Off/)
  expect(api.confirm).toHaveBeenCalledOnce()
})
test('expected disconnects stay separate without hiding unrelated problems', async () => {
  api.read.mockResolvedValue({
    summary: { deviceCount: 3, graphCount: 1, affectedGraphs: 1 },
    devices: [
      { did: 'a', name: 'Photo', status: 'hub_offline_exception', issues: ['urn_mismatch'] },
      { did: 'b', name: 'Plug', status: 'offline', issues: ['offline'] },
      { did: 'c', name: 'Light', status: 'offline' },
    ],
    exceptions: [
      { did: 'a', name: 'Photo', kind: 'local_unreachable', model: 'test.printer.one' },
      { did: 'b', name: 'Plug', kind: 'metered_plug' },
    ],
  })
  open()
  fireEvent.click(await find('Health'))
  await screen.findByText(/Not visible to the hub/)
  expect(screen.getByText(/No unplug alerts/)).toBeTruthy()
  expect(screen.getAllByText(/Offline at the hub/)).toHaveLength(1)
  expect(screen.getByText(/Card and device models differ/)).toBeTruthy()
})
