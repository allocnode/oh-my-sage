import { useEffect, useState } from 'react'
import { Sheet } from './Fields'
import { Button } from './ui/button'
import { native } from '@/lib/native'
import { evidenceFrom, type Device, type Evidence, type Text } from '@/lib/model'
import { rows, text } from '@/lib/home'

const roles = {
  deviceInput: ['触发', 'Trigger'],
  deviceGet: ['查询', 'Check'],
  deviceOutput: ['执行', 'Action'],
  deviceInputSetVar: ['触发并记录', 'Trigger and store'],
  deviceGetSetVar: ['查询并记录', 'Read and store'],
} as const
export function cardRole(id: string, t: Text) {
  const pair = roles[id as keyof typeof roles]
  return Object.hasOwn(roles, id) ? t(pair[0], pair[1]) : t('其他卡片', 'Other card')
}
export function portId(e: Evidence) {
  return e.siid + '/' + (e.piid ?? e.eiid ?? e.aiid)
}
export function DeviceCards({
  t,
  close,
  add,
}: {
  t: Text
  close: () => void
  add: (did: string, role: string, port: Evidence) => void
}) {
  const [devices, list] = useState<Device[]>()
  const [did, pick] = useState('')
  const [query, search] = useState('')
  const [ports, show] = useState<Evidence[]>()
  const [allowed, permit] = useState<Set<string>>()
  const [error, fail] = useState(false)
  const [attempt, retry] = useState(0)
  useEffect(() => {
    let live = true
    fail(false)
    if (!did) {
      native
        .devices()
        .then((v) => {
          if (live) list(v.devices)
        })
        .catch(() => {
          if (live) fail(true)
        })
    } else {
      native
        .device(did)
        .then((v) => {
          if (live) show(evidenceFrom(v).items)
        })
        .catch(() => {
          if (live) fail(true)
        })
      native
        .read('control_capabilities', { device: did })
        .then((data) => {
          if (!live) return
          const device = rows(data.devices).find((r) => r.did === did)
          permit(
            new Set(
              [...rows(device?.properties), ...rows(device?.actions)]
                .filter((p) => p.allowed === true)
                .map((p) => [p.siid, p.piid, p.aiid].join('/')),
            ),
          )
        })
        .catch(() => {})
    }
    return () => {
      live = false
    }
  }, [did, attempt])
  const found = devices?.filter((d) =>
    [d.name, d.roomName, d.modelName, d.did].join(' ').toLowerCase().includes(query.trim().toLowerCase()),
  )
  const device = devices?.find((d) => d.did === did)
  return (
    <Sheet
      wide
      title={t('添加设备卡片', 'Add device card')}
      close={close}
      description={t(
        '选设备，再选触发条件、查询或动作。在画布上设置具体的值。',
        'Select a device and card. Configure the value on the canvas.',
      )}
    >
      <div className="home-content">
        {device ? (
          <div className="home-row">
            <b>
              {device.roomName} · {device.name || did}
            </b>
            <Button
              variant="outline"
              onClick={() => {
                pick('')
                show(undefined)
                permit(undefined)
              }}
            >
              {t('换设备', 'Change device')}
            </Button>
          </div>
        ) : (
          <input
            className="rounded-lg border p-2"
            placeholder={t('搜索房间或设备', 'Search rooms or devices')}
            value={query}
            onChange={(e) => search(e.target.value)}
          />
        )}
        {error ? (
          <Button variant="outline" onClick={() => retry(attempt + 1)}>
            {t('读取失败，重新获取', 'Retry loading')}
          </Button>
        ) : !did ? (
          !found ? (
            t('正在读取设备…', 'Loading devices…')
          ) : found.length ? (
            found.map((d) => (
              <button
                key={d.did}
                className="home-row w-full text-left hover:underline"
                onClick={() => pick(d.did)}
              >
                <strong>{d.name || d.did}</strong>
                <small>
                  {d.roomName} · {d.modelName || d.model}
                </small>
              </button>
            ))
          ) : (
            t('没有匹配的设备', 'No matching devices')
          )
        ) : !ports ? (
          t('正在核对设备功能…', 'Checking device…')
        ) : !ports.length ? (
          t('中枢没有提供功能列表。', 'No capabilities returned.')
        ) : (
          ports.map((p, i) => {
            const cards = p.cards?.filter((r) => Object.hasOwn(roles, r)) ?? []
            const local = allowed?.has([p.siid, p.piid, p.aiid].join('/'))
            return (
              <div key={i} className="home-row">
                <span>
                  {text(p.desc) || t('设备功能', 'Capability')} <small>{portId(p)}</small>
                </span>
                {cards.map((role) => (
                  <Button variant="outline" size="sm" key={role} onClick={() => add(did, role, p)}>
                    {cardRole(role, t)}
                  </Button>
                ))}
                {local && !cards.includes('deviceOutput') && (
                  <small>{t('本地服务控制 · 到「设备」操作', 'Local control in Devices')}</small>
                )}
                {!cards.length && !local && (
                  <small>
                    {p.unconfirmedCards?.length
                      ? t('待中枢确认', 'Unconfirmed')
                      : t('无原生卡片', 'No native card')}
                  </small>
                )}
              </div>
            )
          })
        )}
      </div>
    </Sheet>
  )
}
