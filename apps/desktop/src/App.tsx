import { localAgents } from './lib/agent'
import { pristine } from '@/lib/rehearsal'
import { version } from '../package.json'
import { useEffect, useMemo, useRef, useState } from 'react'
import {
  Blocks,
  ChevronRight,
  LampDesk,
  Ellipsis,
  FlaskConical,
  MessageCircle,
  Monitor,
  Moon,
  PanelLeft,
  PanelRight,
  Settings2,
  House,
  SquarePen,
  Sun,
  Trash2,
  Workflow,
} from 'lucide-react'
import { motion, MotionConfig } from 'motion/react'
import { Toaster, toast } from 'sonner'
import { Chat, ModelEditor, type Model, type Progress, type Thread } from './components/Chat'
import { Preview } from './components/Preview'
import { Welcome, setupKey, assistantKey } from './components/Welcome'
import { agentName, initialModel } from './components/AgentChooser'
import { Library, Connections, serviceName } from './components/Library'
import type { SceneFile } from './components/AppScenes'
import { Dialog, DialogContent, DialogTitle } from './components/ui/dialog'
import { Sheet } from './components/Fields'
import { Button } from './components/ui/button'
import { Input } from './components/ui/input'
import { Settings, themes } from './components/Preferences'
import { preference, preferences, localeFor, type Page, type Preferences } from './lib/preferences'
import { useServiceMonitor } from './lib/useServiceMonitor'
import { useUpdates } from './lib/useUpdates'
import { native } from './lib/native'
import { launchStage } from './launch'
import { draftFrom, example, offline, type Text, type Draft, type Service } from './lib/model'
import type { ChatMessage } from './lib/chat'

type Modal = 'model' | 'prefs' | 'attach' | 'rename' | 'replace' | null
const zh: Text = (a) => a
const en: Text = (_, b) => b
const blank = (): Thread => ({ id: crypto.randomUUID(), name: '', messages: [] })
const historyKey = 'sage.desktop.history.v1'
function loadHistory(): Thread[] {
  try {
    const v = JSON.parse(localStorage.getItem(historyKey) ?? 'null')
    const saved: Thread[] = []
    const ids = new Set<string>()
    if (Array.isArray(v))
      for (const a of v) {
        if (
          !a?.id ||
          typeof a.id !== 'string' ||
          ids.has(a.id) ||
          Object.hasOwn(Object.prototype, a.id) ||
          typeof a.name !== 'string' ||
          !Array.isArray(a.messages)
        )
          continue
        const messages = a.messages.filter(
          (m: ChatMessage) =>
            Number.isSafeInteger(m?.seq) &&
            m.seq >= 0 &&
            ['user', 'assistant', 'compressed'].includes(m.role) &&
            typeof m.content === 'string' &&
            (m.toolCalls == null ||
              (Array.isArray(m.toolCalls) && m.toolCalls.every((c) => typeof c?.tool === 'string'))),
        )
        if (!messages.length) continue
        ids.add(a.id)
        const entry: Thread = {
          id: a.id,
          name: a.name,
          messages,
          tokens: Number.isSafeInteger(a.tokens) && a.tokens > 0 ? a.tokens : undefined,
          provider: typeof a.provider === 'string' ? a.provider : undefined,
          rate:
            a.rate &&
            ['tokens', 'requests'].includes(a.rate.name) &&
            Number.isFinite(a.rate.remaining) &&
            a.rate.remaining >= 0 &&
            a.rate.remaining <= 100 &&
            Number.isSafeInteger(a.rate.at)
              ? a.rate
              : undefined,
        }
        if (a.candidate)
          try {
            entry.candidate = draftFrom({ ...a.candidate, format: 'oh-my-sage/preview-1' }, a.name)
          } catch {
            /* Keep the transcript if only the saved draft is damaged. */
          }
        saved.push(entry)
      }
    if (saved.length) return saved
  } catch {}
  return [blank()]
}
const providerOf = (v: Model) => JSON.stringify([v.agent || v.baseURL, v.model])
function useMedia(query: string) {
  const media = useMemo(() => matchMedia(query), [query])
  const [matches, change] = useState(media.matches)
  useEffect(() => {
    const update = () => change(media.matches)
    media.addEventListener('change', update)
    return () => media.removeEventListener('change', update)
  }, [media])
  return matches
}

export function App() {
  const [prefs, setPrefs] = useState(preferences)
  return (
    <MotionConfig reducedMotion={prefs.quietMotion ? 'always' : 'user'}>
      <Workspace prefs={prefs} setPrefs={setPrefs} />
    </MotionConfig>
  )
}

function Workspace({
  prefs,
  setPrefs,
}: {
  prefs: Preferences
  setPrefs: React.Dispatch<React.SetStateAction<Preferences>>
}) {
  const locale = localeFor(prefs.language)
  const t = locale === 'zh' ? zh : en
  const updates = useUpdates(prefs.autoUpdate, t)
  const system = useMedia('(prefers-color-scheme: dark)')
  const compact = useMedia('(max-width: 639px)')
  const wide = useMedia('(min-width: 960px)')
  const rail = useMedia('(max-width: 1199px)')
  const [drawer, reveal] = useState(false)
  const [inspect, compare] = useState(false)
  useEffect(() => {
    reveal(false)
    compare(false)
  }, [compact, wide, rail])
  const dark = prefs.theme === 'auto' ? system : prefs.theme === 'dark'
  const [modal, show] = useState<Modal>(null)
  const [collapsed, toggle] = useState(false)
  const [page, navigate] = useState<Page>(prefs.startPage)
  const [visitedRules, keepEditor] = useState(prefs.startPage === 'rules')
  const [service, setService] = useState(offline)
  const scenes = useRef<SceneFile | undefined>(undefined)
  const connected = service.connected && service.responsive && !service.unavailable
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
      if (localAgents.includes(choice.agent) && typeof choice.model === 'string') {
        return {
          ...initialModel(choice.agent),
          model: choice.model,
          selected:
            choice.selected?.id === choice.model &&
            typeof choice.selected?.name === 'string' &&
            (Array.isArray(choice.selected.efforts) || Number.isFinite(choice.selected.contextWindow))
              ? choice.selected
              : undefined,
          options: choice.options,
        }
      }
    } catch {}
    return initialModel()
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
  const linked = attached
  const docked = page === 'chat' && linked && (wide ? !inspect : inspect)
  function go(next: Page) {
    if (next === 'rules') keepEditor(true)
    compare(false)
    navigate(next)
  }
  useEffect(() => () => abort.current?.abort(), [])
  useEffect(() => {
    document.documentElement.lang = locale === 'zh' ? 'zh-CN' : 'en'
    document.documentElement.classList.toggle('dark', dark)
    document.documentElement.classList.toggle('light', !dark)
    document.documentElement.classList.toggle('quiet-motion', prefs.quietMotion)
  }, [locale, dark, prefs.quietMotion])
  useEffect(() => {
    if (modal || wizard) return
    const open = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key === ',') {
        event.preventDefault()
        reveal(false)
        show('prefs')
      }
    }
    window.addEventListener('keydown', open)
    return () => window.removeEventListener('keydown', open)
  }, [modal, wizard])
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
        { id: 'devices', icon: LampDesk, name: t('设备', 'Devices') },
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
    const changed = providerOf(next) !== providerOf(config)
    let target = id
    if (next.agent)
      localStorage.setItem(
        assistantKey,
        JSON.stringify({
          agent: next.agent,
          model: next.model,
          selected: next.selected,
          options: next.options,
        }),
      )
    else localStorage.removeItem(assistantKey)
    if (changed && thread.messages.length) {
      target = fresh()
      write((q) => ({ ...q, [id]: '', [target]: ask }))
      if (attached) attach((p) => ({ ...p, [target]: attached }))
      toast.info(t('已换到新对话，旧记录留在原会话。', 'Started a fresh conversation for this provider.'))
    }
    allow((p) => ({ ...(changed ? {} : p), [target]: share ? attached : undefined }))
    setModel(next)
  }
  function loadDraft(d: Draft) {
    setDraft(d)
    go('preview')
    close()
    stage(undefined)
  }
  function openDraft(d: Draft) {
    if (
      draft !== d &&
      !pristine(draft) &&
      (!draft.example || JSON.stringify(draft) !== JSON.stringify(example(t)))
    ) {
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
    if ((!config.model && !config.agent) || (attached && !attached.example && !connected && !allowDraft)) {
      show('model')
      return
    }
    const provider = providerOf(config)
    const different = !!thread.messages.length && thread.provider !== provider
    const target = different ? fresh() : id
    const past = different ? [] : thread.messages
    if (different) {
      toast.info(
        t('已新建对话，旧记录不会发给当前助手。', 'Started a new chat without sharing earlier messages.'),
      )
      if (attached) attach((p) => ({ ...p, [target]: attached }))
      if (allowDraft) allow((p) => ({ ...p, [target]: attached }))
    }
    const flight = new AbortController()
    abort.current = flight
    setQuestion('')
    const status = { question: message, text: '', tools: [] as string[] }
    setProgress(status)
    let rate: Thread['rate']
    let tokens: number | undefined
    let all: ChatMessage[] = []
    let candidate = different ? undefined : thread.candidate
    let problem = ''
    try {
      const { streamChat } = await import('./lib/chat')
      for await (const e of streamChat({
        message,
        config,
        messages: past,
        draft: attached,
        locale,
        signal: flight.signal,
        allowReads: connected,
        allowDraft,
        onRateLimit: (v) => {
          rate = v
        },
        onUsage: (v) => {
          tokens = v
        },
        onMessages: (v) => {
          all = v
        },
        onDraft: (d) => {
          candidate = d
        },
      })) {
        if (e.type === 'error') {
          problem = e.error
          throw Error()
        }
        if (e.type === 'thinking') setProgress((p) => p && { ...p, text: p.text + e.content })
        if (e.type === 'tool_start') setProgress((p) => p && { ...p, tools: [...p.tools, e.tool] })
      }
      if (
        flight.signal.aborted ||
        !all.some((m) => m.role === 'assistant' && m.seq > (past.at(-1)?.seq ?? -1))
      )
        throw Error()
      store((prev) => [
        {
          id: target,
          rate,
          tokens,
          name: (!different && thread.name) || message.slice(0, 40),
          messages: all,
          candidate,
          provider,
        },
        ...prev.filter((a) => a.id !== target),
      ])
      if (candidate && candidate !== thread.candidate) {
        attach((p) => (p[target] === attached ? { ...p, [target]: candidate } : p))
        if (!connected) allow((p) => ({ ...p, [target]: candidate }))
      }
    } catch {
      write((q) => ({ ...q, [target]: [message, q[target]].filter(Boolean).join('\n') }))
      if (!flight.signal.aborted)
        fail(
          problem ||
            (config.agent
              ? t(
                  agentName(config.agent) +
                    ' 没有完成回复。请确认电脑上的助手已登录，或在设置里换一个可用的模型。',
                  agentName(config.agent) +
                    ' did not finish. Check its login or choose another available model.',
                )
              : t(
                  '没有收到完整回复，请检查地址、模型名称、密钥和工具调用支持。',
                  'Incomplete response. Check the URL, model ID, API key and tool support.',
                )),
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
  useEffect(() => {
    if (!wizard) launchStage('ready', t('正在打开工作区', 'Opening your workspace'))
  }, [wizard, t])
  useEffect(
    () =>
      native.watchWorker?.((event) => {
        setService((current) => {
          if (current.mode !== 'local' || !current.managed) return current
          if (event.state === 'running' && event.service) return event.service
          if (event.state === 'failed' || event.state === 'recovering')
            return { ...current, recovery: event.state, attempt: event.attempt, responsive: false }
          return current
        })
      }),
    [],
  )
  const checkService = useServiceMonitor(service, setService, !!wizard)
  const lastEditor = useRef<string | undefined>(undefined)
  useEffect(() => {
    if (connected || service.editorSession !== lastEditor.current)
      lastEditor.current = connected ? service.editorSession : undefined
  }, [connected, service.editorSession])
  // Keep an already opened editor across transient hub disconnections.
  const studioSession =
    connected || service.editorSession === lastEditor.current ? service.editorSession : undefined
  const Theme = prefs.theme === 'auto' ? Monitor : dark ? Moon : Sun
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
            go(wizard === 'first' ? prefs.startPage : 'chat')
          }}
        />
        <Toaster position="bottom-right" theme={dark ? 'dark' : 'light'} richColors />
      </>
    )
  const sidebar = (
    <aside
      onClick={(e) => {
        if ((e.target as Element).closest('button')) reveal(false)
      }}
    >
      <div className="brand">
        <img src="/mark.svg" alt="" width="27" height="27" /> Oh My Sage
      </div>
      <nav>
        <button
          className="nav-link fresh"
          aria-current={page === 'chat' && !thread.messages.length ? 'page' : undefined}
          title={newTitle}
          aria-label={newTitle}
          disabled={!!progress}
          onClick={fresh}
        >
          <SquarePen />
          {newTitle}
        </button>
        {views.map((v) => (
          <button
            key={v.id}
            title={v.name}
            aria-label={v.name}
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
        {page !== 'chat' && (!!progress || !!thread.messages.length || !!ask || !!attached) && (
          <button
            className="nav-link"
            aria-label={t('返回对话', 'Return to chat')}
            onClick={() => switchChat(id)}
          >
            <MessageCircle />
            {t('返回对话', 'Return to chat')}
          </button>
        )}
        {!threads.some((a) => a.messages.length) && (page === 'chat' || (!progress && !ask && !attached)) && (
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
        <Button
          className="settings-link"
          variant="ghost"
          aria-label={t('设置', 'Settings')}
          title={t('设置', 'Settings')}
          aria-keyshortcuts="Control+, Meta+,"
          onClick={() => show('prefs')}
        >
          <Settings2 />
          <span>{t('设置', 'Settings')}</span>
          <span className="build">{version}</span>
        </Button>
        <button
          className="status"
          aria-label={serviceName(t, service)}
          title={serviceName(t, service)}
          onClick={() => {
            if (!progress && !service.restoring && service.mode === 'offline') tour('again')
            else go('service')
          }}
        >
          <span className="status-icon">
            <House size={17} />
            <i className={connected ? 'online' : ''} />
          </span>
          <span>{serviceName(t, service)}</span>
          <ChevronRight size={14} />
        </button>
      </div>
    </aside>
  )
  const current = docked && linked ? linked : draft
  const previewPane = (
    <Preview
      connection={connected ? service.endpoint || service.mode : undefined}
      back={page === 'preview' ? () => go('rules') : undefined}
      t={t}
      d={current}
      change={(next) => {
        if (current === draft) setDraft(next)
        if (linked === current) attach((p) => ({ ...p, [id]: next }))
      }}
      replace={openDraft}
      discuss={() => {
        if (progress) {
          toast.info(t('请先等待当前回复完成', 'Wait for the active response'))
          return
        }
        const next = fresh()
        attach((a) => ({ ...a, [next]: current }))
        write((q) => ({
          ...q,
          [next]: t(
            '帮我解释这条规则的执行过程，看看哪里可以优化。',
            'Explain this rule and look for improvements.',
          ),
        }))
      }}
    />
  )
  return (
    <div className={'shell ' + (!rail && collapsed ? 'collapsed' : '')}>
      {!compact && sidebar}
      {drawer && (
        <Dialog open onOpenChange={reveal}>
          <DialogContent className="nav-drawer translate-x-0 translate-y-0" aria-describedby={undefined}>
            <DialogTitle className="sr-only">{t('导航', 'Navigation')}</DialogTitle>
            {sidebar}
          </DialogContent>
        </Dialog>
      )}
      <main>
        <div className="bar">
          <Button
            size="icon-sm"
            variant="ghost"
            aria-label={t('切换侧栏', 'Toggle sidebar')}
            onClick={() => (rail ? reveal(true) : toggle(!collapsed))}
          >
            <PanelLeft />
          </Button>
          <span className="bar-title">
            {page === 'chat' && title !== newTitle ? (
              title
            ) : (
              <>
                <span className="bar-brand">Oh My Sage</span>
                <span className="crumb">{title}</span>
              </>
            )}
          </span>
          <span className="spacer" />
          {page !== 'chat' && progress && (
            <Button variant="outline" size="sm" onClick={() => switchChat(id)}>
              {t('正在回复…', 'Responding…')}
            </Button>
          )}
          {page === 'chat' && linked && (
            <Button
              size="sm"
              variant={docked ? 'secondary' : 'ghost'}
              aria-pressed={!!docked}
              onClick={() => compare(!inspect)}
            >
              <PanelRight />
              {docked && !wide ? t('返回对话', 'Chat') : t('修改对比', 'Changes')}
            </Button>
          )}
          <Button
            size="icon-sm"
            variant="ghost"
            aria-label={t('切换主题', 'Change theme')}
            title={t('当前主题', 'Current theme') + ' · ' + themes(t).find((v) => v.id === prefs.theme)?.name}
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
        {visitedRules && (page === 'rules' || studioSession) && (
          <div className="viewport" hidden={page !== 'rules'}>
            <Library
              key={service.editorSession ?? 'no-session'}
              session={studioSession}
              checkService={() => checkService.current()}
              active={page === 'rules'}
              devices={false}
              scenes={scenes}
              t={t}
              connected={connected}
              connect={() => go('service')}
              open={openDraft}
            />
          </div>
        )}
        {page !== 'rules' && (
          <motion.div
            key={page}
            className={docked && !compact ? 'viewport with-changes' : 'viewport'}
            initial={{ opacity: 0, y: 3 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.15 }}
          >
            {page === 'chat' && (
              <Chat
                {...{ t, ask, thread, progress, config, attached, error, send }}
                write={setQuestion}
                detach={() => {
                  attach((p) => ({ ...p, [id]: undefined }))
                  allow((p) => ({ ...p, [id]: undefined }))
                  compare(false)
                }}
                changeModel={(next) =>
                  applyModel(
                    next,
                    providerOf(next) === providerOf(config) && !!attached && shared[id] === attached,
                  )
                }
                edit={() => show('model')}
                stop={() => abort.current?.abort()}
                attach={() => show('attach')}
                preview={(d) => (linked === d ? compare(!wide) : openDraft(d))}
                sample={() => openDraft(example(t))}
              />
            )}
            {docked &&
              (compact ? (
                <Dialog open onOpenChange={() => compare(false)}>
                  <DialogContent
                    className="changes-sheet translate-x-0 translate-y-0"
                    aria-describedby={undefined}
                  >
                    <DialogTitle>{t('修改对比', 'Changes')}</DialogTitle>
                    {previewPane}
                  </DialogContent>
                </Dialog>
              ) : (
                <section data-od-id="changes" className="changes" aria-label={t('修改对比', 'Changes')}>
                  {previewPane}
                </section>
              ))}
            {page === 'preview' && previewPane}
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
            {page === 'devices' && (
              <Library
                devices
                scenes={scenes}
                t={t}
                connected={connected}
                connect={() => go('service')}
                open={openDraft}
              />
            )}
          </motion.div>
        )}
      </main>
      {modal === 'model' && (
        <ModelEditor
          config={config}
          save={applyModel}
          draft={connected || attached?.example ? undefined : attached}
          t={t}
          close={close}
        />
      )}
      {modal === 'prefs' && (
        <Settings
          t={t}
          prefs={prefs}
          set={(change) => {
            setPrefs((current) => ({ ...current, ...change }))
            if (change.language && draft.example) {
              setDraft({
                ...draft,
                title: localeFor(change.language) === 'zh' ? '走廊感应灯' : 'Hallway light',
              })
            }
          }}
          pages={[['chat', newTitle], ...views.map((v) => [v.id, v.name] as [Page, string])]}
          updates={updates}
          agent={config.agent ? agentName(config.agent) : config.model}
          locked={!!progress}
          close={close}
          editModel={() => show('model')}
        />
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
