import { useEffect, useState } from 'react'
import {
  ArrowUpRight,
  ArrowUpCircle,
  Check,
  ChevronRight,
  CircleCheck,
  LoaderCircle,
  MessagesSquare,
  Monitor,
  Moon,
  Palette,
  RefreshCw,
  SlidersHorizontal,
  Sun,
  X,
} from 'lucide-react'
import { version } from '../../package.json'
import { Dialog, DialogClose, DialogContent, DialogTitle, DialogDescription } from './ui/dialog'
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs'
import { Button } from './ui/button'
import { Switch } from './ui/switch'
import { Choose } from './Fields'
import { Startup } from './Startup'
import { native } from '@/lib/native'
import type { Text } from '@/lib/model'
import type { Page, Preferences } from '@/lib/preferences'
import { updateError, type Updates } from '@/lib/useUpdates'
import './preferences.css'

type Props = {
  t: Text
  prefs: Preferences
  set: (v: Partial<Preferences>) => void
  pages: [Page, string][]
  close: () => void
  editModel: () => void
  agent: string
  locked: boolean
  updates: Updates
}

export const themes = (t: Text) => [
  { id: 'auto', name: t('跟随系统', 'System'), icon: Monitor },
  { id: 'light', name: t('浅色', 'Light'), icon: Sun },
  { id: 'dark', name: t('深色', 'Dark'), icon: Moon },
]

function UpdatePanel({ prefs, t, updates, set, locked }: Props) {
  const { info, busy, error, run } = updates
  const [supported, support] = useState<boolean>()
  useEffect(() => {
    let live = true
    void native.updateSupported().then(
      (v) => {
        if (live) support(v)
      },
      () => {
        if (live) support(false)
      },
    )
    return () => {
      live = false
    }
  }, [])
  const staging = busy === 'check' || busy === 'download' || busy === 'restart'
  const state =
    busy === 'check'
      ? t('正在检查更新…', 'Checking for updates…')
      : busy === 'download' || busy === 'restart'
        ? t('正在下载并校验安装包…', 'Downloading and verifying…')
        : info?.staged
          ? t('更新已就绪，退出应用时安装。', 'Ready to install when you quit.')
          : info?.available
            ? t('发现新版本 ', 'Version available ') + info.version
            : info
              ? t('已是最新版本', 'Up to date')
              : t('当前版本 ', 'Installed version ') + version
  const install = info?.available && info.canInstall
  return (
    <>
      <div className="prefs-release">
        <img src="/mark.svg" alt="" />
        <div>
          <strong>Oh My Sage {info && <span>{version}</span>}</strong>
          <p role="status" aria-live="polite">
            {staging ? <LoaderCircle className="animate-spin" /> : info && !error && <CircleCheck />}
            {state}
          </p>
        </div>
        {info?.available && !error ? (
          <Button
            size="sm"
            disabled={!!busy || (install && locked)}
            onClick={() => void run(install ? 'restart' : 'release')}
          >
            {install ? t('更新并重启', 'Install and restart') : t('前往下载', 'Download')}
          </Button>
        ) : (
          <Button size="sm" variant="outline" disabled={!!busy} onClick={() => void run('check')}>
            <RefreshCw />
            {t('检查更新', 'Check for updates')}
          </Button>
        )}
      </div>
      {error && (
        <p role="alert" className="warning">
          {updateError(error, t)}
        </p>
      )}
      <div className="prefs-group">
        <label className="toggle">
          <span>
            {t('自动更新', 'Automatic updates')}
            <small>
              {supported === false
                ? t(
                    '自动检查新版本。此版本需从发布页手动安装。',
                    'Check automatically. This copy requires manual installation from Releases.',
                  )
                : t(
                    '每天检查并下载新版本，退出应用时安装。',
                    'Check daily, download new versions and install when you quit.',
                  )}
            </small>
          </span>
          <Switch
            aria-label={t('自动更新', 'Automatic updates')}
            checked={prefs.autoUpdate}
            disabled={!!busy}
            onCheckedChange={async (v) => {
              if (!v && !(await run('cancel'))) return
              set({ autoUpdate: v })
            }}
          />
        </label>
        <button className="prefs-link" disabled={!!busy} onClick={() => void run('release')}>
          {t('查看版本记录', 'View release notes')} <ArrowUpRight />
        </button>
      </div>
      <small>
        {t(
          '这里只更新桌面应用，不会修改 NAS 上的服务。',
          'Desktop updates leave your NAS service unchanged.',
        )}
      </small>
    </>
  )
}

export function Settings(props: Props) {
  const { t, prefs, set, close, locked, agent, editModel, pages } = props
  const sections = [
    { id: 'general', title: t('常规', 'General'), icon: SlidersHorizontal },
    { id: 'appearance', title: t('外观', 'Appearance'), icon: Palette },
    { id: 'chat', title: t('助手与对话', 'Assistant & chats'), icon: MessagesSquare },
    { id: 'updates', title: t('软件更新', 'Software updates'), icon: ArrowUpCircle },
  ]
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <DialogContent className="prefs-dialog" showCloseButton={false}>
        <DialogDescription className="sr-only">
          {t('更改立即生效', 'Changes are applied immediately')}
        </DialogDescription>
        <Tabs orientation="vertical" defaultValue="general" className="prefs-layout">
          <div className="prefs-rail">
            <DialogTitle>{t('设置', 'Settings')}</DialogTitle>
            <TabsList aria-label={t('设置分类', 'Settings sections')}>
              {sections.map(({ id, title, icon: Icon }) => (
                <TabsTrigger key={id} value={id} title={title} aria-label={title}>
                  <Icon />
                  <span>{title}</span>
                  <b aria-hidden="true">
                    {id === 'general'
                      ? t('常规', 'General')
                      : id === 'appearance'
                        ? t('外观', 'Theme')
                        : id === 'chat'
                          ? t('对话', 'Chats')
                          : t('更新', 'Update')}
                  </b>
                  {id === 'updates' && props.updates.info?.available && <i />}
                </TabsTrigger>
              ))}
            </TabsList>
            <div className="prefs-signature">
              <img src="/mark.svg" alt="" />
              Oh My Sage <span>{version}</span>
            </div>
          </div>
          {sections.map(({ id, title }) => (
            <TabsContent key={id} value={id} className="prefs-pane">
              <h2>{title}</h2>
              {id === 'general' && (
                <>
                  <div className="prefs-group">
                    <div className="toggle">
                      <span>{t('语言', 'Language')}</span>
                      <Choose
                        label={t('语言', 'Language')}
                        value={prefs.language}
                        options={[
                          ['auto', t('跟随系统', 'System')],
                          ['zh', '简体中文'],
                          ['en', 'English'],
                        ]}
                        change={(language) => set({ language })}
                      />
                    </div>
                    <div className="toggle">
                      <span>{t('启动后打开', 'Open on launch')}</span>
                      <Choose
                        label={t('启动后打开', 'Open on launch')}
                        value={prefs.startPage}
                        options={pages}
                        change={(page) => set({ startPage: page as Page })}
                      />
                    </div>
                  </div>
                  <h3>{t('启动方式', 'Startup')}</h3>
                  <div className="prefs-group">
                    <Startup t={t} detailed />
                  </div>
                </>
              )}
              {id === 'appearance' && (
                <>
                  <div className="prefs-themes" role="group" aria-label={t('主题', 'Theme')}>
                    {themes(t).map(({ id: key, name, icon: Icon }) => (
                      <button
                        key={key}
                        aria-pressed={prefs.theme === key}
                        onClick={() => set({ theme: key })}
                      >
                        <span className={'prefs-demo ' + key} aria-hidden="true">
                          <i />
                          <i />
                          <i />
                          <i />
                          {prefs.theme === key && <Check />}
                        </span>
                        <span>
                          <Icon />
                          {name}
                        </span>
                      </button>
                    ))}
                  </div>
                  <div className="prefs-group">
                    <label className="toggle">
                      <span>
                        {t('减少动态效果', 'Reduce motion')}
                        <small>
                          {t(
                            '简化启动动画和页面切换。',
                            'Simplify the opening animation and page transitions.',
                          )}
                        </small>
                      </span>
                      <Switch
                        aria-label={t('减少动态效果', 'Reduce motion')}
                        checked={prefs.quietMotion}
                        onCheckedChange={(quietMotion) => set({ quietMotion })}
                      />
                    </label>
                  </div>
                </>
              )}
              {id === 'chat' && (
                <>
                  <div className="prefs-group">
                    <button className="prefs-link" disabled={locked} onClick={editModel}>
                      {t('对话模型', 'Chat model')}
                      <span>
                        {agent || t('选择助手', 'Choose assistant')} <ChevronRight />
                      </span>
                    </button>
                    <label className="toggle">
                      <span>
                        {t('在本机保留对话', 'Remember chats on this device')}
                        <small>
                          {t(
                            '对话和查询结果以明文保存在这台电脑上。关闭后清除已保存的历史。',
                            'Chats and tool results are stored locally in plain text. Turning this off clears saved history.',
                          )}
                        </small>
                      </span>
                      <Switch
                        aria-label={t('在本机保留对话', 'Remember chats on this device')}
                        checked={prefs.remember}
                        onCheckedChange={(remember) => set({ remember })}
                      />
                    </label>
                  </div>
                  <small>
                    {t(
                      '自填的模型密钥仅保留到退出应用。服务密码由系统凭据库管理。',
                      'Custom API keys last until you quit. Saved service credentials are managed by your system.',
                    )}
                  </small>
                </>
              )}
              {id === 'updates' && <UpdatePanel {...props} />}
            </TabsContent>
          ))}
        </Tabs>
        <DialogClose asChild>
          <Button
            className="prefs-close"
            size="icon-sm"
            variant="ghost"
            aria-label={t('关闭设置', 'Close settings')}
          >
            <X />
          </Button>
        </DialogClose>
      </DialogContent>
    </Dialog>
  )
}
