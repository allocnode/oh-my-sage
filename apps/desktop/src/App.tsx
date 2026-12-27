import { useEffect, useMemo, useRef, useState } from 'react'
import {
  Blocks,
  ChevronRight,
  Cpu,
  Ellipsis,
  FlaskConical,
  MessageCircle,
  Monitor,
  Moon,
  PanelLeft,
  Settings2,
  SquarePen,
  Sun,
  Trash2,
  Workflow,
} from 'lucide-react'
import { motion } from 'motion/react'
import { Toaster, toast } from 'sonner'
import { Chat, ModelEditor, type Model, type Progress, type Thread } from './components/Chat'
import { Preview } from './components/Preview'
import { Welcome, setupKey, assistantKey } from './components/Welcome'
import { agentName } from './components/AgentChooser'
import { Library, Connections, serviceName } from './components/Library'
import { Choose, Sheet } from './components/Fields'
import { Button } from './components/ui/button'
import { Input } from './components/ui/input'
import { Switch } from './components/ui/switch'
import { native } from './lib/native'
import { example, offline, type Text, type Draft, type Service } from './lib/model'
import type { ChatMessage } from './lib/chat'

type Page = 'chat' | 'rules' | 'preview' | 'devices' | 'service'
type Modal = 'model' | 'prefs' | 'attach' | 'rename' | 'replace' | null
const zh: Text = (a) => a
const en: Text = (_, b) => b
const blank = (): Thread => ({ id: crypto.randomUUID(), name: '', messages: [] })
const preference = 'sage.desktop.preferences.v1'
const historyKey = 'sage.desktop.history.v1'
function loadHistory(): Thread[] {
  try {
    const v = JSON.parse(localStorage.getItem(historyKey) ?? 'null')
    if (
      Array.isArray(v) &&
      v.length &&
      v.every((a) => typeof a?.name === 'string' && typeof a.id === 'string' && Array.isArray(a.messages))
    )
      return v
  } catch {}
  return [blank()]
}
function preferences() {
  try {
    const data = JSON.parse(localStorage.getItem(preference) ?? '{}')
    return {
      language: ['zh', 'en'].includes(data.language) ? String(data.language) : 'auto',
      theme: ['dark', 'light'].includes(data.theme) ? String(data.theme) : 'auto',
      remember: data.remember === true,
    }
  } catch {
    return { language: 'auto', theme: 'auto', remember: false }
  }
}

export function App() {
  const [prefs, setPrefs] = useState(preferences)
  const locale =
    prefs.language === 'auto'
      ? navigator.language.toLowerCase().startsWith('zh')
        ? 'zh'
        : 'en'
      : prefs.language === 'zh'
        ? 'zh'
        : 'en'
  const t = locale === 'zh' ? zh : en
  const [system, setSystem] = useState(() => matchMedia('(prefers-color-scheme: dark)').matches)
  const dark = prefs.theme === 'auto' ? system : prefs.theme === 'dark'
  const [modal, show] = useState<Modal>(null)
  const [collapsed, toggle] = useState(false)
  const [page, go] = useState<Page>('chat')
  const [service, setService] = useState(offline)
  const [threads, store] = useState(() => (prefs.remember ? loadHistory() : [blank()]))
  const [id, activate] = useState(threads[0].id)
  const thread = threads.find((a) => a.id === id) ?? threads[0]
  const [rename, setRename] = useState({ id: '', name: '' })
  const [wizard, tour] = useState<'first' | 'again' | null>(() =>
    localStorage.getItem(setupKey) === 'later' ? null : 'first',
  )
  const [config, setModel] = useState<Model>(() => {
    try {
      const choice = JSON.parse(localStorage.getItem(assistantKey) ?? '{}')
      if (['codex', 'opencode', 'claude'].includes(choice.agent) && typeof choice.model === 'string') {
        return { agent: choice.agent, model: choice.model, apiKey: '', baseURL: '', allowReads: false }
      }
    } catch {}
    return {
      model: '',
      apiKey: '',
      baseURL: 'https://api.openai.com/v1',
      allowReads: false,
    }
  })
  const [progress, setProgress] = useState<Progress>()
  const abort = useRef<AbortController | null>(null)
  const [error, fail] = useState('')
  const [questions, write] = useState<Record<string, string>>({})
  const [attachments, attach] = useState<Record<string, Draft | undefined>>({})
  const [shared, allow] = useState<Record<string, Draft | undefined>>({})
  const [draft, setDraft] = useState<Draft>(() => example(t))
  const [pending, stage] = useState<Draft>()
  const ask = questions[id] ?? ''
  const attached = attachments[id]
  const close = () => show(null)
  useEffect(() => {
    const media = matchMedia('(prefers-color-scheme: dark)')
    const change = () => setSystem(media.matches)
    media.addEventListener('change', change)
    return () => {
      media.removeEventListener('change', change)
      abort.current?.abort()
    }
  }, [])
  useEffect(() => {
    document.documentElement.lang = locale === 'zh' ? 'zh-CN' : 'en'
    document.documentElement.classList.toggle('dark', dark)
  }, [locale, dark])
  useEffect(() => {
    try {
      localStorage.setItem(preference, JSON.stringify(prefs))
      if (prefs.remember)
        localStorage.setItem(historyKey, JSON.stringify(threads.filter((a) => a.messages.length)))
      else localStorage.removeItem(historyKey)
    } catch {
      toast.error(t('本机存储不足，对话可能没有保存。', 'Local storage full. History may be incomplete.'))
    }
  }, [prefs, threads, t])
  const views = useMemo(
    () =>
      [
        { id: 'rules', icon: Workflow, name: t('自动化', 'Automations') },
        { id: 'preview', icon: FlaskConical, name: t('规则预演', 'Simulation') },
        { id: 'devices', icon: Cpu, name: t('设备', 'Devices') },
        { id: 'service', icon: Blocks, name: t('服务与 Agent', 'Services & agents') },
      ] as const,
    [t],
  )
  const newTitle = t('新对话', 'New chat')
  const title = page === 'chat' ? thread.name || newTitle : views.find((v) => v.id === page)?.name
  function switchChat(next: string) {
    if (progress && next !== id) return
    activate(next)
    go('chat')
    fail('')
  }
  function fresh() {
    const empty = threads.find((a) => !a.messages.length && !questions[a.id] && !attachments[a.id])
    const next = empty || blank()
    if (!empty) store([next, ...threads])
    switchChat(next.id)
    return next.id
  }
  function applyModel(next: Model, share: boolean) {
    const changed =
      config.baseURL !== next.baseURL ||
      config.agent !== next.agent ||
      (!!next.agent && next.model !== config.model)
    if (next.agent)
      localStorage.setItem(assistantKey, JSON.stringify({ agent: next.agent, model: next.model }))
    else localStorage.removeItem(assistantKey)
    if (changed && thread.messages.length) {
      const nextId = fresh()
      write((q) => ({ ...q, [nextId]: ask }))
      toast.info(t('已换到新对话，旧记录留在原会话。', 'Started a fresh conversation for this provider.'))
    }
    allow((p) => ({ ...(changed ? {} : p), [id]: share ? attached : undefined }))
    setModel(next)
  }
  function loadDraft(d: Draft) {
    setDraft(d)
    go('preview')
    close()
    stage(undefined)
  }
  function openDraft(d: Draft) {
    if (draft !== d && (!draft.example || JSON.stringify(draft) !== JSON.stringify(example(t)))) {
      stage(d)
      show('replace')
    } else loadDraft(d)
  }
  const setQuestion = (v: string) => {
    fail('')
    write((q) => ({ ...q, [id]: v }))
  }
  async function send() {
    const message = ask.trim()
    if (!message || abort.current) return
    const allowDraft = !!attached && attached === shared[id]
    if (
      (!config.model && !config.agent) ||
      (attached && !attached.example && !config.allowReads && !allowDraft)
    ) {
      show('model')
      return
    }
    const flight = new AbortController()
    abort.current = flight
    setQuestion('')
    const status = { question: message, text: '', tools: [] as string[] }
    setProgress(status)
    let all: ChatMessage[] = []
    let candidate = thread.candidate
    try {
      const { streamChat } = await import('./lib/chat')
      for await (const e of streamChat({
        message,
        config,
        messages: thread.messages,
        draft: attached,
        locale,
        signal: flight.signal,
        allowReads: config.allowReads,
        allowDraft,
        onMessages: (v) => {
          all = v
        },
        onDraft: (d) => {
          candidate = d
        },
      })) {
        if (e.type === 'error') throw Error()
        if (e.type === 'thinking') setProgress((p) => p && { ...p, text: p.text + e.content })
        if (e.type === 'tool_start') setProgress((p) => p && { ...p, tools: [...p.tools, e.tool] })
      }
      if (
        flight.signal.aborted ||
        !all.some((m) => m.role === 'assistant' && m.seq > (thread.messages.at(-1)?.seq ?? -1))
      )
        throw Error()
      store((prev) => [
        { id, name: thread.name || message.slice(0, 40), messages: all, candidate },
        ...prev.filter((a) => a.id !== id),
      ])
      if (candidate && candidate !== thread.candidate) {
        attach((p) => ({ ...p, [id]: candidate }))
        if (!config.allowReads) allow((p) => ({ ...p, [id]: candidate }))
      }
    } catch {
      write((q) => ({ ...q, [id]: q[id] || message }))
      if (!flight.signal.aborted)
        fail(
          config.agent
            ? t(
                agentName(config.agent) +
                  ' 没有完成回复。请确认电脑上的助手已登录，或在设置里换一个可用的模型。',
                agentName(config.agent) +
                  ' did not finish. Check its login or choose another available model.',
              )
            : t(
                '没有收到完整回复，请检查地址、模型名称、密钥和工具调用支持。',
                'Incomplete response. Check the URL, model ID, API key and tool support.',
              ),
        )
    } finally {
      setProgress(undefined)
      abort.current = null
    }
  }
  function updateService(s: Service) {
    if (s.endpoint !== service.endpoint || s.mode !== service.mode) {
      abort.current?.abort()
      allow({})
      setModel((c) => ({ ...c, allowReads: false }))
    }
    setService(s)
  }
  function remove() {
    const others = threads.filter((a) => a.id !== rename.id)
    if (!others.length) others.push(blank())
    if (rename.id === id) switchChat(others[0].id)
    attach((p) => ({ ...p, [rename.id]: undefined }))
    allow((p) => ({ ...p, [rename.id]: undefined }))
    write((q) => ({ ...q, [rename.id]: '' }))
    store(others)
    close()
  }
  const connected = service.connected && service.responsive && !service.unavailable
  useEffect(() => {
    if (
      wizard ||
      connected ||
      service.mode === 'offline' ||
      !['active', 'pending'].includes(service.autoLogin ?? '')
    )
      return
    let current = true
    let timer: ReturnType<typeof setTimeout>
    async function refresh() {
      try {
        const status = await native.status()
        if (current) setService(status)
      } catch {
        if (current) timer = setTimeout(refresh, 15000)
      }
    }
    timer = setTimeout(refresh, Math.max(4, Math.min(60, service.retryAfterSeconds ?? 8)) * 1000)
    return () => {
      current = false
      clearTimeout(timer)
    }
  }, [wizard, connected, service])
  const Theme = prefs.theme === 'auto' ? Monitor : dark ? Moon : Sun
  const themes: [string, string][] = [
    ['auto', t('跟随系统', 'System')],
    ['light', t('浅色', 'Light')],
    ['dark', t('深色', 'Dark')],
  ]
  if (wizard)
    return (
      <>
        <Welcome
          service={service}
          t={t}
          config={config}
          first={wizard === 'first'}
          update={updateService}
          done={(v) => {
            if (!localStorage.getItem(setupKey)) localStorage.setItem(setupKey, 'later')
            if (v) applyModel(v, false)
            tour(null)
            go('chat')
          }}
        />
        <Toaster position="bottom-right" theme={dark ? 'dark' : 'light'} richColors />
      </>
    )
  return (
    <div className={'shell ' + (collapsed ? 'collapsed' : '')}>
      <aside>
        <div className="brand">
          <img src="/mark.svg" alt="" width="27" height="27" /> Oh My Sage
        </div>
        <nav>
          <button className="nav-link fresh" disabled={!!progress} onClick={fresh}>
            <SquarePen />
            {newTitle}
          </button>
          {views.map((v) => (
            <button
              key={v.id}
              aria-current={page === v.id ? 'page' : undefined}
              className="nav-link"
              onClick={() => go(v.id)}
            >
              <v.icon />
              {v.name}
            </button>
          ))}
        </nav>
        <h3>{t('最近对话', 'Recent chats')}</h3>
        <div className="history">
          {page !== 'chat' && (
            <button className="nav-link" onClick={() => switchChat(id)}>
              <MessageCircle />
              {t('返回对话', 'Return to chat')}
            </button>
          )}
          {!threads.some((a) => a.messages.length) && page === 'chat' && (
            <small>{t('还没有对话', 'No conversations yet')}</small>
          )}
          {threads
            .filter((a) => a.messages.length)
            .map((a) => (
              <div
                className="history-row"
                key={a.id}
                aria-current={id === a.id && page === 'chat' ? 'page' : undefined}
              >
                <button disabled={!!progress} title={a.name} onClick={() => switchChat(a.id)}>
                  {a.name}
                </button>
                <Button
                  size="icon-sm"
                  variant="ghost"
                  disabled={!!progress}
                  aria-label={t('管理对话', 'Manage chat')}
                  onClick={() => {
                    setRename({ id: a.id, name: a.name })
                    show('rename')
                  }}
                >
                  <Ellipsis />
                </Button>
              </div>
            ))}
        </div>
        <div className="sidebar-bottom">
          <button
            className="status"
            onClick={() => {
              if (!progress && service.mode === 'offline') tour('again')
              else go('service')
            }}
          >
            <i className={connected ? 'online' : ''} />
            {serviceName(t, service)}
          </button>
          <Button
            size="icon-sm"
            variant="ghost"
            aria-label={t('设置', 'Settings')}
            onClick={() => show('prefs')}
          >
            <Settings2 />
          </Button>
        </div>
      </aside>
      <main>
        <div className="bar">
          <Button
            size="icon-sm"
            variant="ghost"
            aria-label={t('切换侧栏', 'Toggle sidebar')}
            onClick={() => toggle(!collapsed)}
          >
            <PanelLeft />
          </Button>
          <span className="bar-title">{title}</span>
          <span className="spacer" />
          {page !== 'chat' && progress && (
            <Button variant="outline" size="sm" onClick={() => switchChat(id)}>
              {t('正在回复…', 'Responding…')}
            </Button>
          )}
          <span className="build">
            0.8.0 <span>{t('试用版', 'Preview')}</span>
          </span>
          <Button
            size="icon-sm"
            variant="ghost"
            aria-label={t('切换主题', 'Change theme')}
            title={t('当前主题', 'Current theme') + ' · ' + themes.find((v) => v[0] === prefs.theme)?.[1]}
            onClick={() =>
              setPrefs({
                ...prefs,
                theme:
                  prefs.theme === 'auto'
                    ? dark
                      ? 'light'
                      : 'dark'
                    : prefs.theme === 'light'
                      ? 'dark'
                      : 'auto',
              })
            }
          >
            <Theme />
          </Button>
        </div>
        <motion.div
          key={page}
          className="viewport"
          initial={{ opacity: 0, y: 3 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.15 }}
        >
          {page === 'chat' && (
            <Chat
              {...{ t, ask, thread, progress, config, attached, error, send }}
              write={setQuestion}
              detach={() => attach((p) => ({ ...p, [id]: undefined }))}
              edit={() => show('model')}
              stop={() => abort.current?.abort()}
              attach={() => show('attach')}
              preview={openDraft}
              sample={() => openDraft(example(t))}
            />
          )}
          {page === 'preview' && (
            <Preview
              t={t}
              d={draft}
              change={setDraft}
              replace={openDraft}
              discuss={() => {
                if (progress) {
                  toast.info(t('请先等待当前回复完成', 'Wait for the active response'))
                  return
                }
                const next = fresh()
                attach((a) => ({ ...a, [next]: draft }))
                write((q) => ({
                  ...q,
                  [next]: t(
                    '帮我解释这条规则的执行过程，看看哪里可以优化。',
                    'Explain this rule and look for improvements.',
                  ),
                }))
              }}
            />
          )}
          {page === 'service' && (
            <Connections
              t={t}
              s={service}
              update={updateService}
              locked={!!progress}
              setup={() => tour('again')}
              model={() => show('model')}
            />
          )}
          {(page === 'devices' || page === 'rules') && (
            <Library
              devices={page === 'devices'}
              t={t}
              connected={connected}
              connect={() => go('service')}
              open={openDraft}
            />
          )}
        </motion.div>
      </main>
      {modal === 'model' && (
        <ModelEditor
          config={config}
          save={applyModel}
          draft={attached?.example ? undefined : attached}
          t={t}
          close={close}
        />
      )}
      {modal === 'prefs' && (
        <Sheet close={close} title={t('设置', 'Settings')} description="Oh My Sage · 0.8.0 Preview">
          <div className="stack">
            <label className="toggle">
              {t('语言', 'Language')}
              <Choose
                label={t('语言', 'Language')}
                value={prefs.language}
                options={[
                  ['auto', t('跟随系统', 'System')],
                  ['zh', '简体中文'],
                  ['en', 'English'],
                ]}
                change={(language) => {
                  setPrefs({ ...prefs, language })
                  if (draft.example)
                    setDraft({
                      ...draft,
                      title:
                        language === 'zh' || (language === 'auto' && navigator.language.startsWith('zh'))
                          ? '走廊感应灯'
                          : 'Hallway light',
                    })
                }}
              />
            </label>
            <label className="toggle">
              {t('外观', 'Appearance')}
              <Choose
                label={t('外观', 'Appearance')}
                value={prefs.theme}
                options={themes}
                change={(theme) => setPrefs({ ...prefs, theme })}
              />
            </label>
            <label className="toggle">
              {t('在本机保留对话', 'Remember chats on this device')}
              <Switch
                checked={prefs.remember}
                onCheckedChange={(remember) => setPrefs({ ...prefs, remember })}
              />
            </label>
            <p className="subtle">
              {t(
                '历史记录含工具返回的家庭数据，以明文保存在本机。关闭后清除已保存的记录。自填的模型密钥仅保留到退出应用。服务连接可另存到系统凭据库。',
                'History includes tool results stored locally in plain text. Turning this off clears saved history. Custom model keys stay in memory. Service credentials can be saved in the system store.',
              )}
            </p>
            <Button variant="outline" disabled={!!progress} onClick={() => show('model')}>
              {t('对话模型', 'Chat model')}
              <ChevronRight />
            </Button>
          </div>
        </Sheet>
      )}
      {modal === 'attach' && (
        <Sheet
          close={close}
          title={t('添加上下文', 'Add context')}
          description={t(
            '模型可以读取所选草稿并预演修改。',
            'The model can inspect the attached draft and simulate edits.',
          )}
        >
          <button
            className="row-link"
            onClick={() => {
              attach((p) => ({ ...p, [id]: draft }))
              close()
            }}
          >
            <FlaskConical />
            {draft.title}
            <ChevronRight />
          </button>
          <button
            className="row-link"
            onClick={() => {
              close()
              go('rules')
            }}
          >
            <Workflow />
            {t('从中枢选择规则', 'Browse hub automations')}
            <ChevronRight />
          </button>
        </Sheet>
      )}
      {modal === 'rename' && (
        <Sheet
          close={close}
          title={t('管理对话', 'Manage chat')}
          description={t('删除后无法恢复。', 'Deletion is permanent.')}
        >
          <Input
            aria-label={t('标题', 'Title')}
            value={rename.name}
            onChange={(e) => setRename({ ...rename, name: e.target.value })}
          />
          <div className="end">
            <Button variant="ghost" onClick={remove}>
              <Trash2 />
              {t('删除对话', 'Delete chat')}
            </Button>
            <Button
              disabled={!rename.name.trim()}
              onClick={() => {
                store(threads.map((a) => (a.id === rename.id ? { ...a, name: rename.name.trim() } : a)))
                close()
              }}
            >
              {t('保存', 'Save')}
            </Button>
          </div>
        </Sheet>
      )}
      {modal === 'replace' && pending && (
        <Sheet
          close={close}
          title={t('替换当前草稿？', 'Replace current draft?')}
          description={t('未另存的修改将丢失。', 'Unsaved edits will be lost.')}
        >
          <div className="end">
            <Button variant="outline" onClick={close}>
              {t('取消', 'Cancel')}
            </Button>
            <Button onClick={() => loadDraft(pending)}>{t('替换', 'Replace')}</Button>
          </div>
        </Sheet>
      )}
      <Toaster position="bottom-right" theme={dark ? 'dark' : 'light'} richColors />
    </div>
  )
}
