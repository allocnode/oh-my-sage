import { cardRole } from './DeviceCards'
import { hubDraft } from '@/lib/rehearsal'
import { RuleReview } from './RuleReview'
import { GeekStudio } from './GeekStudio'
import { Startup } from './Startup'
import { Table } from './Fields'
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs'
import { AppScenes, type SceneFile } from './AppScenes'
import { AgentIcon, agentName } from './AgentChooser'
import { useRef, useEffect, useState } from 'react'
import {
  Cable,
  Blocks,
  RotateCw,
  RefreshCw,
  ArrowUpRight,
  ChevronRight,
  PlugZap,
  Smartphone,
  Workflow,
} from 'lucide-react'
import { toast } from 'sonner'
import { Switch } from './ui/switch'
import { Button } from './ui/button'
import { DeviceGrid } from './DeviceGrid'
import { AutomationRow } from './RuleMark'
import { LibrarySearch } from './LibrarySearch'
import { HomeMenu, HomeSheet, type Panel } from './Home'
import { hubProblem, LoginDetails } from './LoginDetails'
import { autoLoginRunning, savedKey, setupKey } from './Welcome'
import { PairComputer } from './ServiceAccess'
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
  if (s.restoring) return t('正在恢复连接', 'Restoring connection')
  if (s.recovery === 'recovering') return t('本机服务正在恢复', 'Restarting local service')
  if (s.recovery === 'failed') return t('本机服务已停止', 'Local service stopped')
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
  const [saved, remember] = useState(localStorage.getItem(setupKey) === 'nas')
  const detection = useRef(0)
  const [detectFailed, setDetectFailed] = useState(false)
  const detect = () => {
    const request = ++detection.current
    setDetectFailed(false)
    native
      .agents()
      .then((v) => {
        if (request === detection.current) show(v)
      })
      .catch(() => {
        if (request === detection.current) setDetectFailed(true)
      })
  }
  useEffect(() => {
    detect()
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
    <div className="page connections">
      <h1>{t('服务与 Agent', 'Services & agents')}</h1>
      <fieldset className="settings stack" disabled={locked || busy}>
        <h2 className="connection-heading" data-ready={s.connected && s.responsive}>
          <i>
            <PlugZap />
          </i>
          {serviceName(t, s)}
        </h2>
        {s.restoring ? (
          <p role="status" className="subtle">
            {t(
              '正在后台连接，完成后会自动更新。',
              'Connecting in the background. This page will update automatically.',
            )}
          </p>
        ) : s.mode === 'offline' ? (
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
            {!s.recovery && (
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
            )}
            {s.recovery && (
              <div role="status" className={s.recovery === 'failed' ? 'warning' : 'subtle'}>
                {s.recovery === 'failed'
                  ? t(
                      '自动恢复未成功。请点「重新启动」再试一次。',
                      'Automatic recovery failed. Choose Restart to try again.',
                    )
                  : t(
                      '本机服务意外退出，正在尝试第 ' + s.attempt + ' 次恢复。',
                      'Local service stopped unexpectedly. Recovery attempt ' + s.attempt + '.',
                    )}
              </div>
            )}
            {!s.recovery && s.loginDiagnostic && !(s.connected && s.responsive) && (
              <div>
                <p>{hubProblem(s, t)}</p>
                <LoginDetails t={t} />
              </div>
            )}
            {!s.recovery && s.autoLogin === 'pending' && s.retryAfterSeconds != null && (
              <p>
                {t(
                  '预计 ' + s.retryAfterSeconds + ' 秒后重试',
                  'Retry in ' + s.retryAfterSeconds + ' seconds',
                )}
              </p>
            )}
            {local ? (
              <Startup t={t} />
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
                {s.endpoint && s.connected && s.responsive && !s.unavailable && (
                  <PairComputer key={s.endpoint} endpoint={s.endpoint} t={t} />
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
                  })
                }
              >
                {s.recovery === 'failed'
                  ? t('断开连接', 'Disconnect')
                  : local
                    ? t('停止本机服务', 'Stop local service')
                    : t('断开此电脑', 'Disconnect')}
              </Button>
              {local && s.managed && (
                <Button
                  variant={s.recovery === 'failed' ? 'default' : 'outline'}
                  disabled={s.recovery === 'recovering'}
                  onClick={() =>
                    action(async () => {
                      update(await native.restart())
                    })
                  }
                >
                  <RotateCw />
                  {t('重新启动', 'Restart')}
                </Button>
              )}
              {!s.recovery && (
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
              )}
              {!s.recovery && (!s.connected || !s.responsive) && !autoLoginRunning(s) && (
                <Button onClick={setup}>{t('登录米家', 'Sign in')}</Button>
              )}
            </div>
          </>
        )}
      </fieldset>
      <section data-od-id="desktop-assistants" className="settings stack">
        <h2>
          <Blocks />
          {t('这台电脑上的助手', 'Assistants on this computer')}
          <span className="spacer" />
          <Button variant="ghost" size="sm" onClick={detect}>
            <RefreshCw />
            {t('重新检测', 'Check again')}
          </Button>
        </h2>
        {detectFailed && (
          <p role="alert">{t('未能检测助手，请重新检测。', 'Agent detection failed. Retry scanning.')}</p>
        )}
        {agents?.agents.map((a) => (
          <div key={a.id} className="tool-row" data-ready={a.callable}>
            <AgentIcon id={a.id} />
            <b>{agentName(a.id)}</b>
            <span>
              {a.callable
                ? t('可以调用', 'Available')
                : a.installed
                  ? t('已安装，未找到兼容入口', 'No compatible entry point')
                  : t('未发现', 'Not found')}
            </span>
            {a.installed && a.skill && <span className="tag">Skill</span>}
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

type LibraryProps = {
  session?: string
  checkService?: () => void
  active?: boolean
  scenes?: React.RefObject<SceneFile | undefined>
  devices: boolean
  t: Text
  connected: boolean
  connect: () => void
  open: (d: Draft) => void
}

export function Library(props: LibraryProps) {
  const { t, devices, session } = props
  const [source, change] = useState('geek')
  // Keep unsaved canvas work during a missed heartbeat. A disconnected
  // profile clears its session and unmounts the editor.
  const [generation, reload] = useState(0)
  const studio = !!session && !devices
  const [file, store] = useState<SceneFile | undefined>(props.scenes?.current)
  function setFile(next?: SceneFile) {
    if (props.scenes) props.scenes.current = next
    store(next)
  }
  return (
    <div className={studio ? 'studio-library library-page' : 'page library-page'}>
      {!studio && <h1>{devices ? t('设备', 'Devices') : t('自动化', 'Automations')}</h1>}
      {devices ? (
        <HubList {...props} />
      ) : (
        <Tabs value={source} onValueChange={change} className="library-tabs">
          <TabsList aria-label={t('自动化来源', 'Automation source')}>
            <TabsTrigger value="geek">
              <Workflow />
              {t('米家极客版', 'Geek mode')}
            </TabsTrigger>
            <TabsTrigger value="app">
              <Smartphone />
              {t('手机米家 App', 'Xiaomi Home app')}
            </TabsTrigger>
            {studio && <TabsTrigger value="index">{t('规则清单', 'Rule list')}</TabsTrigger>}
          </TabsList>
          {studio ? (
            <>
              <TabsContent value="geek" forceMount className="studio-stage">
                <GeekStudio
                  key={generation}
                  session={session}
                  online={props.connected}
                  checkService={props.checkService}
                  t={t}
                  open={props.open}
                  fallback={() => change('index')}
                  visible={source === 'geek' && props.active !== false}
                />
              </TabsContent>
              <TabsContent value="index">
                <div className="page">
                  <HubList key={session} {...props} resetStudio={() => reload((n) => n + 1)} />
                </div>
              </TabsContent>
            </>
          ) : (
            <TabsContent value="geek">
              <HubList {...props} />
            </TabsContent>
          )}
          <TabsContent value="app">
            <div className={studio ? 'page' : undefined}>
              <AppScenes t={t} file={file} setFile={setFile} />
            </div>
          </TabsContent>
        </Tabs>
      )}
    </div>
  )
}

function HubList({
  devices,
  t,
  connected,
  connect,
  open,
  resetStudio,
}: LibraryProps & { resetStudio?: () => void }) {
  const [review, inspectRule] = useState<Rule | 'conflicts'>()
  const [rows, setRows] = useState<(Rule | Device)[]>([])
  const [error, fail] = useState('')
  const [query, search] = useState('')
  const [busy, wait] = useState(false)
  const [tick, set] = useState(0)
  const [selected, select] = useState<{ d: Device; error?: string } & ReturnType<typeof evidenceFrom>>()
  const [panel, show] = useState<Panel>()
  const [rule, trace] = useState<Rule>()
  const [state, setState] = useState<'all' | 'on' | 'off'>('all')
  const [scope, filter] = useState<{ label: string; ids?: string[] }>()
  const [features, enable] = useState<string[]>([])
  const has = (name: string) => features.includes('mijia_' + name)
  const roomName = (d: Device) => d.roomName || '未分组'
  useEffect(() => {
    if (!connected) return
    if (document.hidden) {
      const resume = () => {
        if (!document.hidden) set((v) => v + 1)
      }
      document.addEventListener('visibilitychange', resume)
      return () => document.removeEventListener('visibilitychange', resume)
    }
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
      (devices || state === 'all' || ('enable' in r && !!r.enable === (state === 'on'))) &&
      Object.values(r).join(' ').toLowerCase().includes(query.trim().toLowerCase()),
  )
  const [pending, setPending] = useState(false)
  const inspection = useRef(0)
  useEffect(() => {
    setPending(false)
    return () => {
      inspection.current++
    }
  }, [connected, devices])
  async function inspect(row: Rule | Device) {
    const request = ++inspection.current
    setPending(true)
    try {
      if ('did' in row) {
        select({ d: row, items: [], complete: true })
        const data = evidenceFrom(await native.device(row.did))
        if (request === inspection.current) select((v) => (v?.d.did === row.did ? { d: row, ...data } : v))
      } else {
        const d = draftFrom(await native.graph(row.id), row.name)
        if (request === inspection.current) open(hubDraft(d))
      }
    } catch (e) {
      if (request !== inspection.current) return
      if ('did' in row) select((v) => (v?.d.did === row.did ? { ...v, error: errorLabel(t, e) } : v))
      else toast.error(errorLabel(t, e))
    } finally {
      if (request === inspection.current) setPending(false)
    }
  }
  const refresh = (
    <Button disabled={busy} variant="outline" size="sm" onClick={() => set(tick + 1)}>
      <RefreshCw className={busy ? 'animate-spin' : ''} />
      {t('刷新', 'Refresh')}
    </Button>
  )
  const filters = [
    ['all', t('全部', 'All')],
    ['on', t('已启用', 'Enabled')],
    ['off', t('已停用', 'Disabled')],
  ] as const
  return (
    <>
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
          {devices ? (
            <>
              <HomeMenu t={t} has={has} show={show} />
              <DeviceGrid
                t={t}
                devices={matches.filter((r): r is Device => 'did' in r)}
                choose={inspect}
                disabled={pending || busy}
                empty={busy ? t('读取中…', 'Loading…') : t('没有找到匹配项', 'No matches')}
                tools={
                  <>
                    {scope && (
                      <Button size="sm" variant="secondary" onClick={() => filter(undefined)}>
                        {scope.label} ×
                      </Button>
                    )}
                    {refresh}
                  </>
                }
              />
              {error && (
                <p role="alert" className="warning">
                  {error}
                </p>
              )}
            </>
          ) : (
            <>
              <LibrarySearch t={t} query={query} search={search} matches={matches.length} total={rows.length}>
                <span className="spacer" />
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy || pending}
                  onClick={() => inspectRule('conflicts')}
                >
                  {t('检查冲突', 'Check conflicts')}
                </Button>
                {refresh}
              </LibrarySearch>
              {review && (
                <RuleReview
                  t={t}
                  target={review}
                  studio={!!resetStudio}
                  close={() => inspectRule(undefined)}
                  restored={() => {
                    inspectRule(undefined)
                    resetStudio?.()
                    set((v) => v + 1)
                    toast.success(t('已恢复这条自动化', 'Automation restored'))
                  }}
                  find={(id) => {
                    setState('all')
                    search(id)
                    inspectRule(undefined)
                  }}
                />
              )}
              <div className="home-tabs mb-3" role="group" aria-label={t('启用状态', 'Rule status')}>
                {filters.map(([key, label]) => (
                  <button key={key} aria-pressed={state === key} onClick={() => setState(key)}>
                    {label}
                  </button>
                ))}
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
                  if ('did' in row) return null
                  const name = row.name || t('未命名', 'Untitled')
                  return (
                    <AutomationRow
                      key={row.id}
                      name={name}
                      hint={name + ' · ' + row.id}
                      disabled={pending}
                      onOpen={() => inspect(row)}
                      status={
                        <>
                          <span className="rule-state" data-enabled={row.enable}>
                            {row.enable ? t('已启用', 'Enabled') : t('已停用', 'Disabled')}
                          </span>
                          <ChevronRight size={16} />
                        </>
                      }
                    >
                      <Button
                        className="rule-history"
                        variant="outline"
                        size="sm"
                        disabled={pending}
                        onClick={() => inspectRule(row)}
                      >
                        {t('历史版本', 'History')}
                      </Button>
                      {(has('trace') || (has('snapshot') && has('compare_snapshot'))) && (
                        <Button variant="outline" size="sm" disabled={pending} onClick={() => trace(row)}>
                          {has('trace') ? t('执行追踪', 'Trace') : t('状态对比', 'Compare')}
                        </Button>
                      )}
                    </AutomationRow>
                  )
                })
              )}
            </>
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
            inspection.current++
            setPending(false)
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
                <Table
                  t={t}
                  headers={[
                    'ID',
                    t('接口', 'Capability'),
                    t('原生卡片', 'Cards'),
                    t('待核对', 'Unconfirmed'),
                  ]}
                  empty={
                    <p className="subtle">
                      {t('服务没有返回此设备的接口信息。', 'No capabilities were returned for this device.')}
                    </p>
                  }
                  items={selected.items.map((e) => [
                    <span className="whitespace-nowrap">
                      {e.piid != null
                        ? t('属性', 'Property')
                        : e.eiid != null
                          ? t('事件', 'Event')
                          : t('动作', 'Action')}{' '}
                      {e.siid}/{e.piid ?? e.eiid ?? e.aiid}
                    </span>,
                    <>
                      {e.desc ?? e.visibility}
                      {!!e.stored?.length && (
                        <div className="subtle">
                          {t(
                            '已保存 ' + e.stored.length + ' 张卡片',
                            e.stored.length + ' saved card' + (e.stored.length === 1 ? '' : 's'),
                          )}
                        </div>
                      )}
                    </>,
                    e.cards?.map((id) => cardRole(id, t)).join('、'),
                    e.unconfirmedCards?.map((id) => cardRole(id, t)).join('、'),
                  ])}
                />
              </>
            ))}
        </HomeSheet>
      )}
    </>
  )
}
