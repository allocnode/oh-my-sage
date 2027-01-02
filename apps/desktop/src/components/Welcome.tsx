import { useEffect, useRef, useState } from 'react'
import { launchStage } from '../launch'
import { HostArt } from './HostArt'
import { XiaomiButtons, XiaomiChallenge, type LoginMethod } from './XiaomiLogin'
import {
  ArrowRight,
  ArrowLeft,
  Check,
  ChevronRight,
  Server,
  RefreshCw,
  Loader2,
  House,
  Wifi,
  MessageCircle,
  KeyRound,
} from 'lucide-react'
import { motion } from 'motion/react'
import { toast } from 'sonner'
import { native, type ConfiguredService } from '@/lib/native'
import { offline, type Service, type Text, type Hub, type Login } from '@/lib/model'
import type { Model } from './Chat'
import { AgentChooser, applyCheckedModel } from './AgentChooser'
import { Button } from './ui/button'
import { Startup } from './Startup'
import { NasSetup } from './NasSetup'
import { ServiceAccess } from './ServiceAccess'
import { hubProblem, LoginDetails } from './LoginDetails'
import './welcome.css'

type Step = 'detect' | 'location' | 'pair' | 'nas' | 'signin' | 'choose' | 'bound' | 'assistant'
export const setupKey = 'sage.setup.v1'
export const savedKey = 'sage.remembered-service.v1'
async function savedService(): Promise<Service> {
  const s = await native.restore()
  const platform = localStorage.getItem(savedKey)
  return platform === 'fnos' || platform === 'synology' ? { ...s, platform } : s
}
export const autoLoginRunning = (s: Service) => s.autoLogin === 'active' || s.autoLogin === 'pending'

function watchService(
  service: Service,
  update: (next: Service) => void,
  unavailable: () => void,
  read = native.status,
) {
  let current = true
  const delay = service.connected && service.responsive ? 60 : (service.retryAfterSeconds ?? 5)
  let timer = setTimeout(check, Math.max(3, Math.min(60, delay)) * 1000)
  async function check() {
    try {
      const status = await read()
      if (current) update(status)
    } catch {
      if (!current) return
      unavailable()
      timer = setTimeout(check, 15000)
    }
  }
  return () => {
    current = false
    clearTimeout(timer)
  }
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
    invalid_endpoint: t(
      '请检查 IP 地址、端口或完整服务地址。',
      'Check the IP address, port or full service URL.',
    ),
    configured_unavailable: t(
      '本机配置已更改或无法读取。请重新查找，或手动输入访问密码。',
      'The local configuration changed or is unavailable. Search again or enter the password manually.',
    ),
    invalid_password: t(
      '访问密码不正确，请核对密码和服务地址。',
      'Incorrect access password. Check the password and service address.',
    ),
    invalid_token: t(
      '旧版服务的访问令牌格式有误，请检查是否多复制了空格或换行。',
      'Check the legacy access token for extra spaces or line breaks.',
    ),
    pairing_unsupported: t(
      '此服务不支持配对，请改用访问密码或旧版访问令牌。',
      'This service does not support pairing. Use its access password or legacy access token.',
    ),
    password_locked: t('尝试次数过多，请稍后重试。', 'Too many attempts. Please try again later.'),
    password_already_set: t(
      '该服务已设置密码。请用已有的访问密码重新连接。',
      'A password is already set. Reconnect with the existing access password.',
    ),
    password_mismatch: t('两次输入的密码不一致。', 'The passwords do not match.'),
    password_format: t(
      '请输入 8 到 128 个字符，首尾不能有空格。',
      'Enter 8 to 128 characters without leading or trailing spaces.',
    ),
    unavailable: t(
      '暂时连不上，请确认服务已启动，且在同一网络中。',
      'Check that the service is running on your network.',
    ),
    pair_rejected: t(
      '服务未接受配对码。请获取新码，或改用访问密码连接。',
      'The service rejected the pairing code. Request a new code or use the access password.',
    ),
    credential_store: t(
      '无法打开系统凭据库，请解锁后重试。',
      'Unlock your system credential store and try again.',
    ),
    setup_unsupported: t(
      '请先在运行 Oh My Sage 的设备上登录米家中枢，再点「重新检查」。',
      'This service requires hub sign-in on the server. Sign in there and check again, or continue for now.',
    ),
    source_changed: t(
      '连接的服务有变化，请重新选择登录方式。',
      'The service has changed. Choose a sign-in method again.',
    ),
    xiaomi_network: t(
      '运行服务的设备无法连接小米，请检查网络。',
      'The service cannot reach Xiaomi. Check its internet connection.',
    ),
    xiaomi_login: t(
      '米家登录未完成。请重新扫码或用短信验证码登录。',
      'Sign-in failed. Scan a new QR code or sign in by SMS.',
    ),
    login_required: t('请重新扫码或用短信验证码登录米家。', 'Scan a QR code or sign in to Xiaomi Home by SMS.'),
    no_hub: t(
      '此账号未找到支持极客版的主中枢。请检查账号、地区和家庭。',
      'No supported hub. Check the account, region and home.',
    ),
    hub_unavailable: t(
      '中枢暂时离线。请确认它已联网并开启极客版。',
      'Check that the hub is online and Geek mode is enabled.',
    ),
    hub_busy: t(
      '中枢已有连接或正在连接，本次没有切换。请稍后点「重新检查」。',
      'The hub is connected or connecting. The current session was left alone. Check again shortly.',
    ),
    legacy_signin_failed: t(
      '服务还没确认登录成功。请先点「重新检查」，如果仍未连接，再试一次。',
      'The service has not confirmed the hub connection. Check again before retrying.',
    ),
    reuse_expired: t(
      '这台电脑上的米家登录已失效。请重新扫码或用短信验证码登录。',
      'The Xiaomi sign-in on this computer has expired. Scan a QR code or sign in by SMS.',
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
    nas_existing: t(
      '已安装过，请用原服务的地址和访问密码连接。',
      'Already installed. Connect using the existing address and password.',
    ),
    nas_resume: t(
      '安装可能已经提交。请检查原安装，避免重复创建。',
      'Installation may already have started. Check the original installation.',
    ),
    nas_ambiguous: t(
      '这台 NAS 上有多个 Oh My Sage 服务。请选择要连接的地址，或手动输入。',
      'Multiple Oh My Sage services found. Choose an address or enter one manually.',
    ),
    nas_rollback: t(
      '安装未完成，已恢复原版本。重新检查后可以直接连接。',
      'The original version has been restored. Check again to connect.',
    ),
    nas_recovery: t(
      '服务未能恢复。请在 NAS 容器管理器中查看原项目的状态和日志。',
      'Recovery failed. Check the original project and its logs in the NAS container manager.',
    ),
    nas_maintenance: t(
      '未能确认安装结果，请重新检查 NAS 上的版本。',
      'Could not confirm installation. Check the version on your NAS again.',
    ),
    nas_plan_changed: t('NAS 上的服务有变化，请重新检查。', 'The service on your NAS changed. Check again.'),
    busy: t('服务正在处理上一次请求，请稍后再试。', 'The service is busy. Try again shortly.'),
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
  if (code === 'nas_changed') return words.nas_plan_changed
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
  const [servers, found] = useState<ConfiguredService[]>([])
  const [hosts, hostsFound] = useState<string[]>([])
  const [model, modelChange] = useState(config)
  const [busy, lock] = useState(false)
  const [restoring, setRestoring] = useState(
    () => first && ['nas', 'local'].includes(localStorage.getItem(setupKey) ?? ''),
  )
  const [slow, setSlow] = useState(false)
  const deferred = useRef(false)
  const restoringLocal = localStorage.getItem(setupKey) === 'local'
  const stage = restoring
    ? restoringLocal
      ? t('正在启动本机服务', 'Starting the local service')
      : t('正在连接 NAS', 'Connecting to your NAS')
    : t('正在查找已有的 Oh My Sage', 'Looking for Oh My Sage')
  useEffect(() => {
    if (!first) return
    if (step !== 'detect') {
      launchStage(
        'ready',
        step === 'location' ? t('准备设置', 'Opening setup') : t('准备登录米家', 'Opening Xiaomi Home'),
      )
      return
    }
    launchStage(restoring ? 'restore' : 'discover', stage)
    const timer = setTimeout(() => {
      setSlow(true)
      launchStage('ready', stage)
    }, 5500)
    return () => clearTimeout(timer)
  }, [step, restoring, first, t, stage])
  const [error, fail] = useState('')
  const [endpoint, address] = useState('')
  const [options, configure] = useState<Login>()
  const [check, checkAgain] = useState(0)
  const [login, show] = useState<Login>()
  const [hubs, list] = useState<Hub[]>([])
  const [hub, select] = useState<Hub>()
  const [method, using] = useState<LoginMethod>('qr')
  const [connecting, retry] = useState(false)
  const alive = useRef(true)
  const epoch = useRef(0)
  const mustReopen = useRef(false)
  const pending = useRef('')
  const initial = useRef(true)
  const shift = (v: Step) => {
    fail('')
    set(v)
  }
  function stop() {
    epoch.current++
    mustReopen.current = false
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
  async function detect(skipSaved = false) {
    setSlow(false)
    shift('detect')
    const saved = localStorage.getItem(setupKey)
    let problem = ''
    if (first && !skipSaved && (saved === 'nas' || saved === 'local')) {
      setRestoring(true)
      try {
        const s = await (saved === 'local' ? native.setupLocal() : savedService())
        if (deferred.current) return update(s)
        if (!alive.current) return
        if (saved === 'nas') localStorage.setItem(savedKey, s.platform ?? 'yes')
        update(s)
        if (s.connected && s.responsive) {
          done()
          return
        }
        if (autoLoginRunning(s) || s.loginDiagnostic) {
          set('bound')
          return
        }
        set('signin')
        return
      } catch (e) {
        if (deferred.current) {
          update(offline)
          toast.error(explain(e, t))
          return
        }
        if (saved === 'nas' && (e instanceof Error ? e.message : e) === 'unavailable') {
          shift('bound')
          return
        }
        problem = explain(e, t)
      } finally {
        if (alive.current) setRestoring(false)
      }
    } else if (!first && service.mode !== 'offline') {
      if (service.responsive && service.connected) {
        set('assistant')
        return
      }
      set(autoLoginRunning(service) || service.loginDiagnostic ? 'bound' : 'signin')
      return
    }
    if (!alive.current) return
    try {
      const v = await native.discover()
      const configured = v.configured ?? []
      const endpoints = new Set(configured.map((s) => s.endpoint))
      const lan = v.services.filter((url) => !endpoints.has(url))
      found([...configured, ...lan.map((endpoint) => ({ endpoint, source: '', canConnect: false }))])
      hostsFound(v.hosts)
    } catch {
      found([])
      hostsFound([])
    }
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
    if (step !== 'signin') return
    let current = true
    configure(undefined)
    void native
      .login('options')
      .then(checked)
      .then((value) => {
        if (current) configure(value)
      })
      .catch((e) => {
        if (current) configure({ status: 'error', error: e instanceof Error ? e.message : String(e) })
      })
    return () => {
      current = false
    }
  }, [step, check])
  const retryingNas = first && service.mode === 'offline' && localStorage.getItem(setupKey) === 'nas'
  const stopped = service.autoLogin === 'stopped'
  const boundProblem = stopped || !!service.loginDiagnostic || service.autoLogin === 'paused'
  useEffect(() => {
    if (step !== 'bound' || busy || connecting) return
    if (service.autoLogin === 'paused' || service.autoLogin === 'stopped') {
      // Previously saved legacy services may stop with no diagnostic.
      if (!hub && !service.loginDiagnostic) shift('signin')
      return
    }
    return watchService(
      service,
      (status) => {
        fail('')
        update(status)
        if (status.connected && status.responsive) {
          if (retryingNas || (first && localStorage.getItem(assistantKey))) done()
          else shift('assistant')
        } else if (retryingNas && !autoLoginRunning(status) && !status.loginDiagnostic) shift('signin')
      },
      () => fail(explain('unavailable', t)),
      retryingNas ? savedService : native.status,
    )
  }, [step, busy, connecting, service, retryingNas, hub])
  async function connected(s: Service, save: boolean, restored = false) {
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
    if (s.connected && s.responsive) shift('assistant')
    else if (autoLoginRunning(s) || s.loginDiagnostic) shift('bound')
    else shift('signin')
  }
  function pair(u: string) {
    address(u)
    shift('pair')
  }
  const configured = servers.filter((s) => s.source)
  const preferred = new Set((configured.length ? configured : servers).map((s) => s.endpoint))
  function chooseMethod(mode: LoginMethod, link: string) {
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
  function chooseHub(result: Login) {
    const items = result.hubs ?? []
    if (!items.length) throw Error('no_hub')
    show(undefined)
    list(items)
    select(items.length === 1 && items[0].online ? items[0] : undefined)
    shift('choose')
    if (!items.some((item) => item.online)) fail(explain('hub_unavailable', t))
  }
  function endLogin(e: unknown, reused = false) {
    stop()
    const code = e instanceof Error ? e.message : String(e)
    if (code === 'setup_unsupported') {
      configure({ status: 'error', error: code })
      return
    }
    if (code === 'source_changed') checkAgain((i) => i + 1)
    const expired = reused && ['expired', 'xiaomi_login', 'login_required'].includes(code)
    if (expired) configure((current) => current && { ...current, reuse: false })
    fail(explain(expired ? 'reuse_expired' : code, t))
  }
  function start(mode: LoginMethod | 'reuse') {
    stop()
    const n = epoch.current
    work(async () => {
      try {
        const v = checked(await native.login(mode === 'reuse' ? 'reuse' : 'begin'))
        if (epoch.current !== n || !alive.current) {
          if (v.attempt) void native.login('cancel', v.attempt).catch(() => {})
          return
        }
        if (!v.attempt) throw Error('xiaomi_login')
        pending.current = v.attempt
        if (mode === 'reuse') {
          if (v.status !== 'authorized') throw Error('xiaomi_login')
          return chooseHub(v)
        }
        if (!v.qr) throw Error('xiaomi_login')
        show(v)
        chooseMethod(mode, v.qr)
        void waitForChoice(n, v.attempt)
      } catch (e) {
        if (epoch.current === n && alive.current) endLogin(e, mode === 'reuse')
      }
    })
  }
  async function waitForChoice(n: number, attempt: string) {
    try {
      const next = checked(await native.login('wait', attempt))
      if (epoch.current !== n || !alive.current) return
      chooseHub(next)
    } catch (e) {
      if (n === epoch.current && alive.current) endLogin(e)
    }
  }
  async function recheck() {
    const s = await native.status()
    if (!alive.current) return
    update(s)
    if (s.connected && s.responsive) {
      stop()
      shift('assistant')
    } else if (step === 'signin') checkAgain((i) => i + 1)
    else fail(explain('legacy_signin_failed', t))
  }
  async function reconnect() {
    retry(true)
    try {
      if (!mustReopen.current && stopped && service.mode === 'local' && service.managed) {
        const next = await native.restart()
        if (!alive.current) return
        update(next)
        if (next.connected && next.responsive) return shift('assistant')
        if (next.autoLogin === 'stopped' || next.autoLogin === 'paused') return
      }
      for (let i = 0; i < 12; i++) {
        if (!alive.current) return
        if (i > 0 || mustReopen.current) await new Promise((r) => setTimeout(r, 1250))
        if (!alive.current) return
        try {
          const s = mustReopen.current ? await native.reopen() : await native.status()
          if (!alive.current) return
          mustReopen.current = false
          update(s)
          if (s.connected && s.responsive) {
            shift('assistant')
            return
          }
          if (s.autoLogin === 'paused' || s.autoLogin === 'stopped') return
          if (s.retryAfterSeconds != null) return
        } catch {
          // The service may still be restarting after the first sign-in.
        }
      }
      throw Error('legacy_signin_failed')
    } finally {
      retry(false)
    }
  }
  async function bind() {
    if (!hub || !pending.current) return
    let result: Login
    try {
      result = checked(await native.login('bind', pending.current, hub.did))
      if (result.status !== 'bound') throw Error('xiaomi_login')
    } catch (e) {
      const code = e instanceof Error ? e.message : String(e)
      if (['expired', 'xiaomi_login', 'login_required', 'source_changed', 'setup_unsupported'].includes(code)) {
        stop()
        shift('signin')
      }
      throw e
    }
    pending.current = ''
    shift('bound')
    mustReopen.current = !result.desktop
    await reconnect()
  }
  const local = service.mode === 'local'
  const destination = local
    ? t('这台电脑', 'this computer')
    : service.platform === 'fnos'
      ? t('飞牛', 'fnOS')
      : service.platform === 'synology'
        ? t('群晖', 'Synology')
        : 'NAS'
  const desktop = options?.desktop
  function signInTitle() {
    if (!options) return t('正在检查米家登录方式', 'Checking sign-in options')
    if (options.status !== 'ready') return t('还没连上米家中枢', 'Hub not connected')
    if (!desktop) return t('米家登录到' + destination, 'Sign in to Xiaomi Home')
    return local
      ? t('米家中枢需要重新登录', 'Sign in to your hub again')
      : t('NAS 已连接，米家中枢需要重新登录', 'NAS connected. Sign in to your hub again.')
  }
  const recheckButton = (
    <Button disabled={busy} variant="outline" onClick={() => work(recheck)}>
      <RefreshCw />
      {t('重新检查', 'Check again')}
    </Button>
  )
  const locationActions = step === 'location' && (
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
      <Button
        disabled={busy}
        variant="ghost"
        onClick={() => pair(preferred.size === 1 ? [...preferred][0] : '')}
      >
        <KeyRound />
        {configured.length
          ? t('使用其他服务', 'Use another service')
          : t('已经安装过，手动连接', 'Connect manually')}
      </Button>
      <Button variant="ghost" disabled={busy} onClick={() => void detect()}>
        <RefreshCw />
        {t('重新查找', 'Search again')}
      </Button>
    </div>
  )
  const complete = (i: number) => i < n && (i !== 1 || (service.connected && service.responsive))
  const n = ['detect', 'location', 'pair', 'nas'].includes(step)
    ? 0
    : ['signin', 'choose', 'bound'].includes(step)
      ? 1
      : 2
  return (
    <div className="welcome-window" data-od-id="first-run">
      <header className="welcome-bar">
        <div className="brand">
          <img src="/mark.svg" width="27" alt="" />
          Oh My Sage
        </div>
        <Button
          size="sm"
          disabled={busy || (restoring && !slow)}
          variant="ghost"
          onClick={() => {
            if (restoring) {
              deferred.current = true
              update({ ...offline, restoring: true })
            }
            leave()
          }}
        >
          {restoring && slow
            ? t('先进入应用', 'Open workspace')
            : first
              ? t('先体验一下', 'Explore first')
              : t('返回应用', 'Back to app')}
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
          data-step={step}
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
            <>
              <div role="status" className="looking">
                <Loader2 className="animate-spin" />
                <h2>{stage}…</h2>
              </div>
              {slow && (
                <p className="subtle text-center">
                  {restoring
                    ? t(
                        '这次连接有点慢。你可以先进入应用，连接会在后台继续。',
                        'Taking longer than usual. Open your workspace while we keep connecting.',
                      )
                    : t(
                        '查找时间较长，可以先体验本地预演。',
                        'Discovery is taking longer than usual. You can explore simulations offline.',
                      )}
                </p>
              )}
            </>
          )}
          {step === 'location' && (
            <>
              <h1>
                {servers.length
                  ? t('找到了已有的 Oh My Sage', 'Available services')
                  : t('想在哪里运行 Oh My Sage？', 'Where should Oh My Sage run?')}
              </h1>
              <p className="lead">
                {busy
                  ? t('正在连接服务，请稍候…', 'Connecting to the service…')
                  : servers.length
                    ? t(
                        '用已有的连接继续，就不用再安装一遍。',
                        'Use an existing connection to skip installation.',
                      )
                    : t(
                        '只在这台电脑用，选本机就行。想让家里多台电脑共用，可以选 NAS。',
                        'Choose where to connect to your Xiaomi hub. You can change this later.',
                      )}
              </p>
              {error && (
                <div role="alert" className="warning">
                  {error}
                </div>
              )}
              {servers.map(({ endpoint: u, source, canConnect }) => (
                <button
                  key={source + u}
                  className="detected"
                  onClick={() => {
                    if (source && canConnect) {
                      work(async () => connected(await native.connectConfigured(u, source), false))
                    } else pair(u)
                  }}
                  disabled={busy}
                >
                  <Wifi />
                  <span>
                    {source
                      ? t('来自 ' + source + ' 的配置', 'From ' + source)
                      : u.includes('127.0.0.1:')
                        ? t('这台电脑', 'This computer')
                        : t('局域网服务', 'Local network')}
                    <small>{u}</small>
                  </span>
                  <span className="spacer" />
                  <span className="connect-action">
                    {canConnect ? t('直接连接', 'Connect directly') : t('去连接', 'Connect')}
                  </span>
                  <ChevronRight />
                </button>
              ))}
              {!!servers.length && (
                <div className="or-install">{t('或者，换个地方安装', 'Or install somewhere else')}</div>
              )}
              <div className="choices">
                <button
                  className="choice"
                  disabled={busy}
                  onClick={() => work(async () => connected(await native.setupLocal(), false))}
                >
                  <div className="choice-icon">
                    <HostArt local />
                    {!servers.length && <span className="tag">{t('推荐', 'Recommended')}</span>}
                  </div>
                  <h2>{t('这台电脑', 'This computer')}</h2>
                  <p>
                    {t(
                      '不用准备其他设备。关掉窗口后，助手还能在后台运行。',
                      'No extra hardware. Keep running in the background after closing the window.',
                    )}
                  </p>
                  <b>
                    {t('在本机运行', 'Run locally')}
                    <ArrowRight />
                  </b>
                </button>
                <button className="choice" disabled={busy} onClick={() => shift('nas')}>
                  <div className="choice-icon">
                    <HostArt />
                  </div>
                  <h2>{t('家里的 NAS', 'Home NAS')}</h2>
                  <p>
                    {t(
                      '多台电脑共用一个米家登录。这台电脑关机后，NAS 依然在线。',
                      'Share one hub login across computers. Your NAS stays available when this computer is off.',
                    )}
                  </p>
                  <b>
                    {t('安装到 NAS', 'Install on NAS')}
                    <ArrowRight />
                  </b>
                </button>
              </div>
              {locationActions}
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
              pair={pair}
              t={t}
              hosts={hosts}
              busy={busy}
              connect={connected}
              error={error}
              clearError={() => fail('')}
              work={work}
              back={() => shift('location')}
            />
          )}
          {step === 'pair' && (
            <ServiceAccess
              t={t}
              initialAddress={endpoint}
              error={error}
              busy={busy}
              work={work}
              clearError={() => fail('')}
              connected={connected}
              back={() => shift('location')}
            />
          )}
          {step === 'signin' && (
            <>
              <div className="xiaomi-title">
                <img src="/xiaomi-home.png" alt={t('米家 App', 'Xiaomi Home app')} width="42" height="42" />
                <h1 className="text-balance">{signInTitle()}</h1>
              </div>
              {options?.status === 'ready' && (
                <p className="lead">
                  {desktop
                    ? t(
                        '选好中枢，点「连接中枢」。' + (local ? '本机服务' : 'NAS') + ' 只会收到一次性登录码。',
                        'Sign in on this computer. Only a one-time hub code goes to ' +
                          (local ? 'the local service.' : 'the NAS.'),
                      )
                    : t(
                        '请使用小米账号登录。连接中枢后，' + destination + ' 会保留米家的登录状态。',
                        'Use your Xiaomi account. Sign-in stays on ' +
                          destination +
                          ' after you connect your hub.',
                      )}
                </p>
              )}
              {login?.qr ? (
                <XiaomiChallenge
                  t={t}
                  login={login}
                  method={method}
                  chooseMethod={chooseMethod}
                  cancel={() => {
                    stop()
                    fail('')
                  }}
                  expire={() => {
                    if (pending.current === login.attempt) {
                      stop()
                      fail(explain('expired', t))
                    }
                  }}
                />
              ) : (
                <fieldset className="stack" disabled={busy}>
                  {!options ? (
                    <Loader2 className="animate-spin" />
                  ) : options.status !== 'ready' ? (
                    <>
                      <p role="alert" className="warning">
                        {error || explain(options.error || options.status, t)}
                      </p>
                      {recheckButton}
                    </>
                  ) : (
                    <>
                      <XiaomiButtons
                        t={t}
                        start={start}
                        reuse={desktop && options.reuse ? () => start('reuse') : undefined}
                      />
                      <p className="subtle">
                        {t(
                          '请用中国大陆账号，主中枢需开启极客版。短信验证码在小米官网输入。',
                          'Requires a mainland China account and a supported hub with Geek mode enabled. Enter SMS codes only on Xiaomi’s website.',
                        )}
                      </p>
                    </>
                  )}
                  {local && <Startup t={t} />}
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
                  hubs.length > 1 ? '请选择能打开米家极客版的主中枢。备用中枢也可能显示在线。' : '核对家庭和中枢。只有点击连接后，才会尝试登录极客版。',
                  hubs.length > 1 ? 'Select the primary hub that opens Geek Mode. Standby hubs can also appear online.' : 'Check the home and hub before starting a Geek mode session.',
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
                      {h.model && h.name && h.name !== h.model ? h.model + ' · ' : ''}{h.ip || t('暂时离线', 'Offline')} · {h.did}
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
                {desktop && error && recheckButton}
                <Button disabled={!hub || busy} onClick={() => work(bind)}>
                  {t('连接中枢', 'Connect hub')}
                </Button>
              </div>
            </>
          )}
          {step === 'bound' && (
            <>
              <h1>
                {boundProblem && !connecting
                  ? t('中枢连接未完成', 'Hub connection incomplete')
                  : retryingNas
                  ? t('正在重连 NAS', 'Reconnecting to your NAS')
                  : t('正在确认中枢连接', 'Checking the hub')}
              </h1>
              <p className="lead">
                {boundProblem && !connecting
                  ? hubProblem(service, t)
                  : retryingNas
                  ? t(
                      '正在使用此电脑保存的连接，稍后会自动重试。',
                      'Retrying with the connection saved on this computer.',
                    )
                  : t(
                      connecting
                        ? '正在等待服务重新连接中枢，请稍候。'
                        : '可以先选助手，服务会继续尝试连接。',
                      connecting
                        ? 'Please wait for the service to reconnect.'
                        : 'You can choose an assistant while the service reconnects.',
                    )}
              </p>
              {!connecting && service.autoLogin === 'pending' && service.retryAfterSeconds != null && (
                <p className="subtle">{t('服务会自动重试，无需重新扫码。', 'The service will retry automatically. No need to scan again.')}</p>
              )}
              {!connecting && (boundProblem || error) && <LoginDetails t={t} />}
              {retryingNas ? (
                <Button variant="outline" onClick={() => work(() => detect(true))}>
                  {t('更换位置', 'Change location')}
                </Button>
              ) : connecting ? (
                <Loader2 className="animate-spin" />
              ) : (
                <div className="wizard-buttons">
                  {(boundProblem || error) && (
                    <Button variant="ghost" disabled={busy} onClick={() => { stop(); shift('signin') }}>
                      {t('重新登录米家', 'Sign in again')}
                    </Button>
                  )}
                  <Button variant={boundProblem ? 'default' : 'outline'} disabled={busy} onClick={() => work(reconnect)}>
                    <RefreshCw />
                    {stopped && local && service.managed ? t('重新连接', 'Retry connection') : t('再检查一次', 'Check again')}
                  </Button>
                  {!boundProblem && !error && <Button onClick={() => shift('assistant')}>{t('选择助手', 'Choose assistant')}</Button>}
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
                <div className="wizard-buttons">
                  <Button variant="ghost" onClick={() => leave()}>
                    {t('暂时跳过', 'Skip for now')}
                  </Button>
                  <Button disabled={busy} onClick={() => work(() => applyCheckedModel(model, leave))}>
                    <MessageCircle />
                    {t('开始使用', 'Get started')}
                  </Button>
                </div>
              </div>
            </>
          )}
          {error &&
            !['pair', 'nas', 'location'].includes(step) &&
            !(step === 'signin' && options?.status === 'error') && (
              <div role="alert" className="warning">
                {error}
              </div>
            )}
          {error && (step === 'choose' || step === 'signin') && <LoginDetails t={t} />}
        </motion.div>
      </div>
    </div>
  )
}
