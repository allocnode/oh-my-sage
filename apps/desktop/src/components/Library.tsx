import { useEffect, useState } from 'react'
import { Cable, Server, Blocks, Search, RefreshCw, ArrowUpRight, ChevronRight, PlugZap } from 'lucide-react'
import { toast } from 'sonner'
import { Switch } from './ui/switch'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { HomeMenu, HomeSheet, type Panel } from './Home'
import { autoLoginRunning, savedKey, setupKey } from './Welcome'
import { native } from '@/lib/native'
import {
  draftFrom,
  evidenceFrom,
  errorLabel,
  type Agents,
  type Service,
  type Draft,
  type Device,
  type Rule,
  type Text,
} from '@/lib/model'

export function serviceName(t: Text, s: Service) {
  if (s.mode === 'offline') return t('开始连接米家', 'Connect Xiaomi Home')
  if (s.unavailable) return t('暂时无法连接', 'Connection lost')
  if (!s.connected)
    return autoLoginRunning(s) ? t('正在连接中枢', 'Reconnecting') : t('登录米家', 'Sign in to Xiaomi')
  if (!s.responsive) return t('中枢未响应', 'Hub unavailable')
  return s.mode === 'local'
    ? t('本机 · 已连接', 'Local · Connected')
    : t('家庭服务 · 已连接', 'Home · Connected')
}
export function Connections({
  t,
  s,
  update,
  locked,
  setup,
  model,
}: {
  t: Text
  s: Service
  update: (v: Service) => void
  locked: boolean
  setup: () => void
  model: () => void
}) {
  const [agents, show] = useState<Agents>()
  const [busy, wait] = useState(false)
  const [startup, boot] = useState(false)
  const [code, setCode] = useState('')
  const [saved, remember] = useState(localStorage.getItem(setupKey) === 'nas')
  const detect = () => {
    native
      .agents()
      .then(show)
      .catch(() => {})
  }
  useEffect(() => {
    detect()
    void native
      .startup()
      .then(boot)
      .catch(() => {})
  }, [])
  const local = s.mode === 'local'
  async function action(f: () => Promise<void>) {
    wait(true)
    try {
      await f()
    } catch {
      toast.error(t('没有完成，请检查连接与权限。', 'Check connection and permissions.'))
    } finally {
      wait(false)
    }
  }
  return (
    <div className="page slim">
      <h1>{t('服务与 Agent', 'Services & agents')}</h1>
      <fieldset className="settings stack" disabled={locked || busy}>
        <h2>
          <PlugZap />
          {serviceName(t, s)}
        </h2>
        {s.mode === 'offline' ? (
          <>
            <div className="subtle">
              {t(
                '在电脑上运行，或连接到 NAS。引导会帮你完成安装和登录。',
                'Run locally or on your NAS. The guide covers installation and sign-in.',
              )}
            </div>
            <Button onClick={setup}>{t('开始设置', 'Start setup')}</Button>
          </>
        ) : (
          <>
            <div className="subtle">
              {local
                ? t(
                    '在本机运行。关闭窗口后可从系统托盘重新打开，退出应用将停止本机服务。',
                    'Running on this computer. Use the tray to reopen or quit the local service.',
                  )
                : t(
                    '服务在另一台设备上运行。断开此电脑不会退出共享账号。',
                    'Disconnecting this computer leaves the other device signed in.',
                  )}
            </div>
            {s.autoLogin === 'pending' && s.retryAfterSeconds != null && (
              <p>
                {t(
                  '预计 ' + s.retryAfterSeconds + ' 秒后重试',
                  'Retry in ' + s.retryAfterSeconds + ' seconds',
                )}
              </p>
            )}
            {local ? (
              <label className="toggle">
                {t('登录电脑后自动启动', 'Launch at sign-in')}
                <Switch
                  checked={startup}
                  onCheckedChange={(enabled) => action(async () => boot(await native.startup(enabled)))}
                />
              </label>
            ) : (
              <>
                <label className="toggle">
                  {t('用系统凭据库记住连接', 'Remember connection')}
                  <Switch
                    checked={saved}
                    onCheckedChange={(v) =>
                      action(async () => {
                        if (v) await native.remember()
                        else await native.forget()
                        remember(v)
                        if (v) localStorage.setItem(savedKey, s.platform ?? 'yes')
                        else localStorage.removeItem(savedKey)
                        localStorage.setItem(setupKey, v ? 'nas' : 'later')
                      })
                    }
                  />
                </label>
                <Button
                  variant="outline"
                  onClick={() =>
                    action(async () => {
                      const invite = await native.login('invite')
                      if (!invite.code) throw Error()
                      setCode(invite.code)
                      setTimeout(() => setCode(''), 300000)
                    })
                  }
                >
                  {t('配对新电脑', 'Pair another computer')}
                </Button>
                {code && (
                  <div className="details">
                    {s.endpoint}
                    <code>{code}</code>
                    <small>{t('5 分钟内有效，只能使用一次。', 'Valid once for five minutes.')}</small>
                  </div>
                )}
              </>
            )}
            <details>
              <summary>{t('连接详情', 'Connection details')}</summary>
              <p className="mono">
                {s.endpoint} {s.latencyMs != null && ' · ' + s.latencyMs + ' ms'}
              </p>
            </details>
            <div className="controls">
              <Button
                variant="outline"
                onClick={() =>
                  action(async () => {
                    const next = await native.disconnect()
                    localStorage.setItem(setupKey, 'later')
                    update(next)
                    setCode('')
                  })
                }
              >
                {local ? t('停止本机服务', 'Stop local service') : t('断开此电脑', 'Disconnect')}
              </Button>
              <Button
                variant="outline"
                onClick={() =>
                  action(async () => {
                    try {
                      update(await native.status())
                    } catch (e) {
                      update({ ...s, unavailable: true, responsive: false })
                      throw e
                    }
                  })
                }
              >
                <RefreshCw />
                {t('检查连接', 'Check status')}
              </Button>
              {(!s.connected || !s.responsive) && !autoLoginRunning(s) && (
                <Button onClick={setup}>{t('登录米家', 'Sign in')}</Button>
              )}
            </div>
          </>
        )}
      </fieldset>
      <section className="settings stack">
        <h2>
          <Blocks />
          {t('这台电脑上的助手', 'Assistants on this computer')}
          <span className="spacer" />
          <Button variant="ghost" size="sm" onClick={detect}>
            <RefreshCw />
            {t('重新检测', 'Check again')}
          </Button>
        </h2>
        {agents?.agents.map((a) => (
          <div key={a.id} className="tool-row">
            <b>{{ codex: 'Codex', opencode: 'OpenCode', claude: 'Claude Code' }[a.id] ?? a.id}</b>
            <span>
              {a.callable
                ? t('可以调用', 'Available')
                : a.installed
                  ? t('已安装，未找到兼容入口', 'No compatible entry point')
                  : t('未发现', 'Not found')}
            </span>
            {a.skill && <span className="tag">Skill</span>}
          </div>
        ))}
        <p className="subtle">
          {t(
            '检测到程序后，实际可用的模型取决于该助手的登录状态和权限。',
            'Available models depend on each assistant’s sign-in and access.',
          )}
        </p>
        <Button variant="outline" disabled={locked} onClick={model}>
          {t('选择助手或模型', 'Choose an assistant or model')}
        </Button>
      </section>
    </div>
  )
}

export function Library({
  devices,
  t,
  connected,
  connect,
  open,
}: {
  devices: boolean
  t: Text
  connected: boolean
  connect: () => void
  open: (d: Draft) => void
}) {
  const [rows, setRows] = useState<(Rule | Device)[]>([])
  const [error, fail] = useState('')
  const [query, search] = useState('')
  const [busy, wait] = useState(false)
  const [tick, set] = useState(0)
  const [selected, select] = useState<{ d: Device; error?: string } & ReturnType<typeof evidenceFrom>>()
  const [panel, show] = useState<Panel>()
  const [rule, trace] = useState<Rule>()
  const [scope, filter] = useState<{ label: string; ids?: string[] }>()
  const [features, enable] = useState<string[]>([])
  const has = (name: string) => features.includes('mijia_' + name)
  const roomName = (d: Device) => d.roomName || '未分组'
  useEffect(() => {
    if (!connected || document.hidden) return
    let active = true
    wait(true)
    fail('')
    void native
      .features?.()
      .then((data) => {
        if (active) enable(data)
      })
      .catch(() => {
        if (active) enable([])
      })
    const request = devices ? native.devices().then((v) => v.devices) : native.rules().then((v) => v.graphs)
    request
      .then((v) => {
        if (active) setRows(v)
      })
      .catch((e) => {
        if (active) fail(errorLabel(t, e))
      })
      .finally(() => {
        if (active) wait(false)
      })
    return () => {
      active = false
    }
  }, [tick, connected, devices, t])
  const matches = rows.filter(
    (r) =>
      (!scope || ('did' in r && (scope.ids ? scope.ids.includes(r.did) : roomName(r) === scope.label))) &&
      Object.values(r).join(' ').toLowerCase().includes(query.trim().toLowerCase()),
  )
  const [pending, setPending] = useState(false)
  const [guard] = useState(() => ({ active: true }))
  useEffect(() => {
    guard.active = true
    return () => {
      guard.active = false
    }
  }, [guard])
  async function inspect(row: Rule | Device) {
    setPending(true)
    try {
      if ('did' in row) {
        select({ d: row, items: [], complete: true })
        const data = evidenceFrom(await native.device(row.did))
        if (guard.active) select((v) => (v?.d.did === row.did ? { d: row, ...data } : v))
      } else {
        const d = draftFrom(await native.graph(row.id), row.name)
        if (guard.active) open(d)
      }
    } catch (e) {
      if ('did' in row) select((v) => (v?.d.did === row.did ? { ...v, error: errorLabel(t, e) } : v))
      else toast.error(errorLabel(t, e))
    } finally {
      setPending(false)
    }
  }
  const title = devices ? t('设备', 'Devices') : t('自动化', 'Automations')
  return (
    <div className="page">
      <h1>{title}</h1>
      <p className="subtle">
        {devices
          ? t('查看设备支持的属性、事件和原生卡片。', 'Inspect device properties, events and native cards.')
          : t('选择一条规则，在本机预演修改效果。', 'Select a rule to test changes locally.')}
      </p>
      {!connected ? (
        <div className="empty-state">
          <Cable />
          <h2>{t('连接中枢后查看', 'Connect to view your home')}</h2>
          <Button onClick={connect}>
            {t('连接已有服务', 'Connect to a service')}
            <ArrowUpRight />
          </Button>
        </div>
      ) : (
        <>
          {devices && <HomeMenu t={t} has={has} show={show} />}
          <div className="controls">
            <Search size={17} />
            <Input
              aria-label={t('搜索', 'Search')}
              placeholder={t('按名称或编号查找', 'Find by name or ID')}
              value={query}
              onChange={(e) => search(e.target.value)}
            />
            <span className="subtle">
              {matches.length} / {rows.length}
            </span>
            <Button disabled={busy} variant="outline" size="sm" onClick={() => set(tick + 1)}>
              <RefreshCw />
              {t('刷新', 'Refresh')}
            </Button>
            {scope && (
              <Button size="sm" variant="secondary" onClick={() => filter(undefined)}>
                {scope.label} ×
              </Button>
            )}
          </div>
          {error ? (
            <p role="alert" className="warning">
              {error}
            </p>
          ) : busy ? (
            <div className="empty">{t('读取中…', 'Loading…')}</div>
          ) : matches.length === 0 ? (
            <div className="empty">{t('没有找到匹配项', 'No matches')}</div>
          ) : (
            matches.map((row) => {
              const dev = 'did' in row
              const label = dev
                ? row.online == null
                  ? ''
                  : row.online
                    ? t('在线', 'Online')
                    : t('中枢不可达', 'Unreachable via hub')
                : row.enable
                  ? t('已启用', 'Enabled')
                  : t('已停用', 'Disabled')
              return (
                <div className="home-library-row" key={dev ? row.did : row.id}>
                  <button className="row-link" disabled={pending} onClick={() => inspect(row)}>
                    <span>
                      {row.name || t('未命名', 'Untitled')}
                      <small>
                        {dev
                          ? [row.roomName, row.modelName ?? row.model, row.did].filter(Boolean).join(' · ')
                          : row.id}
                      </small>
                    </span>
                    <span className="spacer" />
                    <span className="subtle">{label}</span>
                    <ChevronRight size={16} />
                  </button>
                  {!dev && (has('trace') || (has('snapshot') && has('compare_snapshot'))) && (
                    <Button variant="outline" size="sm" onClick={() => trace(row)}>
                      {has('trace') ? t('执行追踪', 'Trace') : t('状态对比', 'Compare')}
                    </Button>
                  )}
                </div>
              )
            })
          )}
        </>
      )}
      {connected && (panel || rule || selected) && (
        <HomeSheet
          t={t}
          device={selected?.d}
          has={has}
          rule={rule}
          panel={panel}
          close={() => {
            select(undefined)
            trace(undefined)
            show(undefined)
          }}
          filter={(label, ids) => {
            filter({ label, ids })
            search('')
            show(undefined)
          }}
        >
          {selected &&
            (pending ? (
              <p role="status">{t('正在核对原生卡片…', 'Checking cards…')}</p>
            ) : selected.error ? (
              <p role="alert" className="warning">
                {selected.error}
              </p>
            ) : (
              <>
                <p className="subtle">
                  {t(
                    '待核对的卡片仍需极客版确认。',
                    'Unconfirmed cards still need verification in Geek mode.',
                  )}
                </p>
                {!selected.complete && (
                  <p className="warning">
                    {t(
                      '部分规则未能核对，已有卡片的统计可能不完整。',
                      'Some rules could not be checked. Saved card counts may be incomplete.',
                    )}
                  </p>
                )}
                {selected.items.length === 0 ? (
                  <p className="subtle">
                    {t('服务没有返回此设备的接口信息。', 'No capabilities were returned for this device.')}
                  </p>
                ) : (
                  <div className="scroll">
                    <table>
                      <thead className="whitespace-nowrap">
                        <tr>
                          <th>ID</th>
                          <th>{t('接口', 'Capability')}</th>
                          <th>{t('原生卡片', 'Cards')}</th>
                          <th>{t('待核对', 'Unconfirmed')}</th>
                        </tr>
                      </thead>
                      <tbody>
                        {selected.items.map((e, i) => (
                          <tr key={i}>
                            <td className="whitespace-nowrap">
                              {e.piid != null
                                ? t('属性', 'Property')
                                : e.eiid != null
                                  ? t('事件', 'Event')
                                  : t('动作', 'Action')}{' '}
                              {e.siid}/{e.piid ?? e.eiid ?? e.aiid}
                            </td>
                            <td>
                              {e.desc ?? e.visibility}
                              {!!e.stored?.length && (
                                <div className="subtle">
                                  {t(
                                    '已保存 ' + e.stored.length + ' 张卡片',
                                    e.stored.length + ' saved card' + (e.stored.length === 1 ? '' : 's'),
                                  )}
                                </div>
                              )}
                            </td>
                            <td>{e.cards?.join(', ') || '—'}</td>
                            <td>{e.unconfirmedCards?.join(', ') || '—'}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </>
            ))}
        </HomeSheet>
      )}
    </div>
  )
}
