import { useEffect, useState } from 'react'
import { Cable, Server, Blocks, Search, RefreshCw, ArrowUpRight, ChevronRight, PlugZap } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Sheet } from './Fields'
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
  if (s.mode === 'offline') return t('未连接服务', 'Not connected')
  if (s.unavailable) return t('服务无响应', 'Service unavailable')
  if (!s.connected && s.autoLogin === 'pending') return t('等待中枢登录', 'Waiting for hub login')
  if (!s.connected) return t('中枢未登录', 'Hub signed out')
  return s.responsive ? t('中枢已连接', 'Hub connected') : t('中枢无响应', 'Hub unavailable')
}
function loginStatus(t: Text, s: Service) {
  switch (s.autoLogin) {
    case 'active':
      return t('自动登录已启用', 'Automatic login active')
    case 'paused':
      return t('自动登录已暂停', 'Automatic login paused')
    case 'stopped':
      return t('自动登录已停止', 'Automatic login stopped')
    case 'pending':
      return s.retryAfterSeconds == null
        ? t('正在自动登录', 'Signing in automatically')
        : t('预计 ' + s.retryAfterSeconds + ' 秒后重试', 'Retry in about ' + s.retryAfterSeconds + ' s')
  }
}
export function Connections({
  t,
  s,
  update,
  locked,
}: {
  t: Text
  s: Service
  update: (v: Service) => void
  locked: boolean
}) {
  const [agents, show] = useState<Agents>()
  const [busy, setBusy] = useState(false)
  const [url, setUrl] = useState('')
  const [key, setKey] = useState('')
  const detect = () => {
    native
      .agents()
      .then(show)
      .catch(() => toast.error(t('无法检测本机工具', 'Could not detect local tools')))
  }
  useEffect(detect, [t])
  async function act(f: () => Promise<Service>) {
    setBusy(true)
    try {
      update(await f())
      setKey('')
      toast.dismiss('connection-error')
    } catch (e) {
      // Preserve the profile so a failed check can be retried or disconnected.
      if (f === native.status)
        update({ mode: s.mode, endpoint: s.endpoint, connected: false, responsive: false, unavailable: true })
      toast.error(errorLabel(t, e), { id: 'connection-error' })
    } finally {
      setBusy(false)
    }
  }
  return (
    <div className="page slim">
      <h1>{t('连接米家中枢', 'Connect your hub')}</h1>
      <p className="subtle">
        {t(
          '家里已有 Oh My Sage 服务，可以直接复用它的登录。',
          'Use an existing Oh My Sage service to reuse its hub login.',
        )}
      </p>
      <fieldset disabled={busy || locked} className="settings">
        {s.mode === 'offline' ? (
          <>
            <h2>
              <Cable />
              {t('连接已有服务', 'Existing service')}
            </h2>
            <form
              className="stack"
              onSubmit={(e) => {
                e.preventDefault()
                void act(() => native.connect(url.trim(), key))
              }}
            >
              <label>
                {t('服务地址', 'Service URL')}
                <Input
                  type="url"
                  required
                  placeholder="https://example.org/mcp"
                  value={url}
                  onChange={(e) => {
                    setUrl(e.target.value)
                    setKey('')
                  }}
                />
              </label>
              <label>
                {t('访问令牌（仅本次）', 'Access token for this session')}
                <Input
                  type="password"
                  autoComplete="off"
                  value={key}
                  onChange={(e) => setKey(e.target.value)}
                  placeholder={t('服务未设令牌时留空', 'Optional if the service allows it')}
                />
              </label>
              <div className="end">
                <Button disabled={!url.trim()}>
                  {busy ? t('正在连接…', 'Connecting…') : t('连接', 'Connect')}
                </Button>
              </div>
            </form>
            <hr />
            <h2>
              <Server />
              {t('临时本机服务', 'Temporary service')}
            </h2>
            <p className="subtle">
              {t(
                '只用于检查内置 MCP 能否启动。仅本机可访问，不登录中枢，退出应用即停止。',
                'Check that the bundled MCP server starts. Loopback only, no hub login. Stops on exit.',
              )}
            </p>
            <Button variant="outline" onClick={() => act(native.start)}>
              {t('在本机启动', 'Start locally')}
            </Button>
          </>
        ) : (
          <>
            <h2>
              <PlugZap />
              {serviceName(t, s)}
            </h2>
            <p className="mono">{s.endpoint}</p>
            <div className="subtle">
              {[
                s.mode === 'local' ? t('临时本机服务', 'Local session') : t('共享服务', 'Shared service'),
                s.latencyMs != null && s.latencyMs + ' ms',
                loginStatus(t, s),
              ]
                .filter(Boolean)
                .join(' · ')}
            </div>
            <div className="end">
              <Button variant="outline" onClick={() => act(native.disconnect)}>
                {s.mode === 'local' ? t('停止', 'Stop') : t('断开此客户端', 'Disconnect app')}
              </Button>
              <Button onClick={() => act(native.status)}>
                <RefreshCw />
                {t('检查连接', 'Check status')}
              </Button>
            </div>
          </>
        )}
        {locked && <p>{t('请先停止当前对话。', 'Stop the active response to change connections.')}</p>}
      </fieldset>
      <section className="settings">
        <h2>
          <Blocks />
          {t('本机工具', 'Local tools')}
          <span className="spacer" />
          <Button variant="ghost" size="sm" onClick={detect}>
            <RefreshCw />
            {t('重新检测', 'Check again')}
          </Button>
        </h2>
        <p className="subtle">
          {t(
            '只检查默认路径和命令行入口，保留现有 Agent 配置。',
            'Check standard paths and CLI availability. Agent settings stay unchanged.',
          )}
        </p>
        {agents && (
          <>
            {[...agents.agents, { id: 'Oh My Sage CLI', installed: agents.cli, skill: false }].map((a) => (
              <div className="tool-row" key={a.id}>
                <b>{{ codex: 'Codex', opencode: 'OpenCode' }[a.id] ?? a.id}</b>
                <span>{a.installed ? t('已检测到', 'Found') : t('未检测到', 'Not found')}</span>
                {a.skill && <span className="tag">Skill</span>}
              </div>
            ))}
          </>
        )}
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
  const [selected, select] = useState<{ d: Device } & ReturnType<typeof evidenceFrom>>()
  useEffect(() => {
    if (!connected) return
    let active = true
    wait(true)
    fail('')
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
  const matches = rows.filter((r) =>
    Object.values(r).join(' ').toLowerCase().includes(query.trim().toLowerCase()),
  )
  const [pending, setPending] = useState(false)
  const [guard] = useState(() => ({ active: true }))
  useEffect(
    () => () => {
      guard.active = false
    },
    [guard],
  )
  async function inspect(row: Rule | Device) {
    setPending(true)
    try {
      if ('did' in row) {
        const data = evidenceFrom(await native.device(row.did))
        if (guard.active) select({ d: row, ...data })
      } else {
        const d = draftFrom(await native.graph(row.id), row.name)
        if (guard.active) open(d)
      }
    } catch (e) {
      toast.error(errorLabel(t, e))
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
                <button
                  className="row-link"
                  key={dev ? row.did : row.id}
                  disabled={pending}
                  onClick={() => inspect(row)}
                >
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
              )
            })
          )}
        </>
      )}
      {selected && (
        <Sheet
          wide
          title={selected.d.name ?? selected.d.did}
          description={t(
            '待核对的卡片仍需极客版确认。',
            'Unconfirmed cards still need verification in Geek mode.',
          )}
          close={() => select(undefined)}
        >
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
        </Sheet>
      )}
    </div>
  )
}
