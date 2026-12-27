import { useEffect, useRef, useState } from 'react'
import { QRCodeSVG } from 'qrcode.react'
import {
  ArrowRight,
  ArrowLeft,
  Check,
  ChevronRight,
  Monitor,
  Server,
  RefreshCw,
  ScanLine,
  Smartphone,
  Plus,
  Loader2,
  House,
  Wifi,
  MessageCircle,
  KeyRound,
} from 'lucide-react'
import { motion } from 'motion/react'
import { toast } from 'sonner'
import { native } from '@/lib/native'
import type { Service, Text, Hub, Login } from '@/lib/model'
import type { Model } from './Chat'
import { AgentChooser, normalizeModel } from './AgentChooser'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Switch } from './ui/switch'
import { NasSetup } from './NasSetup'
import './welcome.css'

type Step = 'detect' | 'location' | 'pair' | 'nas' | 'signin' | 'choose' | 'bound' | 'assistant'
export const setupKey = 'sage.setup.v1'
export const savedKey = 'sage.remembered-service.v1'
async function savedService(): Promise<Service> {
  const s = await native.restore()
  const platform = localStorage.getItem(savedKey)
  return platform === 'fnos' || platform === 'synology' ? { ...s, platform } : s
}
export const assistantKey = 'sage.assistant.v1'
type Props = {
  t: Text
  service: Service
  config: Model
  update: (s: Service) => void
  done: (v?: Model) => void
  first: boolean
}
export function explain(e: unknown, t: Text) {
  const code = String(e instanceof Error ? e.message : e)
  const words: Record<string, string> = {
    invalid_endpoint: t('请使用完整的服务地址。', 'Enter the full service address.'),
    unavailable: t(
      '暂时连不上，请确认服务已启动，且在同一网络中。',
      'Check that the service is running on your network.',
    ),
    pair_rejected: t(
      '配对码无效、已用过或已过期。请从已配对的电脑生成新码。',
      'This code is invalid, used or expired. Generate a new one on a paired desktop.',
    ),
    credential_store: t(
      '无法打开系统凭据库，请解锁后重试。',
      'Unlock your system credential store and try again.',
    ),
    setup_unsupported: t(
      '这台服务没有登录向导。旧版本可以在原来的登录入口完成授权。',
      'This server has no sign-in wizard. Sign in through its original interface.',
    ),
    xiaomi_network: t(
      '运行服务的设备无法连接小米，请检查网络。',
      'The service cannot reach Xiaomi. Check its internet connection.',
    ),
    xiaomi_login: t(
      '小米没有确认这次登录，请重新获取二维码。',
      'Sign-in was not confirmed. Request a new code.',
    ),
    no_hub: t(
      '此账号未找到支持极客版的主中枢。请检查账号、地区和家庭。',
      'No supported hub. Check the account, region and home.',
    ),
    hub_unavailable: t(
      '中枢暂时离线。请确认它已联网并开启极客版。',
      'Check that the hub is online and Geek mode is enabled.',
    ),
    expired: t('本次登录已过期，重新获取即可。', 'Sign-in expired. Please try again.'),
    account_storage: t(
      '无法安全保存米家授权。请检查系统目录权限。',
      'Check the permissions for the account directory.',
    ),
    nas_invalid: t(
      '请检查局域网 IPv4 地址、用户名和端口。',
      'Check the private IPv4 address, username and port.',
    ),
    nas_ssh_missing: t(
      '这台电脑缺少 OpenSSH。可以改用导入 Compose 文件。',
      'Install OpenSSH or import a Compose file.',
    ),
    nas_ssh: t(
      '无法登录 NAS。请检查 SSH 是否开启、账号和端口是否正确。',
      'Check SSH access, username and port.',
    ),
    nas_host_key: t(
      '主机指纹未通过校验，请核对 NAS 身份。',
      'Verify the NAS host key before connecting again.',
    ),
    nas_no_docker: t(
      '请在 NAS 应用商店安装 Docker 或容器管理器。',
      'Install Docker or Container Manager on the NAS.',
    ),
    nas_no_compose: t(
      'NAS 缺少 Docker Compose。可以改用导入文件。',
      'Docker Compose was not found. Use file import instead.',
    ),
    nas_arch: t('目前支持 Linux x64 和 ARM64。', 'Linux x64 and ARM64 are supported.'),
    nas_docker_denied: t(
      '此账号无权管理 Docker。可改用手动导入，不需要提供管理员密码。',
      'This account cannot use Docker. Try manual import.',
    ),
    nas_pull: t(
      'NAS 无法下载镜像。检查网络，或先导入对应架构的离线镜像。',
      'Cannot download the image. Check connectivity or load the matching offline image.',
    ),
    invalid_model: t('请检查模型名称和接口地址。', 'Check the model and base URL.'),
    startup_failed: t(
      '无法设置登录后自动启动，请检查操作系统权限。',
      'Check permissions for launching at sign-in.',
    ),
  }
  return Object.hasOwn(words, code)
    ? words[code]
    : code.startsWith('nas_')
      ? t(
          '未完成安装。请先检查 NAS 是否已有新项目，避免重复安装。',
          'Check for a new NAS project before retrying installation.',
        )
      : t('此步骤未完成，请检查网络和配置后重试。', 'Check the network and settings and try again.')
}

function checked(v: Login) {
  if (['error', 'expired', 'cancelled'].includes(v.status)) throw Error(v.error || v.status)
  return v
}
export function Welcome({ t, service, config, update, done, first }: Props) {
  const [step, set] = useState<Step>('detect')
  const [servers, found] = useState<string[]>([])
  const [hosts, hostsFound] = useState<string[]>([])
  const [model, modelChange] = useState(config)
  const [busy, lock] = useState(false)
  const [error, fail] = useState('')
  const [endpoint, address] = useState('')
  const [code, key] = useState('')
  const [legacy, legacyMode] = useState(false)
  const [persist, remember] = useState(true)
  const [login, show] = useState<Login>()
  const [hubs, list] = useState<Hub[]>([])
  const [hub, select] = useState<Hub>()
  const [method, using] = useState<'sms' | 'qr'>('qr')
  const [remaining, tick] = useState(0)
  const [opening, auto] = useState(false)
  const [connecting, retry] = useState(false)
  const alive = useRef(true)
  const epoch = useRef(0)
  const pending = useRef('')
  const initial = useRef(true)
  const shift = (v: Step) => {
    fail('')
    set(v)
  }
  function stop() {
    epoch.current++
    if (pending.current) void native.login('cancel', pending.current).catch(() => {})
    pending.current = ''
    show(undefined)
    list([])
    select(undefined)
  }
  function leave(value?: Model) {
    stop()
    done(value)
  }
  async function execute(f: () => Promise<void>) {
    if (busy) return
    lock(true)
    fail('')
    try {
      await f()
    } catch (e) {
      if (alive.current) fail(explain(e, t))
    } finally {
      if (alive.current) lock(false)
    }
  }
  function work(f: () => Promise<void>) {
    void execute(f)
  }
  async function detect() {
    shift('detect')
    const saved = localStorage.getItem(setupKey)
    let problem = ''
    if (first && (saved === 'nas' || saved === 'local')) {
      try {
        const s = await (saved === 'local' ? native.setupLocal() : savedService())
        if (!alive.current) return
        if (saved === 'nas') localStorage.setItem(savedKey, s.platform ?? 'yes')
        update(s)
        if (s.connected && s.responsive) {
          done()
          return
        }
        if (s.autoLogin === 'pending' || s.autoLogin === 'active') {
          set('bound')
          return
        }
        set('signin')
        return
      } catch (e) {
        problem = explain(e, t)
      }
    } else if (!first && service.mode !== 'offline') {
      if (service.responsive && service.connected) {
        set('assistant')
        return
      }
      set('signin')
      return
    }
    try {
      const v = await native.discover()
      found(v.services)
      hostsFound(v.hosts)
    } catch {}
    if (alive.current) {
      set('location')
      fail(problem)
    }
  }
  useEffect(() => {
    alive.current = true
    if (initial.current) {
      initial.current = false
      void detect()
    }
    return () => {
      alive.current = false
      epoch.current++
      if (pending.current) void native.login('cancel', pending.current).catch(() => {})
    }
  }, [])
  useEffect(() => {
    if (!login?.qr || login.status !== 'pending') return
    const timer = setInterval(() => tick((v) => Math.max(0, v - 1)), 1000)
    return () => clearInterval(timer)
  }, [login])
  useEffect(() => {
    if (step !== 'bound' || busy || connecting || error) return
    let current = true
    const timer = setTimeout(
      async () => {
        try {
          const status = await native.status()
          if (!current) return
          update(status)
          if (status.connected && status.responsive) {
            if (first && localStorage.getItem(assistantKey)) done()
            else shift('assistant')
          } else if (status.autoLogin === 'paused') shift('signin')
        } catch {
          if (current) fail(explain('unavailable', t))
        }
      },
      Math.max(3, Math.min(60, service.retryAfterSeconds ?? 5)) * 1000,
    )
    return () => {
      current = false
      clearTimeout(timer)
    }
  }, [step, busy, connecting, service, error])
  async function connected(s: Service, save: boolean, restored = false) {
    modelChange((v) => ({ ...v, allowReads: false }))
    update(s)
    if (s.mode === 'local') {
      localStorage.setItem(setupKey, 'local')
    } else if (save) {
      try {
        if (!restored) await native.remember()
        localStorage.setItem(savedKey, s.platform ?? 'yes')
        localStorage.setItem(setupKey, 'nas')
      } catch {
        localStorage.setItem(setupKey, 'later')
        toast.warning(
          t(
            '本次已连接，系统凭据库不可用。请在服务页重试保存。',
            'Connected for now. Retry saving to the credential store under Services.',
          ),
        )
      }
    } else localStorage.setItem(setupKey, 'later')
    key('')
    if (s.connected && s.responsive) shift('assistant')
    else if (s.autoLogin === 'pending' || s.autoLogin === 'active') shift('bound')
    else shift('signin')
  }
  function pair(u: string) {
    address(u)
    key('')
    legacyMode(false)
    shift('pair')
  }
  function chooseMethod(mode: 'sms' | 'qr', link: string) {
    const n = epoch.current
    fail('')
    using(mode)
    if (mode === 'sms') {
      void native.xiaomi(link).catch(() => {
        if (epoch.current === n)
          fail(t('打开浏览器失败，请改用扫码。', 'Browser unavailable. Try the QR code.'))
      })
    }
  }
  function start(mode: 'sms' | 'qr') {
    stop()
    const n = epoch.current
    work(async () => {
      const v = checked(await native.login('begin'))
      if (epoch.current !== n || !alive.current) {
        if (v.attempt) void native.login('cancel', v.attempt)
        return
      }
      if (!v.attempt || !v.qr) throw Error('xiaomi_login')
      pending.current = v.attempt
      show(v)
      tick(v.expiresIn ?? 120)
      chooseMethod(mode, v.qr)
      void waitForChoice(n, v.attempt)
    })
  }
  async function waitForChoice(n: number, attempt: string) {
    try {
      const next = checked(await native.login('wait', attempt))
      if (epoch.current !== n || !alive.current) return
      const items = next.hubs ?? []
      if (!items.length) throw Error('no_hub')
      show(undefined)
      list(items)
      select(items.length === 1 && items[0].online ? items[0] : undefined)
      shift('choose')
    } catch (e) {
      if (n === epoch.current && alive.current) {
        show(undefined)
        fail(explain(e, t))
      }
    }
  }
  async function reconnect(restart: boolean) {
    retry(true)
    try {
      for (let i = 0; i < 12; i++) {
        if (!alive.current) return
        if (i > 0 || restart) await new Promise((r) => setTimeout(r, 1250))
        if (!alive.current) return
        try {
          const s = restart ? await native.reopen() : await native.status()
          restart = false
          update(s)
          if (s.connected && s.responsive) {
            shift('assistant')
            return
          }
          if (s.autoLogin === 'paused') throw Error('xiaomi_login')
        } catch (e) {
          if (e instanceof Error && e.message === 'xiaomi_login') throw e
        }
      }
      throw Error('hub_unavailable')
    } finally {
      retry(false)
    }
  }
  async function bind() {
    if (!hub || !pending.current) return
    const v = checked(await native.login('bind', pending.current, hub.did))
    if (v.status !== 'bound') throw Error('xiaomi_login')
    pending.current = ''
    shift('bound')
    await reconnect(true)
  }
  const local = service.mode === 'local'
  const destination = local
    ? t('这台电脑', 'this computer')
    : service.platform === 'fnos'
      ? t('飞牛', 'fnOS')
      : service.platform === 'synology'
        ? t('群晖', 'Synology')
        : 'NAS'
  useEffect(() => {
    let current = true
    if (local && step === 'signin')
      void native
        .startup()
        .then((value) => {
          if (current) auto(value)
        })
        .catch(() => {})
    return () => {
      current = false
    }
  }, [local, step])
  const complete = (i: number) => i < n && (i !== 1 || (service.connected && service.responsive))
  const n = ['detect', 'location', 'pair', 'nas'].includes(step)
    ? 0
    : ['signin', 'choose', 'bound'].includes(step)
      ? 1
      : 2
  return (
    <div className="welcome-window">
      <header className="welcome-bar">
        <div className="brand">
          <img src="/mark.svg" width="27" alt="" />
          Oh My Sage
        </div>
        <Button size="sm" disabled={busy} variant="ghost" onClick={() => leave()}>
          {first ? t('先体验一下', 'Explore first') : t('返回应用', 'Back to app')}
          <ArrowRight />
        </Button>
      </header>
      <div className="flow-scroll">
        <motion.div
          key={step}
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.17 }}
          className={'wizard ' + (step === 'location' ? 'wide' : '')}
        >
          {step !== 'detect' && (
            <div className="progress-steps">
              {[t('运行位置', 'Location'), t('登录米家', 'Xiaomi Home'), t('选择助手', 'Assistant')].map(
                (title, i) => (
                  <span key={i} className={i === n ? 'current' : complete(i) ? 'complete' : ''}>
                    <i>{complete(i) ? <Check size={12} /> : i + 1}</i>
                    {title}
                  </span>
                ),
              )}
            </div>
          )}
          {step === 'detect' && (
            <div className="looking">
              <Loader2 className="animate-spin" />
              <h2>{t('正在查找已有的 Oh My Sage…', 'Looking for Oh My Sage…')}</h2>
            </div>
          )}
          {step === 'location' && (
            <>
              <h1>
                {servers.length
                  ? t('找到可以连接的服务', 'We found an existing service')
                  : t('想在哪里运行 Oh My Sage？', 'Where should Oh My Sage run?')}
              </h1>
              <p className="lead">
                {servers.length
                  ? t(
                      '选择熟悉的地址配对，也可以在其他位置安装。',
                      'Choose a trusted host or start a new installation.',
                    )
                  : t(
                      '先选一个地方连接米家中枢。以后可以在设置里切换。',
                      'Choose where to connect to your Xiaomi hub. You can change this later.',
                    )}
              </p>
              {servers.map((u) => (
                <button key={u} className="detected" onClick={() => pair(u)} disabled={busy}>
                  <Wifi />
                  <span>
                    {u.includes('127.0.0.1:')
                      ? t('这台电脑', 'This computer')
                      : t('局域网服务', 'Local network')}
                    <small>{u}</small>
                  </span>
                  <span className="spacer" />
                  {t('去连接', 'Connect')}
                  <ChevronRight />
                </button>
              ))}
              <div className="choices">
                <button
                  className="choice"
                  disabled={busy}
                  onClick={() => work(async () => connected(await native.setupLocal(), false))}
                >
                  <div className="choice-icon">
                    <Monitor />
                    <span className="tag">{t('最简单', 'Easiest')}</span>
                  </div>
                  <h2>{t('这台电脑', 'This computer')}</h2>
                  <p>
                    {t(
                      '无需额外设备。关掉窗口后，可以在后台继续运行。',
                      'No extra hardware. Keep running in the background after closing the window.',
                    )}
                  </p>
                  <b>
                    {busy ? t('正在启动…', 'Starting…') : t('在本机运行', 'Run locally')}
                    <ArrowRight />
                  </b>
                </button>
                <button className="choice" disabled={busy} onClick={() => shift('nas')}>
                  <div className="choice-icon">
                    <Server />
                  </div>
                  <h2>{t('家里的 NAS', 'Home NAS')}</h2>
                  <p>
                    {t(
                      '多台电脑共用一个登录。电脑关机后，NAS 仍能保持连接。',
                      'Share one hub login across computers. Your NAS stays available when this computer is off.',
                    )}
                  </p>
                  <b>
                    {t('安装到 NAS', 'Install on NAS')}
                    <ArrowRight />
                  </b>
                </button>
              </div>
              <div className="under">
                {localStorage.getItem(savedKey) && (
                  <Button
                    disabled={busy}
                    variant="outline"
                    onClick={() => work(async () => connected(await savedService(), true, true))}
                  >
                    <Server />
                    {t('连接已保存的服务', 'Reconnect saved service')}
                  </Button>
                )}
                <Button disabled={busy} variant="ghost" onClick={() => pair('')}>
                  <KeyRound />
                  {t('已经安装过，手动连接', 'Pair an existing installation')}
                </Button>
                <Button variant="ghost" disabled={busy} onClick={() => void detect()}>
                  <RefreshCw />
                  {t('重新查找', 'Search again')}
                </Button>
              </div>
              <p className="hint">
                {t(
                  '存入米家中枢的原生自动化，在电脑关机后仍会运行。',
                  'Automations stored on your Xiaomi hub run even when your computer is off.',
                )}
              </p>
            </>
          )}
          {step === 'nas' && (
            <NasSetup
              t={t}
              hosts={hosts}
              busy={busy}
              connect={connected}
              work={work}
              back={() => shift('location')}
            />
          )}
          {step === 'pair' && (
            <form
              className="wizard-form"
              onSubmit={(e) => {
                e.preventDefault()
                work(async () => {
                  const url = endpoint.includes('://') ? endpoint.trim() : 'http://' + endpoint.trim()
                  const s = legacy
                    ? await native.connect(url, code.trim())
                    : await native.pair(url, code.trim())
                  await connected(s, persist)
                })
              }}
            >
              <h1>{t('连接已有的 Oh My Sage', 'Pair with Oh My Sage')}</h1>
              <p className="lead">
                {legacy
                  ? t('用于旧版本或自行部署的服务。', 'For older or self-managed services.')
                  : t(
                      '在已连接的电脑上打开「服务与 Agent」，选择「配对新电脑」。',
                      'Choose Pair another computer under Services & agents on a paired desktop.',
                    )}
              </p>
              <fieldset className="stack" disabled={busy}>
                <label>
                  {t('电脑或 NAS 的地址', 'Computer or NAS address')}
                  <Input
                    required
                    placeholder="192.168.1.10:3790"
                    value={endpoint}
                    onChange={(e) => {
                      address(e.target.value)
                      key('')
                    }}
                  />
                </label>
                <label>
                  {legacy ? t('访问令牌', 'Access token') : t('一次性配对码', 'One-time code')}
                  <Input
                    type="password"
                    required={!legacy}
                    autoComplete="off"
                    value={code}
                    onChange={(e) => key(e.target.value)}
                  />
                </label>
                <label className="toggle">
                  {t('用系统凭据库记住连接', 'Save in the system credential store')}
                  <Switch checked={persist} onCheckedChange={remember} />
                </label>
                <button
                  type="button"
                  className="text-link"
                  onClick={() => {
                    key('')
                    legacyMode(!legacy)
                  }}
                >
                  {legacy
                    ? t('改用配对码', 'Use a pairing code')
                    : t('连接旧版本或使用访问令牌', 'Legacy server or access token')}
                </button>
                <div className="wizard-buttons">
                  <Button type="button" variant="ghost" onClick={() => shift('location')}>
                    {t('返回', 'Back')}
                  </Button>
                  <Button>{t('连接', 'Connect')}</Button>
                </div>
              </fieldset>
            </form>
          )}
          {step === 'signin' && (
            <>
              <div className="xiaomi-title">
                <img src="/xiaomi-home.png" alt={t('米家 App', 'Xiaomi Home app')} width="42" height="42" />
                <h1>{t('米家登录到' + destination, 'Sign in to Xiaomi Home')}</h1>
              </div>
              <p className="lead">
                {t(
                  '请使用小米账号登录。连接中枢后，' + destination + ' 会保留米家的登录状态。',
                  'Use your Xiaomi account. Sign-in stays on ' + destination + ' after you connect your hub.',
                )}
              </p>
              {login?.qr ? (
                <div className="qr">
                  {method === 'qr' ? (
                    <div className="qr-paper">
                      <QRCodeSVG value={login.qr} size={216} marginSize={4} />
                    </div>
                  ) : (
                    <Smartphone size={55} />
                  )}
                  <b>
                    {method === 'qr'
                      ? t('请打开手机上的米家 App，扫一扫并确认登录', 'Scan with Xiaomi Home and confirm')
                      : t(
                          '在小米官网选择手机号登录，输入短信验证码',
                          'Complete verification on Xiaomi’s website',
                        )}
                  </b>
                  <small>
                    {remaining} s · {t('正在等待确认', 'Waiting for confirmation')}
                  </small>
                  <div className="login-actions">
                    <Button
                      variant="outline"
                      onClick={() => chooseMethod(method === 'qr' ? 'sms' : 'qr', login.qr!)}
                    >
                      {method === 'qr' ? (
                        <>
                          <Smartphone />
                          {t('验证码登录', 'Sign in by SMS')}
                        </>
                      ) : (
                        <>
                          <ScanLine />
                          {t('米家 App 扫码', 'Scan with Xiaomi Home')}
                        </>
                      )}
                    </Button>
                    <Button
                      variant="ghost"
                      onClick={() => {
                        stop()
                        fail('')
                      }}
                    >
                      {t('取消登录', 'Cancel sign-in')}
                    </Button>
                  </div>
                </div>
              ) : (
                <fieldset className="stack" disabled={busy}>
                  <Button onClick={() => start('qr')}>
                    <ScanLine />
                    {t('米家 App 扫码', 'Scan with Xiaomi Home')}
                  </Button>
                  <Button variant="outline" onClick={() => start('sms')}>
                    <Smartphone />
                    {t('验证码登录', 'Sign in by SMS')}
                  </Button>
                  <p className="subtle">
                    {t(
                      '目前支持中国大陆账号和已开启极客版的主中枢。短信验证码只在小米官方页面输入。',
                      'Requires a mainland China account and a supported hub with Geek mode enabled. Enter SMS codes only on Xiaomi’s website.',
                    )}
                  </p>
                  {local && (
                    <label className="toggle">
                      {t('登录电脑后自动启动', 'Launch at sign-in')}
                      <Switch
                        checked={opening}
                        onCheckedChange={(v) => work(async () => auto(await native.startup(v)))}
                      />
                    </label>
                  )}
                  <div className="wizard-buttons">
                    <Button
                      variant="ghost"
                      onClick={() => {
                        stop()
                        shift('location')
                      }}
                    >
                      <ArrowLeft />
                      {t('更换位置', 'Change location')}
                    </Button>
                    <Button variant="ghost" onClick={() => shift('assistant')}>
                      {t('稍后登录', 'Sign in later')}
                    </Button>
                  </div>
                </fieldset>
              )}
            </>
          )}
          {step === 'choose' && (
            <>
              <h1>{t('选择要连接的中枢', 'Choose your hub')}</h1>
              <p className="lead">
                {t(
                  '核对家庭和中枢。只有点击连接后，才会尝试登录极客版。',
                  'Check the home and hub before starting a Geek mode session.',
                )}
              </p>
              {hubs.map((h) => (
                <button
                  key={h.did}
                  className="detected"
                  aria-pressed={hub?.did === h.did}
                  disabled={!h.online || busy}
                  onClick={() => select(h)}
                >
                  <House />
                  <span>
                    {[h.home, h.name || h.model].filter(Boolean).join(' · ')}
                    <small>
                      {h.ip || t('暂时离线', 'Offline')} · {h.did}
                    </small>
                  </span>
                  <span className="spacer" />
                  {hub?.did === h.did && <Check />}
                </button>
              ))}
              <div className="wizard-buttons">
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() => {
                    stop()
                    shift('signin')
                  }}
                >
                  {t('取消', 'Cancel')}
                </Button>
                <Button disabled={!hub || busy} onClick={() => work(bind)}>
                  {t('连接中枢', 'Connect hub')}
                </Button>
              </div>
            </>
          )}
          {step === 'bound' && (
            <>
              <h1>{t('正在确认中枢连接', 'Checking the hub')}</h1>
              <p className="lead">
                {t(
                  connecting ? '正在等待服务重新连接中枢，请稍候。' : '可以先选助手，服务会继续尝试连接。',
                  connecting
                    ? 'Please wait for the service to reconnect.'
                    : 'You can choose an assistant while the service reconnects.',
                )}
              </p>
              {connecting ? (
                <Loader2 className="animate-spin" />
              ) : (
                <div className="wizard-buttons">
                  <Button variant="outline" onClick={() => work(() => reconnect(false))}>
                    <RefreshCw />
                    {t('再检查一次', 'Check again')}
                  </Button>
                  <Button onClick={() => shift('assistant')}>{t('选择助手', 'Choose assistant')}</Button>
                </div>
              )}
            </>
          )}
          {step === 'assistant' && (
            <>
              <h1>{t('想用哪个助手？', 'Which assistant would you like to use?')}</h1>
              <p className="lead">
                {t(
                  '优先使用电脑上已登录的助手。也可以先看看设备和规则。',
                  'Use an assistant already signed in here or browse devices and rules first.',
                )}
              </p>
              <div className="stack">
                <AgentChooser t={t} config={model} change={modelChange} />
                <label className="toggle">
                  {t('允许助手查询家庭数据', 'Allow home data queries')}
                  <Switch
                    checked={model.allowReads}
                    onCheckedChange={(v) => modelChange((m) => ({ ...m, allowReads: v }))}
                  />
                </label>
                <p className="subtle">
                  {t(
                    '开启后可按需查询规则、设备、变量和日志。也可以保持关闭，只分享选中的草稿。',
                    'Allow access to rules, devices, variables and logs, or leave off and share individual drafts.',
                  )}
                </p>
                <div className="wizard-buttons">
                  <Button variant="ghost" onClick={() => leave()}>
                    {t('暂时跳过', 'Skip for now')}
                  </Button>
                  <Button
                    onClick={() => {
                      try {
                        leave(normalizeModel(model))
                      } catch (e) {
                        fail(explain(e, t))
                      }
                    }}
                  >
                    <MessageCircle />
                    {t('开始使用', 'Get started')}
                  </Button>
                </div>
              </div>
            </>
          )}
          {error && (
            <div role="alert" className="warning">
              {error}
            </div>
          )}
        </motion.div>
      </div>
    </div>
  )
}
