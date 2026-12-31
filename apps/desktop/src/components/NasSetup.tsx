import { useState } from 'react'
import { ArrowRight, Check, Download, HardDrive, KeyRound, Server } from 'lucide-react'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Choose } from './Fields'
import { ServiceAccess } from './ServiceAccess'
import { native } from '@/lib/native'
import type { Text, Target, Probe, Plan, Service } from '@/lib/model'

type Props = {
  t: Text
  pair: (address: string) => void
  hosts: string[]
  connect: (v: Service, save: boolean) => Promise<void>
  error: string
  clearError: () => void
  busy: boolean
  work: (f: () => Promise<void>) => void
  back: () => void
}
function connectionHint(probe: Probe, t: Text) {
  if (probe.kind === 'custom')
    return t(
      '这是定制版，可以直接连接。桌面端只显示它支持的功能。',
      'This is a custom build. Connect to keep your setup and use the features it supports.',
    )
  if (probe.kind === 'external')
    return t(
      '可以直接连接。要更新服务，请使用原来的安装方式。',
      'Connect directly. For updates, use the original installation method.',
    )
  if (
    probe.kind === 'managed' &&
    !probe.action &&
    probe.version &&
    probe.targetVersion &&
    probe.version !== probe.targetVersion
  )
    return t('NAS 上的版本更高，直接连接即可。', 'Your NAS has a newer version. Connect to keep using it.')
  return t('用原来的访问密码连接即可。', 'Connect with your existing access password.')
}

export function NasSetup({ t, pair, hosts, connect, clearError, error, busy, work, back }: Props) {
  const [host, setHost] = useState(hosts.length === 1 ? hosts[0] : '')
  const [port, setPort] = useState('22')
  const [webPort, web] = useState('13790')
  const [mode, choose] = useState('password')
  const [username, user] = useState('')
  const [password, pass] = useState('')
  const [key, keyPath] = useState('')
  const [finger, setFinger] = useState('')
  const [probe, result] = useState<Probe>()
  const [plan, receipt] = useState<Plan>()
  const [ready, setReady] = useState(false)
  const manual = mode === 'manual'
  const action = probe?.existing && probe.kind === 'managed' && probe.project ? probe.action : undefined
  const target = (): Target => ({
    host: host.trim(),
    user: username.trim(),
    port: Number(port),
    fingerprint: finger,
    ...(probe?.project && { project: probe.project, expectedPort: probe.port }),
    password: mode === 'password' ? password : undefined,
    keyPath: mode === 'key' && key.trim() ? key.trim() : undefined,
  })
  function reset() {
    setFinger('')
    result(undefined)
    pass('')
    keyPath('')
  }
  function run(operation: () => Promise<void>) {
    work(async () => {
      try {
        await operation()
      } catch (e) {
        const reason = String(e instanceof Error ? e.message : e)
        if (reason === 'nas_ambiguous') back()
        else if (probe?.existing || ['nas_plan_changed', 'nas_changed', 'nas_existing'].includes(reason))
          result(undefined)
        else if (probe && reason === 'nas_resume') result({ ...probe, resume: true })
        throw e
      }
    })
  }
  if (plan && ready)
    return (
      <ServiceAccess
        t={t}
        initialAddress={plan.endpoint}
        plan={plan}
        busy={busy}
        error={error}
        clearError={clearError}
        work={work}
        connected={connect}
        back={() => {
          clearError()
          setReady(false)
        }}
      />
    )
  return (
    <form
      className="wizard-form"
      onChange={clearError}
      onSubmit={(e) => {
        e.preventDefault()
        if (busy) return
        run(async () => {
          if (plan) {
            setReady(true)
            return
          }
          if (manual) {
            const p = await native.manual(host.trim(), Number(webPort))
            if (p.yaml && (await native.compose(p.yaml))) receipt(p)
          } else if (!finger) setFinger((await native.fingerprint(host.trim(), Number(port))).fingerprint)
          else if (!probe) result(await native.probe(target()))
          else if (probe.existing) pair(host.trim() + ':' + probe.port)
          else {
            const p = await native.install(target())
            reset()
            receipt(p)
            setReady(true)
          }
        })
      }}
    >
      <h1>
        {plan
          ? t('连接新安装的服务', 'Pair your new service')
          : probe
            ? probe.existing
              ? t('已找到原来的服务', 'Existing service found')
              : probe.resume
                ? t('检查上一次安装', 'Check previous installation')
                : t('准备好安装了', 'Ready to install')
            : finger
              ? t('确认这台 NAS', 'Verify this NAS')
              : t('把 Oh My Sage 装到 NAS', 'Install on your NAS')}
      </h1>
      <fieldset disabled={busy} className="stack">
        {plan ? (
          <>
            <p>
              {plan.yaml
                ? t(
                    '在 NAS 的容器管理器里新建项目，导入刚保存的 compose.yml 并启动。容器健康后，点下方按钮。',
                    'Import the saved compose.yml into a new project in your NAS container manager. Start it and wait for healthy status.',
                  )
                : t(
                    '容器已启动。如果尚未就绪，稍后可重新连接，无需再安装。',
                    'The container is running. Retry pairing when ready without reinstalling.',
                  )}
            </p>
            <div className="details">
              <small>{plan.endpoint}</small>
              <details>
                <summary>{t('查看一次性配对码', 'Show single-use pairing code')}</summary>
                <code>{plan.pairCode}</code>
              </details>
            </div>
            <p className="subtle">
              {t(
                '文件包含一次性配对码。请在可信的家庭网络中完成配对，并妥善保管文件。',
                'Pair on a trusted home network. Keep the file and its single-use code private.',
              )}
            </p>
          </>
        ) : probe?.existing ? (
          <>
            <p>{connectionHint(probe, t)}</p>
            <div className="details checklist">
              <span>
                <Check />
                <b>Oh My Sage {probe.version}</b>
              </span>
              <span>
                <Server />
                {host.trim()}:{probe.port}
              </span>
            </div>
            {action && (
              <div className="nas-maintenance">
                <div>
                  <strong>
                    {action === 'upgrade'
                      ? t('可升级至 ', 'Available update ') + (probe.targetVersion ?? '')
                      : t('版本一致，无需升级', 'This version is already installed')}
                  </strong>
                  <p className="subtle">
                    {t(
                      '安装时服务会短暂重启，保留原有登录、数据和端口。',
                      'Briefly restarts the service and keeps your sign-in, data and port.',
                    )}
                  </p>
                </div>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => run(async () => pair((await native.maintain(target())).endpoint))}
                >
                  {action === 'upgrade' ? t('升级安装', 'Upgrade') : t('覆盖安装', 'Reinstall')}
                </Button>
              </div>
            )}
          </>
        ) : probe ? (
          <>
            <div className="details checklist">
              <span>
                <Check /> {host} · {probe.arch}
              </span>
              <span>
                <Check />
                Docker {probe.docker} · Compose
              </span>
              <span>
                <Check />
                {probe.resume ? t('当前端口', 'Current port') : t('新端口', 'New port')} {probe.port}
              </span>
              {!probe.resume && (
                <span>
                  <Check />
                  {probe.imageReady
                    ? t('已找到本地镜像', 'Local image available')
                    : t('将下载服务镜像', 'Will download the service image')}
                </span>
              )}
            </div>
            {!probe.resume && (
              <p className="subtle">
                {t(
                  '会新建独立项目和存储卷，保留其他容器。请只在可信的家庭网络中使用。',
                  'Creates a separate project and volumes. Existing containers stay unchanged. Use on a trusted home network.',
                )}
              </p>
            )}
          </>
        ) : finger ? (
          <>
            <p>
              {t(
                '先和 NAS 管理页面或管理员核对 SSH 指纹。确认后才会发送登录信息并检查 Docker。',
                'Check this SSH fingerprint with your NAS or administrator before sending credentials and checking Docker.',
              )}
            </p>
            <div className="details">
              <b>
                {username}@{host}:{port}
              </b>
              <code>{finger}</code>
            </div>
            {mode === 'password' ? (
              <label>
                {t('NAS 密码', 'NAS password')}
                <Input
                  type="password"
                  required
                  autoComplete="off"
                  value={password}
                  onChange={(e) => pass(e.target.value)}
                />
              </label>
            ) : (
              <label>
                {t('私钥文件路径', 'Private key path')}
                <Input
                  value={key}
                  onChange={(e) => keyPath(e.target.value)}
                  placeholder={t('留空使用 SSH Agent', 'Leave blank for SSH agent')}
                />
              </label>
            )}
            <p className="subtle">
              {t(
                '只在本次安装时使用。不会保存 NAS 密码或把它交给 AI。',
                'Used only for this installation. The password stays out of storage and chat.',
              )}
            </p>
          </>
        ) : (
          <>
            <p className="subtle">
              {manual
                ? t(
                    '仅在 NAS 上还没有 Oh My Sage 时导入文件。已有服务请返回选择地址，或用 SSH 检查版本。',
                    'Import only for a new installation. For an existing service, go back to choose its address or check the version over SSH.',
                  )
                : t(
                    '先检查 NAS 上的 Docker 和已有服务，再选择连接或安装。',
                    'Check Docker and existing services on your NAS before you connect or install.',
                  )}
            </p>
            {hosts.length > 0 && (
              <div className="nas-list">
                {hosts.map((v) => (
                  <Button
                    type="button"
                    size="sm"
                    variant={host === v ? 'secondary' : 'outline'}
                    key={v}
                    onClick={() => setHost(v)}
                  >
                    <HardDrive />
                    {v}
                  </Button>
                ))}
              </div>
            )}
            <label>
              {t('NAS 局域网地址', 'Local NAS IP')}
              <Input
                value={host}
                required
                placeholder="192.168.1.10"
                onChange={(e) => setHost(e.target.value)}
              />
            </label>
            <label className="toggle">
              {t('安装方式', 'Method')}
              <Choose
                label={t('安装方式', 'Method')}
                value={mode}
                options={[
                  ['password', t('SSH 密码', 'SSH password')],
                  ['key', t('SSH 密钥', 'SSH key')],
                  ['manual', t('导入 Compose 文件', 'Import Compose file')],
                ]}
                change={(v) => {
                  clearError()
                  choose(v)
                  reset()
                }}
              />
            </label>
            {manual ? (
              <label>
                {t('新服务端口', 'New service port')}
                <Input
                  type="number"
                  min={1024}
                  max={65535}
                  value={webPort}
                  onChange={(e) => web(e.target.value)}
                  required
                />
              </label>
            ) : (
              <div className="inline-pair">
                <label>
                  {t('可使用 Docker 的 NAS 账号', 'NAS user with Docker access')}
                  <Input
                    required
                    autoComplete="off"
                    value={username}
                    onChange={(e) => user(e.target.value)}
                  />
                </label>
                <label>
                  {t('SSH 端口', 'SSH port')}
                  <Input
                    required
                    type="number"
                    min={1}
                    max={65535}
                    value={port}
                    onChange={(e) => setPort(e.target.value)}
                  />
                </label>
              </div>
            )}
          </>
        )}
        <div className="wizard-buttons">
          <Button
            type="button"
            variant="ghost"
            onClick={() => {
              clearError()
              if (finger) {
                reset()
              } else back()
            }}
          >
            {t('返回', 'Back')}
          </Button>
          <Button disabled={busy}>
            {busy ? (
              t('正在处理…', 'Working…')
            ) : plan ? (
              t('服务已启动，设置访问密码', 'Continue to password setup')
            ) : probe ? (
              <>
                <Server />
                {probe.existing
                  ? t('连接已有服务', 'Connect to this service')
                  : probe.resume
                    ? t('检查原安装', 'Check installation')
                    : t('安装服务', 'Install service')}
              </>
            ) : finger ? (
              <>
                <KeyRound />
                {t('指纹一致，检查环境', 'Trust and check')}
              </>
            ) : manual ? (
              <>
                <Download />
                {t('保存部署文件', 'Save Compose file')}
              </>
            ) : (
              <>
                {t('检查连接', 'Check connection')}
                <ArrowRight />
              </>
            )}
          </Button>
        </div>
      </fieldset>
      {error && (
        <div role="alert" className="warning">
          {error}
        </div>
      )}
    </form>
  )
}
