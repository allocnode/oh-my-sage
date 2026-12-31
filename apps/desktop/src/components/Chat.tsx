import { lazy, Suspense, useEffect, useRef, useState } from 'react'
import {
  ArrowUp,
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  CircleCheck,
  Copy,
  CornerDownLeft,
  FileText,
  Lightbulb,
  LoaderCircle,
  Wind,
  Plus,
  RotateCcw,
  Square,
  Workflow,
  X,
} from 'lucide-react'
import { toast } from 'sonner'
import { LivingRoom } from './LivingRoom'
import { Button } from './ui/button'
import { AgentChooser, agentName, applyCheckedModel } from './AgentChooser'
import { Switch } from './ui/switch'
import { Sheet } from './Fields'
import type { ChatMessage, ChatConfig } from '@/lib/chat'
import type { Draft, Text } from '@/lib/model'

export type Thread = {
  id: string
  name: string
  messages: ChatMessage[]
  candidate?: Draft
  provider?: string
}
export type Progress = { question: string; text: string; tools: string[] }
export type Model = ChatConfig
const RichText = lazy(() => import('./RichText'))
export function ModelEditor({
  config,
  t,
  save,
  close,
  draft,
}: {
  config: Model
  t: Text
  save: (v: Model, share: boolean) => void
  close: () => void
  draft?: Draft
}) {
  const [form, set] = useState(config)
  const [share, permit] = useState(false)
  return (
    <Sheet
      title={t('对话模型', 'Chat model')}
      description={t(
        '选择帮你处理米家自动化的助手。',
        'Choose an assistant for your Xiaomi Home automations.',
      )}
      close={close}
    >
      <form
        className="stack agent-form"
        onSubmit={async (e) => {
          e.preventDefault()
          try {
            await applyCheckedModel(form, (next) => {
              save(next, !!draft && share)
              close()
            })
          } catch {
            toast.error(
              t(
                '检查模型名和 API 基础地址，无需填写 /chat/completions。',
                'Check the model ID and base URL. Omit /chat/completions.',
              ),
            )
          }
        }}
      >
        <AgentChooser
          t={t}
          config={form}
          change={(v) => {
            if (v.agent !== form.agent || v.baseURL !== form.baseURL || v.model !== form.model) permit(false)
            set(v)
          }}
        />
        {draft && (
          <label className="toggle">
            {t('仅分享附加的草稿', 'Share the attached draft only')}
            <Switch checked={share} onCheckedChange={permit} />
          </label>
        )}
        <div className="end">
          <Button type="button" variant="outline" onClick={close}>
            {t('取消', 'Cancel')}
          </Button>
          <Button>{t('应用', 'Apply')}</Button>
        </div>
      </form>
    </Sheet>
  )
}

function toolTitle(s: string, t: Text) {
  const map: Record<string, string> = {
    get_devices: t('查询设备', 'List devices'),
    get_rooms: t('查看房间', 'List rooms'),
    health_check: t('检查家庭状态', 'Check home health'),
    get_data_sources: t('查看本地连接', 'Check local routes'),
    get_properties: t('读取设备属性', 'Read device values'),
    get_history: t('查询本地历史', 'Read local history'),
    trace: t('追踪自动化', 'Trace automation'),
    snapshot: t('记录当前状态', 'Capture state'),
    compare_snapshot: t('对比两次状态', 'Compare states'),
    control_capabilities: t('查看可用控制', 'Inspect controls'),
    get_device: t('核对设备接口', 'Inspect device'),
    get_graphs: t('读取自动化', 'List automations'),
    get_graph: t('读取规则', 'Read rule'),
    get_draft: t('查看草稿', 'Inspect draft'),
    create_draft: t('新建草稿', 'Create draft'),
    revise_draft: t('修改草稿', 'Edit draft'),
    preview_delay: t('预演延时', 'Simulate delay'),
    get_log: t('查运行日志', 'Read logs'),
    query_rules: t('查找关联规则', 'Find related rules'),
    get_variables: t('读取变量', 'Read variables'),
    validate_graph: t('校验卡片', 'Validate cards'),
    validate_graph_capabilities: t('校验设备能力', 'Validate capabilities'),
    check_layout: t('检查卡片布局', 'Check layout'),
  }
  const name = s.replace(/^mijia_/, '')
  return Object.hasOwn(map, name) ? map[name] : name.replaceAll('_', ' ')
}
function Reply({ text, t }: { text: string; t: Text }) {
  return (
    <div className="reply">
      <div className="prose">
        <Suspense fallback={text}>
          <RichText text={text} />
        </Suspense>
      </div>
      <Button
        size="icon-sm"
        variant="ghost"
        aria-label={t('复制回复', 'Copy response')}
        onClick={() =>
          navigator.clipboard
            .writeText(text)
            .then(() => toast.success(t('已复制', 'Copied')))
            .catch(() => toast.error(t('无法访问剪贴板', 'Clipboard unavailable')))
        }
      >
        <Copy />
      </Button>
    </div>
  )
}

export function Chat({
  t,
  thread,
  progress,
  config,
  attached,
  detach,
  edit,
  send,
  stop,
  ask,
  write,
  preview,
  sample,
  attach,
  error,
}: {
  t: Text
  thread: Thread
  progress?: Progress
  config: Model
  attached?: Draft
  detach: () => void
  edit: () => void
  send: () => void
  stop: () => void
  ask: string
  write: (v: string) => void
  preview: (d: Draft) => void
  sample: () => void
  attach: () => void
  error: string
}) {
  const output = useRef<HTMLDivElement>(null)
  const box = useRef<HTMLTextAreaElement>(null)
  const follow = useRef(true)
  useEffect(() => {
    follow.current = true
    box.current?.focus()
  }, [thread.id])
  useEffect(() => {
    if (output.current && follow.current) output.current.scrollTop = output.current.scrollHeight
  }, [progress, thread, error])
  useEffect(() => {
    if (box.current) {
      box.current.style.height = 'auto'
      box.current.style.height = Math.min(box.current.scrollHeight, 150) + 'px'
    }
  }, [ask])
  const empty = !thread.messages.length && !progress && !error
  const setQuestion = (q: string) => {
    write(q)
    box.current?.focus()
  }
  const submit = () => {
    if (!progress && ask.trim()) {
      follow.current = true
      send()
    }
  }
  return (
    <div className={'chat ' + (empty ? 'welcome' : 'ongoing')}>
      {empty ? (
        <div className="welcome-title">
          <div>
            <h1>{t('想让家里自动做些什么？', 'What should your home do?')}</h1>
            <p>
              {t(
                '说说你的想法，或者一起找找哪条规则出了问题。',
                'Plan a routine or work out why something went wrong.',
              )}
            </p>
          </div>
          <LivingRoom />
        </div>
      ) : (
        <div
          className="messages"
          ref={output}
          onScroll={(e) => {
            const m = e.currentTarget
            follow.current = m.scrollHeight - m.scrollTop - m.clientHeight < 80
          }}
        >
          <div className="writing">
            {thread.messages
              .filter((m) => m.role !== 'compressed')
              .map((m) =>
                m.role === 'user' ? (
                  <div className="question" key={m.seq}>
                    {m.content}
                  </div>
                ) : (
                  <div key={m.seq}>
                    {m.toolCalls?.map((a, i) => (
                      <div className="tool" key={i}>
                        {a.success ? <CircleCheck /> : <X />}
                        {toolTitle(a.tool, t)}
                      </div>
                    ))}
                    {m.content && <Reply text={m.content} t={t} />}
                  </div>
                ),
              )}
            {progress && (
              <div aria-live="polite">
                <div className="question">{progress.question}</div>
                {progress.tools.map((tool, i) => (
                  <div className="tool" key={i}>
                    <ChevronRight />
                    {toolTitle(tool, t)}
                  </div>
                ))}
                {progress.text ? (
                  <Reply text={progress.text} t={t} />
                ) : (
                  <div className="tool">
                    <LoaderCircle className="animate-spin" />
                    {t('正在处理…', 'Working…')}
                  </div>
                )}
              </div>
            )}
            {!progress && thread.candidate && (
              <button className="candidate" onClick={() => preview(thread.candidate!)}>
                <Workflow />
                {thread.candidate.title}
                <span className="spacer" />
                {t('对比修改', 'Compare')}
                <ChevronRight />
              </button>
            )}
            {error && (
              <div role="alert" className="warning">
                {error}
                <Button size="sm" variant="ghost" onClick={submit}>
                  <RotateCcw />
                  {t('重试', 'Retry')}
                </Button>
              </div>
            )}
          </div>
        </div>
      )}
      <div className="composer-wrap">
        <div className="composer">
          {attached && (
            <button className="attachment" disabled={!!progress} onClick={detach}>
              <FileText />
              {attached.title}
              <X />
            </button>
          )}
          <textarea
            ref={box}
            rows={2}
            value={ask}
            aria-label={t('消息', 'Message')}
            placeholder={t(
              '比如，睡前帮我检查门窗有没有关好…',
              'For example, check the doors and windows at bedtime…',
            )}
            onChange={(e) => write(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                e.preventDefault()
                submit()
              }
            }}
          />
          <div className="actions">
            <Button
              className="round"
              size="icon-sm"
              variant="ghost"
              disabled={!!progress}
              onClick={attach}
              title={t('附加规则草稿', 'Attach rule draft')}
              aria-label={t('附加规则草稿', 'Attach rule draft')}
            >
              <Plus />
            </Button>
            <Button variant="ghost" size="sm" disabled={!!progress} onClick={edit}>
              <span className="model-name" title={config.agent ? config.model : undefined}>
                {config.agent
                  ? [agentName(config.agent), config.selected?.name || config.model, config.options?.effort]
                      .filter(Boolean)
                      .join(' · ')
                  : config.model || t('设置模型', 'Set up model')}
              </span>
              <ChevronDown />
            </Button>
            <span className="spacer" />
            {progress ? (
              <Button className="round" size="icon" title={t('停止', 'Stop')} onClick={stop}>
                <Square fill="currentColor" />
              </Button>
            ) : (
              <Button
                className="round"
                size="icon"
                aria-label={t('发送', 'Send')}
                disabled={!ask.trim()}
                onClick={submit}
              >
                <ArrowUp strokeWidth={2.4} />
              </Button>
            )}
          </div>
        </div>
        {empty ? (
          <div className="starters">
            <button onClick={sample} aria-label={t('试试走廊灯预演', 'Simulate a hallway light')}>
              <i>
                <Lightbulb />
              </i>
              <span>
                <b>{t('试试走廊灯预演', 'Simulate a hallway light')}</b>
                <small>{t('看看调长延时会怎样', 'Compare two delays')}</small>
              </span>
              <ArrowUpRight />
            </button>
            <button
              onClick={() =>
                setQuestion(
                  t(
                    '帮我找出会关客厅灯的自动化，看看哪条会在我看电影时误关灯。',
                    'Find rules that turn off the living room light while I’m watching a movie.',
                  ),
                )
              }
            >
              <i>
                <Workflow />
              </i>
              <span>
                <b>{t('排查误关灯', 'Troubleshoot a rule')}</b>
                <small>{t('看电影时，灯怎么灭了？', 'Why did the lights go out?')}</small>
              </span>
              <CornerDownLeft />
            </button>
            <button
              onClick={() =>
                setQuestion(
                  t(
                    '洗澡时湿度超过 75% 就开排风扇，降到 60% 以下持续 5 分钟再关。我手动打开时别替我关。先帮我检查需要哪些设备和条件。',
                    'Start the fan above 75% humidity. After five minutes below 60%, stop it unless I turned it on manually. Check the devices and conditions first.',
                  ),
                )
              }
            >
              <i>
                <Wind />
              </i>
              <span>
                <b>{t('设计浴室排风', 'Plan a bathroom fan')}</b>
                <small>{t('洗完澡，等湿度降了再关', 'Wait for the steam to clear')}</small>
              </span>
              <CornerDownLeft />
            </button>
          </div>
        ) : (
          <p className="footnote">
            {t(
              '对话中可以查看和预演自动化，不会改动中枢里的规则。',
              'Chat can inspect and simulate rules without changing them on the hub.',
            )}
          </p>
        )}
      </div>
    </div>
  )
}
