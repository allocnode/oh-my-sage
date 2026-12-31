// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { DeviceArt, devicePhotos } from '../src/components/DeviceArt'
import { DeviceGrid } from '../src/components/DeviceGrid'
import { native } from '../src/lib/native'
import {
  type ProductResult,
  validPortrait,
  includeMobileProducts,
  deviceType,
  productLabel,
} from '../src/lib/products'

vi.mock('../src/lib/native')
vi.mock('@tauri-apps/api/core', async (original) => ({
  ...(await original<typeof import('@tauri-apps/api/core')>()),
  convertFileSrc: (file: string, protocol: string) => 'http://' + protocol + '.localhost/' + file,
}))
const api = vi.mocked(native.productProfiles)
const origin = 'http://sage-geek.localhost/index.html'
const t = (s: string) => s
const icon = './product/' + 'a'.repeat(64)
const picture = 'http://sage-geek.localhost/product/' + 'a'.repeat(64)
afterEach(() => {
  cleanup()
  vi.clearAllMocks()
  devicePhotos({}, '')
})

test('the phone picker can show and search a product without opening the Geek tab', async () => {
  const model = 'maker.remote.double'
  const devices = [
    { did: 'one', name: '卧室灯', room: '卧室', model },
    { did: 'two', name: '夜灯', room: '书房', model },
    { did: 'three', name: '吊灯', room: '客厅', model: 'maker.light.bulb' },
  ]
  const choose = vi.fn()
  api.mockResolvedValueOnce({
    stale: false,
    profiles: {
      [model]: {
        name: '双键无线开关',
        brand: '青杉',
        manufacturer: '示例制造厂',
        type: 'remote-control',
        icon,
      },
    },
  })
  const { container } = render(<DeviceGrid devices={devices} t={t} choose={choose} />)
  await waitFor(() => expect(container.querySelectorAll('img')).toHaveLength(2))
  expect(api).toHaveBeenCalledTimes(1)
  expect(api.mock.calls[0][0].sort()).toEqual(['maker.light.bulb', model])
  expect(container.querySelector('img')?.src).toBe(picture)
  for (const name of ['青杉', '无线开关', '示例制造厂']) {
    fireEvent.change(screen.getByRole('textbox'), { target: { value: name } })
    expect(container.querySelectorAll('.device-tile')).toHaveLength(2)
    expect(screen.queryByText('吊灯')).toBeNull()
  }
  fireEvent.click(screen.getByText('夜灯'))
  expect(choose).toHaveBeenCalledWith(devices[1])
  fireEvent.error(container.querySelector('img')!)
  expect(container.querySelector('svg[data-kind="switch"]')).toBeTruthy()
})

test('existing information remains visible while a new product arrives', async () => {
  const model = 'vendor.custom.next'
  let finish!: (result: ProductResult) => void
  const update = new Promise<ProductResult>((resolve) => {
    finish = resolve
  })
  api
    .mockResolvedValueOnce({ profiles: { [model]: { type: 'remote-control' } }, stale: true })
    .mockReturnValueOnce(update)
  const { container } = render(<DeviceArt name="客厅灯" model={model} />)
  await waitFor(() => expect(container.querySelector('svg')?.dataset.kind).toBe('switch'))
  expect(api).toHaveBeenLastCalledWith([model], true)
  await act(async () => finish({ profiles: { [model]: { type: 'remote-control', icon } }, stale: false }))
  expect(container.querySelector('img')?.src).toBe(picture)
})

test('a failed refresh leaves the cached image, and an exact hub portrait takes priority', async () => {
  const model = 'vendor.device.legacy'
  api
    .mockResolvedValueOnce({ profiles: { [model]: { icon } }, stale: true })
    .mockRejectedValueOnce(new Error('offline'))
  const { container } = render(<DeviceArt model={model} />)
  await waitFor(() => expect(container.querySelector('img')?.src).toBe(picture))
  const hub = './product/' + 'b'.repeat(64)
  act(() => {
    devicePhotos({ devList: { a: { model, icon: hub } } }, origin)
  })
  expect(container.querySelector('img')?.src).toBe(new URL(hub, origin).href)
  fireEvent.error(container.querySelector('img')!)
  expect(container.querySelector('img')?.src).toBe(picture)
})

test('only exact local model routes and photo keys can reach the original cards', () => {
  const model = 'manufacturer.bhf_light.bath'
  const route = './catalog/' + model
  expect(validPortrait(route, model)).toBe(true)
  for (const path of [
    './catalog/other.remote.device',
    route + '?x=1',
    '../picture',
    'https://other.example/image',
    'data:text/html,content',
  ])
    expect(validPortrait(path, model)).toBe(false)
  for (const key of ['../../assets', 'a..b', 'vendor/name.test', 'a./b', 'vendor%20.model'])
    expect(validPortrait('./catalog/' + key, key)).toBe(false)
  const row = { model, icon: route, name: '浴室照明', placeholder: '' }
  devicePhotos({ devList: { one: row } }, origin)
  expect(row.icon).toBe(route)
  expect(decodeURIComponent(row.placeholder)).toContain('data-kind="bath"')
})

test('an older catalogue response cannot replace a new mobile picture', async () => {
  const model = 'maker.ventilation.split'
  let finish!: (data: ProductResult) => void
  api.mockImplementationOnce(
    () =>
      new Promise<ProductResult>((resolve) => {
        finish = resolve
      }),
  )
  const { container } = render(<DeviceArt model={model} name="顶灯" />)
  await waitFor(() => expect(api).toHaveBeenCalledWith([model], false))
  const fresh = './product/' + 'f'.repeat(64)
  act(() => includeMobileProducts({ [model]: { name: '智能浴霸', icon: fresh } }))
  const link = () => container.querySelector('img')?.src
  expect(link()).toBe(new URL(fresh, origin).href)
  await act(async () => finish({ profiles: { [model]: { icon, type: 'bath-heater' } }, stale: false }))
  expect(link()).toBe(new URL(fresh, origin).href)
  fireEvent.error(container.querySelector('img')!)
  expect(link()).toBe(picture)
  fireEvent.error(container.querySelector('img')!)
  expect(container.querySelector('svg[data-kind="bath"]')).toBeTruthy()
})

test('the hub type and portrait win even before visiting the Geek tab', async () => {
  const model = 'vendor.light.remote'
  const urn = 'urn:miot-spec-v2:device:remote-control:0000A021:toy:2'
  const original = './product/' + '3'.repeat(64)
  api.mockResolvedValueOnce({ profiles: { [model]: { icon, type: 'light' } }, stale: false })
  const { container } = render(
    <DeviceGrid
      devices={[{ did: 'c', model, urn, icon: original, name: '书房灯' }]}
      t={t}
      choose={vi.fn()}
    />,
  )
  await waitFor(() => expect(api).toHaveBeenCalled())
  expect(container.querySelector('img')?.src).toBe(new URL(original, origin).href)
  fireEvent.error(container.querySelector('img')!)
  expect(container.querySelector('img')?.src).toBe(picture)
  fireEvent.error(container.querySelector('img')!)
  expect(container.querySelector('svg[data-kind="switch"]')).toBeTruthy()
})

test('an editor catalogue path does not override a freshly received photo', async () => {
  const model = 'new.sofa.reclining'
  api.mockResolvedValueOnce({ profiles: {}, stale: false })
  const { container } = render(<DeviceArt model={model} />)
  await waitFor(() => expect(api).toHaveBeenCalled())
  act(() => {
    devicePhotos({ devList: { one: { model, icon: './catalog/' + model } } }, origin)
    includeMobileProducts({ [model]: { icon } })
  })
  expect(container.querySelector('img')?.src).toBe(picture)
})

test('official terminology is localized, with no type guessed from an alias', () => {
  const profile = {
    name: 'AC-1',
    type: 'air-conditioner',
    typeNames: { zh_cn: '空调', en: 'Air conditioner' },
    group: '环境电器',
  }
  expect(productLabel(profile, t)).toContain('空调')
  expect(productLabel(profile, (_, en) => en)).toContain('Air conditioner')
  expect(deviceType('urn:miot-spec-v2:device:fan:a:vendor:2', profile)).toBe('fan')
  expect(productLabel(profile, t, 'urn:miot-spec-v2:device:fan:b:test:1')).not.toContain('空调')
  expect(deviceType('urn:miot-spec-v2:property:on:b')).toBe('')
  expect(validPortrait('./catalog/a.' + 'b'.repeat(99), 'a.' + 'b'.repeat(99))).toBe(false)
})

test('only equal display labels within one room need a device suffix', async () => {
  const devices = [
    { did: 'd000001', model: 'a.cleaner.example' },
    { did: 'd000002', model: 'b.light.example' },
    { did: 'd000003', model: 'c.remote.example', name: '床头', room: '客厅' },
    { did: 'd000004', model: 'c.remote.example', name: '床头', room: '客厅' },
    { did: 'd000005', model: 'c.remote.example', name: '床头', room: '卧室' },
  ]
  api.mockResolvedValueOnce({
    stale: false,
    profiles: {
      'a.cleaner.example': { name: '扫地机器人', brand: '示例', type: 'vacuum' },
      'b.light.example': { name: '阅读灯', group: '照明' },
    },
  })
  const { container } = render(<DeviceGrid t={t} devices={devices} choose={vi.fn()} />)
  await screen.findByText('阅读灯')
  const labels = container.textContent || ''
  expect(labels).not.toMatch(/000001|000002|000005/)
  expect(labels).toContain('000003')
  expect(labels).toContain('000004')
})

test('a model not in either catalogue can still use the type supplied by the hub', async () => {
  const model = 'new.unclassified.first'
  const urn = 'urn:miot-spec-v2:device:thermostat:0000A072:sample:7'
  api.mockResolvedValueOnce({
    stale: false,
    profiles: {},
    types: { thermostat: { zh_cn: '温控器', en: 'Thermostat' } },
    typeRevision: 17,
  })
  const { container } = render(
    <DeviceGrid t={t} devices={[{ did: 'd71', model, name: '走廊灯', urn }]} choose={vi.fn()} />,
  )
  await screen.findByText('温控器')
  fireEvent.change(screen.getByRole('textbox'), { target: { value: '温控器' } })
  expect(container.querySelectorAll('.device-tile')).toHaveLength(1)
  expect(container.querySelector('svg[data-kind="light"]')).toBeNull()
})

test('a window left open rechecks visible products together and recovers an unchanged image URL', async () => {
  const model = 'outside.catalog.fresh'
  const fresh = { profiles: { [model]: { name: 'Smart switch', icon } }, stale: false }
  api
    .mockResolvedValueOnce(fresh)
    .mockResolvedValueOnce({ ...fresh, stale: true })
    .mockResolvedValueOnce(fresh)
  vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval'] })
  try {
    const { container, unmount } = render(
      <>
        <DeviceArt model={model} />
        <DeviceArt model={model} />
      </>,
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect(api).toHaveBeenCalledTimes(1)
    fireEvent.error(container.querySelector('img')!)
    expect(container.querySelectorAll('img')).toHaveLength(1)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30 * 60_000)
    })
    expect(api.mock.calls).toEqual([
      [[model], false],
      [[model], false],
      [[model], true],
    ])
    expect(container.querySelectorAll('img')).toHaveLength(2)
    unmount()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60 * 60_000)
    })
    expect(api).toHaveBeenCalledTimes(3)
  } finally {
    vi.useRealTimers()
  }
})

test('V3 identifies an entire product, with its modules kept separate', () => {
  const urn = 'urn:aiot-spec-v3:com.mi.iot:device:example-combo:1.0.1'
  const info = {
    name: '客厅空调',
    group: '环境电器',
    type: 'environment-sensor',
    typeNames: { zh_cn: '环境传感器', en: 'Environment sensor' },
  }
  expect(deviceType(urn, info)).toBe('')
  expect(productLabel(info, t, urn)).toBe('客厅空调 · 环境电器')
  expect(deviceType('urn:miot-spec-v2:device:air-conditioner:0000A004:comp:1', info)).toBe('air-conditioner')
})
