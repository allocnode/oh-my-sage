import { useEffect, useRef, useState, type ReactNode } from 'react'
import {
  Activity,
  ArrowRightLeft,
  ChevronRight,
  House,
  Network,
  RefreshCw,
  Snowflake,
  Star,
} from 'lucide-react'
import { Button } from './ui/button'
import { deviceType, productLabel, useProducts } from '@/lib/products'
import { DeviceArt } from './DeviceArt'
import { Sheet, Table } from './Fields'
import { native } from '@/lib/native'
import { errorLabel, type Text, type Device, type Rule } from '@/lib/model'
import {
  healthReasons,
  isCamera3Pro,
  object,
  property,
  reading,
  rows,
  route,
  text,
  timestamp,
  type Data,
  type Supports,
} from '@/lib/home'
import { Camera, Climate, Controls, Preferences, Review } from './HomeControls'
import { HistoryReport, Trace, Period } from './Diagnostics'
import { nameFor } from '@/lib/rehearsalText'
import { issueName } from '@/lib/diagnosis'
import './home.css'

type Props = { t: Text; has: Supports }
export type Panel = 'get_rooms' | 'health_check' | 'get_data_sources' | 'climate' | 'device_preferences'
type Filter = (label: string, ids?: string[]) => void
export function HomeMenu({ t, has, show }: Props & { show: (v: Panel) => void }) {
  const buttons = [
    ['get_rooms', House, t('房间', 'Rooms')],
    ['device_preferences', Star, t('收藏与分组', 'Favorites & groups')],
    ['health_check', Activity, t('健康检查', 'Health')],
    ['get_data_sources', Network, t('本地连接', 'Local routes')],
    ['climate', Snowflake, t('中央空调', 'Central AC')],
  ] as const
  return (
    <div className="home-menu">
      {buttons.map(
        ([name, Icon, label]) =>
          has(name) && (
            <Button key={name} size="sm" variant="outline" onClick={() => show(name)}>
              <Icon />
              {label}
            </Button>
          ),
      )}
    </div>
  )
}

// Only mounted by an explicit, visible page selection. No timer, focus
// listener or subscription can turn a hidden window into a background scan.
function Read({
  t,
  name,
  args = {},
  children,
}: {
  t: Text
  name: string
  args?: Data
  children: (v: Data) => ReactNode
}) {
  const [result, set] = useState<Data>()
  const [error, fail] = useState('')
  const [version, refresh] = useState(0)
  const key = JSON.stringify(args)
  useEffect(() => {
    let live = true
    set(undefined)
    fail('')
    void Promise.resolve().then(async () => {
      if (!live) return
      try {
        if (document.hidden) throw Error('unavailable')
        const data = await native.read(name, JSON.parse(key))
        if (live) set(object(data))
      } catch (e) {
        if (live) fail(errorLabel(t, e))
      }
    })
    return () => {
      live = false
    }
  }, [key, name, version, t])
  if (!error && !result)
    return (
      <p role="status" className="subtle">
        {t('正在读取…', 'Loading…')}
      </p>
    )
  return (
    <div className="home-content">
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
      {result?.complete === false && (
        <p className="warning">
          {t('仅显示已获取的数据，未读到的部分无法判断。', 'Partial data. Missing values are unknown.')}
        </p>
      )}
      {result && children(result)}
      <Button variant="ghost" size="sm" onClick={() => refresh((v) => v + 1)}>
        <RefreshCw />
        {t('重新读取', 'Read again')}
      </Button>
    </div>
  )
}

function Values({ t, data }: { t: Text; data: Data }) {
  const devices = rows(data.devices)
  const points = devices.flatMap((d) => rows(d.properties))
  return (
    <>
      {devices.map((d, i) =>
        d.error ? (
          <p className="warning" key={i}>
            {issueName(d.error, t)}
          </p>
        ) : null,
      )}
      <Table
        t={t}
        headers={[t('属性', 'Property'), t('读数', 'Value'), t('来源', 'Source'), t('时间', 'Time')]}
        items={points.map((p) => [
          [nameFor(p, t), property(p)].filter(Boolean).join(' · '),
          p.error ? issueName(p.error, t) : reading(p, t),
          route(p.source, t),
          timestamp(p.observedAt ?? p.readAt, t),
        ])}
      />
    </>
  )
}
function History({ did, t }: { did: string; t: Text }) {
  const [minutes, period] = useState(1440)
  return (
    <>
      <Period t={t} minutes={minutes} change={period} />
      <Read name="get_history" args={{ did, minutes, limit: 500 }} t={t}>
        {(v) => <HistoryReport data={v} t={t} />}
      </Read>
    </>
  )
}
function Compare({ t, target }: { t: Text; target: Data }) {
  const [first, save] = useState<Data>()
  const [changes, compare] = useState<Data>()
  const [error, fail] = useState('')
  const [busy, wait] = useState(false)
  const alive = useRef(true)
  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
    }
  }, [])
  async function capture() {
    if (busy) return
    wait(true)
    fail('')
    compare(undefined)
    try {
      const next = await native.read('snapshot', { ...target, allowHa: false, maxAgeSeconds: 0 })
      if (!text(next.snapshotId)) throw Error('invalid_response')
      if (!alive.current || document.hidden) return
      if (!first) {
        save(next)
        return
      }
      compare(
        await native.read('compare_snapshot', {
          before: first.snapshotId,
          after: next.snapshotId,
          onlyChanges: true,
        }),
      )
    } catch (e) {
      fail(errorLabel(t, e))
    } finally {
      wait(false)
    }
  }
  return (
    <div className="home-content">
      <p className="subtle">
        {t(
          '先记录一次状态，稍后再读一次。离开此页后重新开始。',
          'Capture a baseline, then read again. Leaving this view clears the selection.',
        )}
      </p>
      <div className="home-menu">
        <Button disabled={busy} onClick={capture}>
          <ArrowRightLeft />
          {busy
            ? t('正在读取…', 'Reading…')
            : first
              ? t('再次读取并比较', 'Read and compare')
              : t('记录当前状态', 'Capture baseline')}
        </Button>
        {first && (
          <Button
            disabled={busy}
            variant="outline"
            onClick={() => {
              save(undefined)
              compare(undefined)
              fail('')
            }}
          >
            {t('重新开始', 'Start over')}
          </Button>
        )}
      </div>
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
      {first && (
        <p>
          {t('基准时间', 'Baseline')} · {timestamp(first.readAt, t)}
        </p>
      )}
      {(first?.complete === false || changes?.complete === false) && (
        <p className="warning">{t('部分状态无法比较。', 'Some values cannot be compared.')}</p>
      )}
      {changes ? (
        <>
          <p>
            {t('已变化', 'Changed')} {text(changes.changed)} · {t('未变化', 'Unchanged')}{' '}
            {text(changes.unchanged)} · {t('缺少数据', 'Unavailable')} {text(changes.unavailable)}
          </p>
          <Table
            t={t}
            headers={[t('对象', 'Item'), t('之前', 'Before'), t('现在', 'After'), t('状态', 'Status')]}
            items={rows(changes.changes).map((r) => [
              [text(r.did ?? r.variable ?? r.name), property(r)].join(' '),
              reading(object(r.before), t),
              reading(object(r.after), t),
              text(r.status),
            ])}
          />
        </>
      ) : (
        first && <Values data={first} t={t} />
      )}
    </div>
  )
}
function Health({ t, data }: { t: Text; data: Data }) {
  const summary = object(data.summary)
  const reasons: Record<string, string> = {
    ...healthReasons(t),
    removable: t('拔下或停用时不提醒', 'No alert when unplugged or switched off'),
    metered_plug: t('拔下时不提醒，接通后仍记录用电', 'No unplug alerts. Metering resumes when connected.'),
    local_unreachable: t('中枢读不到，请以米家 App 为准', 'Not visible to the hub. Check Xiaomi Home.'),
  }
  const exceptions = rows(data.exceptions)
  const exempt = new Set(exceptions.map((r) => text(r.did)).filter(Boolean))
  return (
    <>
      <p>
        {text(summary.deviceCount)} {t('台设备', 'devices')} · {text(summary.graphCount)}{' '}
        {t('条规则', 'rules')} · {text(summary.affectedGraphs) || '—'} {t('条需核对', 'to check')}
      </p>
      <Table
        t={t}
        headers={[t('设备', 'Device'), t('状态', 'Status'), t('相关规则', 'Related rules')]}
        items={rows(data.devices).flatMap((d) => {
          const ignored = exempt.has(text(d.did))
          const codes = [d.status, ...(Array.isArray(d.issues) ? d.issues : [])]
            .filter(Boolean)
            .filter((c) => !ignored || !['offline', 'device_offline', 'hub_offline_exception'].includes(c))
          if (ignored && !codes.length) return []
          return [[
            text(d.name) || text(d.did),
            Array.from(new Set(codes.map((code) => issueName(code, t)))).join(' · '),
            rows(d.graphs).map((r) => text(r.name) || text(r.id)).join(', '),
          ]]
        })}
      />
      {rows(data.graphs).length > 0 && (
        <Table
          t={t}
          headers={[t('规则', 'Rule'), t('检查项', 'Issues')]}
          items={rows(data.graphs).map((g) => [
            text(g.name) || text(g.id),
            rows(g.issues)
              .map((r) => issueName(r.type, t))
              .join(', '),
          ])}
        />
      )}
      {exceptions.length > 0 && (
        <Table
          t={t}
          headers={[t('不计入离线故障', 'Excluded from offline alerts'), t('说明', 'Details')]}
          items={exceptions.map((r) => [
            text(r.name) || text(r.did),
            r.kind === 'local_unreachable' && text(r.model).includes('.printer.')
              ? t('中枢读不到，打印机可能在休眠。请以米家 App 为准。', 'The printer may be asleep. Check Xiaomi Home.')
              : Object.hasOwn(reasons, text(r.kind))
                ? reasons[text(r.kind)]
                : t('已设为例外', 'Excluded'),
          ])}
        />
      )}
    </>
  )
}
export function LocalStatus({ data, t }: { data: Data; t: Text }) {
  const hub = object(data.nativeHub)
  const when = (stamp: unknown) =>
    typeof stamp === 'number' && stamp > 0 ? timestamp(stamp < 1e12 ? stamp * 1000 : stamp, t) : '—'
  const phases: Record<string, string> = {
    standby: t('已开启', 'Enabled'),
    due: t('进入续签期', 'Due'),
    renewed: t('已续签', 'Renewed'),
    renewal_failed: t('续签失败，稍后自动重试', 'Failed, retry scheduled'),
    off: t('未开启', 'Off'),
    checking: t('检查中', 'Checking'),
  }
  const provider =
    hub.renewalProvider === 'ha_adapter'
      ? t('经 Home Assistant 续签', 'Via Home Assistant')
      : hub.renewalProvider === 'direct'
        ? t('独立续签', 'Direct issuer')
        : ''
  const phase = text(hub.renewal)
  return (
    <>
      <div className="home-row">
        <strong>{t('本地中枢', 'Local hub')}</strong>
        <span>
          {data.hubConnected === true
            ? t('已连接', 'Connected')
            : data.hubConnected === false
              ? t('未连接', 'Disconnected')
              : t('未上报', 'Unknown')}
        </span>
      </div>
      {data.vrfTransport === 'native_miio' && (
        <div className="home-row">
          <strong>{t('中央空调', 'Central AC')}</strong>
          <span>{t('已配置 VRF 二级网关直连', 'Direct VRF route configured')}</span>
        </div>
      )}
      {!!Object.keys(hub).length && (
        <>
          <div className="home-row">
            <strong>{t('中枢证书有效期至', 'Certificate expires')}</strong>
            <span>{when(hub.certificateExpiresAt)}</span>
          </div>
          <div className="home-row">
            <strong>{t('自动续签', 'Auto renewal')}</strong>
            <span>
              {[provider, Object.hasOwn(phases, phase) ? phases[phase] : t('暂无状态', 'Unknown')]
                .filter(Boolean)
                .join(' · ')}
            </span>
          </div>
          {hub.renewalProvider !== 'direct' && hub.directCandidate != null && (
            <small>
              {hub.directCandidate === 'configured'
                ? t('独立续签配置已就绪，签发权限尚未验证。', 'Direct renewal configured. Issuing permission is unverified.')
                : t('独立续签配置未通过检查，当前续签方式不变。', 'Invalid direct renewal settings. Current issuer unchanged.')}
            </small>
          )}
          {hub.nextRenewalCheckAt != null && (
            <small>
              {t('下次检查 ', 'Next check ')}
              {when(hub.nextRenewalCheckAt)}
            </small>
          )}
          {typeof hub.expectedSubscriptions === 'number' && (
            <div className="home-row">
              <strong>{t('已订阅设备信号', 'Signal subscriptions')}</strong>
              {text(hub.signalSubscriptions)} / {text(hub.expectedSubscriptions)}
            </div>
          )}
        </>
      )}
    </>
  )
}

function Overview({ name, data, t, filter }: { name: Panel; data: Data; t: Text; filter: Filter }) {
  if (name === 'device_preferences') {
    const prefs = Object.entries(object(data.devices))
    const favorites = prefs.filter(([, v]) => object(v).favorite === true).map(([id]) => id)
    const groups = Object.entries(object(data.groups)).flatMap(([label, entry]) => {
      const ids = object(entry).dids
      return Array.isArray(ids) ? [{ label, ids: ids.map(text) }] : []
    })
    const list = [{ label: t('收藏', 'Favorites'), ids: favorites }, ...groups]
    return (
      <>
        <div className="home-menu">
          {list.map(({ label, ids }, i) => (
            <Button key={i} variant="outline" disabled={!ids.length} onClick={() => filter(label, ids)}>
              {label} · {ids.length}
            </Button>
          ))}
        </div>
        <p className="subtle">
          {t(
            '打开设备的「偏好」可以收藏或设置别名。这里只列出固定分组。',
            'Set favorites and aliases in device preferences. Only static groups appear here.',
          )}
        </p>
        <Table
          t={t}
          headers={[t('别名', 'Aliases'), t('设备编号', 'Device ID')]}
          items={prefs.flatMap(([id, v]) => {
            const a = object(v).aliases
            return Array.isArray(a) && a.length
              ? [
                  [
                    <button className="home-link" onClick={() => filter(a.map(text).join(', '), [id])}>
                      {a.map(text).join(', ')}
                    </button>,
                    id,
                  ],
                ]
              : []
          })}
        />
      </>
    )
  }
  if (name === 'get_rooms')
    return (
      <Table
        t={t}
        headers={[
          t('房间', 'Room'),
          t('设备', 'Devices'),
          t('在线', 'Online'),
          t('中枢不可达', 'Unreachable'),
          t('未报告', 'Unknown'),
        ]}
        items={rows(data.rooms).map((r) => [
          <button className="home-link" onClick={() => filter(text(r.name))}>
            {text(r.name)}
            <ChevronRight size={13} />
          </button>,
          text(r.count),
          text(r.online),
          text(r.offline),
          text(r.unreported),
        ])}
      />
    )
  if (name === 'health_check') return <Health data={data} t={t} />
  return (
    <>
      <LocalStatus data={data} t={t} />
      <p>
        {t('可直读', 'Direct reads')} {text(data.localReadDevices)} · {t('支持推送', 'Event sources')}{' '}
        {text(data.localPushDevices)}
      </p>
      <p className="subtle">
        {t('可用通道不代表设备已返回读数。', 'Available routes do not guarantee a reading.')}
      </p>
      <Table
        t={t}
        headers={[
          t('设备', 'Device'),
          t('中枢直读', 'Hub read'),
          t('事件推送', 'Events'),
          t('连接方式', 'Route'),
        ]}
        items={rows(data.devices).map((d) => [
          text(d.name) || text(d.did),
          d.hubRead === true ? '✓' : '—',
          d.hubPush === true ? '✓' : '—',
          route(d.route, t),
        ])}
      />
    </>
  )
}
type PropsSheet = Props & {
  close: () => void
  device?: Device
  rule?: Rule
  panel?: Panel
  filter: Filter
  children?: ReactNode
}
export function HomeSheet({ t, has, close, device: d, rule, panel, children, filter }: PropsSheet) {
  const [tab, select] = useState(panel ?? (d ? 'cards' : has('trace') ? 'trace' : 'compare'))
  const [locked, lock] = useState(false)
  const did = d?.did ?? ''
  const model = d?.model || ''
  const product = useProducts([model]).get(model)
  const calibration = isCamera3Pro(d?.model)
  const camera =
    !!d && /camera|摄像/i.test([deviceType(d.urn, product), d.model, d.modelName, d.name].join(' '))
  const compare = has('snapshot') && has('compare_snapshot')
  const tabs = d
    ? [
        ['cards', t('原生卡片', 'Cards')],
        ['get_properties', t('读数', 'Readings')],
        ['get_history', t('历史', 'History')],
        ['compare', t('状态对比', 'Compare')],
        ['query_rules', t('关联规则', 'Rules')],
        ['control_capabilities', t('控制', 'Controls')],
        ['camera', calibration ? t('云台与校准', 'Camera') : t('云台', 'Camera')],
        ['device_preferences', t('偏好', 'Preferences')],
      ]
    : [
        ['trace', t('执行追踪', 'Trace')],
        ['compare', t('状态对比', 'Compare')],
      ]
  const titles = {
    get_rooms: t('房间', 'Rooms'),
    device_preferences: t('收藏与分组', 'Favorites & groups'),
    health_check: t('健康检查', 'Health check'),
    get_data_sources: t('本地连接', 'Local routes'),
    climate: t('中央空调', 'Central AC'),
  }
  const title = panel ? titles[panel] : d?.name || rule?.name || did || rule?.id || ''
  return (
    <Sheet
      wide
      icon={d && <DeviceArt name={d.name} model={d.model} urn={d.urn} icon={d.icon} size={60} />}
      title={title}
      description={
        panel
          ? t('打开时读取最新状态。', 'Loaded when you open this view.')
          : d
            ? [d.roomName, productLabel(product, t, d.urn) || d.modelName, d.model, did]
                .filter(Boolean)
                .join(' · ')
            : (rule?.id ?? '')
      }
      close={() => {
        if (!locked) close()
      }}
    >
      {!panel && (
        <div className="home-tabs">
          {tabs
            .filter(
              ([id]) =>
                id === 'cards' ||
                (id === 'camera'
                  ? calibration || (camera && ['camera_ptz', 'camera_presets'].some(has))
                  : id === 'compare'
                    ? compare
                    : has(id)),
            )
            .map(([id, title]) => (
              <button key={id} disabled={locked} aria-pressed={tab === id} onClick={() => select(id)}>
                {title}
              </button>
            ))}
        </div>
      )}
      <Review key={tab} t={t} lock={lock}>
        {(preview) => (
          <>
            {tab === 'cards' && children}
            {panel && (
              <Read name={panel} t={t} args={panel === 'device_preferences' ? { action: 'list' } : {}}>
                {(v) =>
                  panel === 'climate' ? (
                    <Climate t={t} data={v} preview={preview} />
                  ) : (
                    <Overview name={panel} data={v} t={t} filter={filter} />
                  )
                }
              </Read>
            )}
            {tab === 'get_properties' && (
              <Read
                name={tab}
                args={{ device: did, allProperties: true, allowHa: false, maxAgeSeconds: 0 }}
                t={t}
              >
                {(v) => <Values t={t} data={v} />}
              </Read>
            )}
            {tab === 'get_history' && <History t={t} did={did} />}
            {tab === 'compare' && (
              <Compare t={t} target={d ? { device: did, allProperties: true } : { id: rule?.id }} />
            )}
            {tab === 'query_rules' && (
              <Read t={t} name={tab} args={{ device: did }}>
                {(v) => (
                  <>
                    {rows(v.unreadableGraphs).length > 0 && (
                      <p className="warning">{t('部分规则不可读。', 'Some rules could not be read.')}</p>
                    )}
                    <Table
                      t={t}
                      headers={[t('自动化', 'Automation'), t('引用位置', 'References')]}
                      items={rows(v.hits).map((h) => [
                        text(h.name) || text(h.graphId),
                        <span className="whitespace-pre-wrap">{text(h.lines)}</span>,
                      ])}
                    />
                  </>
                )}
              </Read>
            )}
            {tab === 'trace' && rule && <Trace t={t} rule={rule} />}
            {tab === 'control_capabilities' && d && (
              <Read t={t} name={tab} args={{ device: did }}>
                {(v) => <Controls t={t} device={d} data={v} preview={has('control') ? preview : undefined} />}
              </Read>
            )}
            {tab === 'device_preferences' && d && (
              <Read t={t} name={tab} args={{ action: 'list' }}>
                {(v) => <Preferences t={t} device={d} data={v} preview={preview} />}
              </Read>
            )}
            {tab === 'camera' && d && <Camera t={t} device={d} preview={preview} has={has} />}
          </>
        )}
      </Review>
    </Sheet>
  )
}
