import { useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import {
  Check,
  ChevronDown,
  CircleCheck,
  RefreshCw,
  Search,
  Asterisk,
  Terminal,
  SquareCode,
  Orbit,
  Eclipse,
  Hexagon,
  MessagesSquare,
  Waves,
  Bot,
  Cable,
} from 'lucide-react'
import { Input } from './ui/input'
import { Button } from './ui/button'
import type { Model } from './Chat'
import type { Text } from '@/lib/model'
import {
  localAgents as agents,
  assistants,
  type LocalAgent,
  type ModelInfo,
  type AgentOptions,
} from '@/lib/agent'
import { native } from '@/lib/native'
import './agents.css'

export function AgentIcon({ id }: { id?: string }) {
  const icons = {
    codex: Terminal,
    claude: Asterisk,
    opencode: SquareCode,
    agy: Orbit,
    grok: Eclipse,
    qwen: Hexagon,
    doubao: MessagesSquare,
    dsh: Waves,
    copilot: Bot,
  }
  const Icon = id && Object.hasOwn(icons, id) ? icons[id as LocalAgent] : Cable
  return (
    <i className="agent-icon" aria-hidden>
      <Icon size={17} />
    </i>
  )
}

export function agentName(id: string) {
  if (id === 'agy') return assistants.agy.name + ' (agy)'
  return Object.hasOwn(assistants, id) ? assistants[id as LocalAgent].name : id
}

export function normalizeModel(config: Model): Model {
  if (config.agent) {
    if (!agents.includes(config.agent)) throw Error('invalid_model')
    return { ...config, model: config.model.trim(), apiKey: '', baseURL: '' }
  }
  const model = config.model.trim()
  if (
    (config.temperature != null && !(config.temperature >= 0 && config.temperature <= 2)) ||
    (config.topP != null && !(config.topP >= 0 && config.topP <= 1)) ||
    (config.maxTokens != null &&
      (!Number.isInteger(config.maxTokens) || config.maxTokens < 1 || config.maxTokens > 1000000))
  )
    throw Error('invalid_model')
  const url = new URL(config.baseURL)
  if (
    !model ||
    !['https:', 'http:'].includes(url.protocol) ||
    url.username ||
    url.password ||
    url.search ||
    url.hash ||
    /\/chat\/completions\/?$/.test(url.pathname)
  )
    throw Error('invalid_model')
  return { ...config, model, baseURL: url.href.replace(/\/$/, '') }
}

export async function applyCheckedModel(config: Model, apply: (model: Model) => void) {
  const next = normalizeModel(config)
  if (!next.agent && isTauri()) await native.validateModel(next.baseURL, next.model, next.apiKey)
  apply(next)
}

type Props = { config: Model; change: (config: Model) => void; t: Text }
const defaultUrl = 'https://api.openai.com/v1'

const endpoints = [
  ['OpenAI', defaultUrl],
  ['DeepSeek', 'https://api.deepseek.com/v1'],
  ['千问 · Qwen', 'https://dashscope.aliyuncs.com/compatible-mode/v1'],
  ['豆包 · Ark', 'https://ark.cn-beijing.volces.com/api/v3'],
]
export const names: Record<string, string> = {
  none: '关闭',
  off: '关闭',
  minimal: '最低',
  low: '低',
  medium: '中',
  high: '高',
  xhigh: '很高',
  max: '最高',
  ultra: '超高',
  persistent: '持续',
  auto: '自动',
  concise: '简短',
  detailed: '详细',
}
function Options({
  label,
  values,
  value,
  defaultValue,
  set,
  t,
}: {
  label: string
  values: string[]
  value?: string
  defaultValue?: string | null
  set: (v?: string) => void
  t: Text
}) {
  const name = (x: string) => t(Object.hasOwn(names, x) ? names[x] : x, x)
  return (
    <label className="model-option">
      {label}
      <select value={value || ''} onChange={(e) => set(e.target.value || undefined)}>
        <option value="">
          {t('默认', 'Default')}
          {defaultValue ? ' · ' + name(defaultValue) : ''}
        </option>
        {values.map((v) => (
          <option value={v} key={v}>
            {name(v)}
          </option>
        ))}
      </select>
    </label>
  )
}

function revealSettings({ currentTarget: details }: { currentTarget: HTMLDetailsElement }) {
  if (details.open) requestAnimationFrame(() => details.scrollIntoView?.({ block: 'nearest' }))
}

function ApiFields(props: Props) {
  const { config, change, t } = props
  const setUrl = (baseURL: string) => change({ ...config, baseURL, apiKey: '', selected: undefined })
  return (
    <div className="agent-api">
      <div className="endpoint-presets">
        {endpoints.map(([label, url]) => (
          <button
            type="button"
            key={url}
            aria-pressed={config.baseURL === url}
            onClick={() => {
              if (config.baseURL !== url) setUrl(url)
            }}
          >
            {label}
          </button>
        ))}
      </div>
      <label>
        {t('接口地址', 'Base URL')}
        <Input
          type="url"
          value={config.baseURL}
          placeholder={defaultUrl}
          required
          onChange={(e) => setUrl(e.target.value)}
        />
      </label>
      <label>
        {t('API 密钥', 'API key')}
        <Input
          type="password"
          value={config.apiKey}
          autoComplete="off"
          placeholder={t('仅本次使用，本地模型可留空', 'This session only. Optional locally.')}
          onChange={(e) => change({ ...config, apiKey: e.target.value })}
        />
      </label>
      <label>
        {t('模型名称', 'Model ID')}
        <Input
          required
          value={config.model}
          autoComplete="off"
          placeholder={t('手填或从列表选择', 'Type or choose a model')}
          maxLength={512}
          onChange={(e) => change({ ...config, model: e.target.value, selected: undefined })}
        />
      </label>
      {isTauri() && <ModelList {...props} />}
      <details className="model-more" onToggle={revealSettings}>
        <summary>{t('更多参数', 'More options')}</summary>
        <div className="model-fields">
          {(
            [
              ['temperature', t('温度', 'Temperature'), 0, 2],
              ['topP', 'Top P', 0, 1],
              ['maxTokens', t('最大输出长度', 'Max output tokens'), 1, 1000000],
            ] as const
          ).map(([key, label, min, max]) => (
            <label key={key}>
              {label}
              <Input
                type="number"
                placeholder={t('默认', 'Default')}
                min={min}
                max={max}
                step={min ? 1 : 'any'}
                value={config[key] ?? ''}
                onChange={(e) =>
                  change({ ...config, [key]: e.target.value === '' ? undefined : e.target.valueAsNumber })
                }
              />
            </label>
          ))}
          <Options
            t={t}
            label={t('思考强度', 'Reasoning effort')}
            values={['none', 'minimal', 'low', 'medium', 'high', 'xhigh']}
            value={config.reasoningEffort}
            set={(reasoningEffort) => change({ ...config, reasoningEffort })}
          />
        </div>
        <p className="subtle">
          {t(
            '留空会沿用服务商默认值。可用参数因模型而异。',
            'Leave blank for provider defaults. Support varies by model.',
          )}
        </p>
      </details>
    </div>
  )
}

function ModelOptions({ config, change, t, model }: Props & { model: ModelInfo }) {
  const options = config.options ?? {}
  const update = (next: AgentOptions) =>
    change({ ...config, selected: model, options: { ...options, ...next } })
  return (
    <>
      {!!model.efforts?.length && (
        <Options
          label={t('思考强度', 'Reasoning effort')}
          values={model.efforts}
          t={t}
          defaultValue={model.defaultEffort}
          value={options.effort}
          set={(effort) => update({ effort })}
        />
      )}
      {(model.verbosity || model.summary || model.fast) && (
        <details className="model-more" onToggle={revealSettings}>
          <summary>{t('更多参数', 'More options')}</summary>
          <div className="model-fields">
            {model.verbosity && (
              <Options
                t={t}
                label={t('回答详略', 'Verbosity')}
                values={['low', 'medium', 'high']}
                value={options.verbosity}
                set={(verbosity) => update({ verbosity })}
              />
            )}
            {model.summary && (
              <Options
                t={t}
                label={t('思考摘要', 'Reasoning summary')}
                values={['auto', 'concise', 'detailed', 'none']}
                value={options.summary}
                set={(summary) => update({ summary })}
              />
            )}
            {model.fast && (
              <label className="model-fast">
                <input
                  type="checkbox"
                  checked={!!options.fast}
                  onChange={(e) => update({ fast: e.target.checked })}
                />
                {t('快速模式', 'Fast mode')}
              </label>
            )}
          </div>
        </details>
      )}
    </>
  )
}

export function ModelList(props: Props & { compact?: boolean }) {
  const { config, change, t } = props
  const { agent, baseURL, apiKey } = config
  const [open, setOpen] = useState(!!props.compact)
  const [models, setModels] = useState<ModelInfo[]>()
  const [attempt, reload] = useState(0)
  const [query, search] = useState('')
  const picker = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    setModels(undefined)
    setOpen(!!props.compact)
    reload(0)
  }, [baseURL, apiKey])
  useEffect(() => {
    if (!open || models !== undefined) return
    let active = true
    const source = agent ? native.models(agent, attempt > 0) : native.apiModels(baseURL, apiKey)
    source
      .then((result) => {
        if (active) setModels(result.map((m) => (typeof m === 'string' ? { id: m, name: m } : m)))
      })
      .catch(() => {
        if (active) setModels([])
      })
    return () => {
      active = false
    }
  }, [open, models, attempt, agent, baseURL, apiKey])
  const filtered =
    models?.filter((m) =>
      (m.id + ' ' + m.name).toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()),
    ) ?? []
  const current = models?.find((m) => m.id === config.model) ?? config.selected
  const label = agent
    ? t('由 ' + agentName(agent) + ' 选择', agentName(agent) + ' default')
    : t('读取模型列表', 'Load models')
  const pick = (item?: ModelInfo) => {
    const id = item?.id ?? ''
    if (agent) {
      change({
        ...config,
        model: id,
        selected: item?.efforts || item?.contextWindow ? item : undefined,
        options: id === config.model ? config.options : undefined,
      })
    } else if (id) change({ ...config, model: id, selected: item })
    setOpen(false)
    search('')
    picker.current?.focus()
  }
  const retry = () => {
    setModels(undefined)
    reload((n) => n + 1)
  }
  const manual = agent && assistants[agent].manual
  const refreshLabel = t('刷新模型列表', 'Refresh models')
  return (
    <div className="agent-model">
      {!props.compact && (
        <>
          {agent && <span className="agent-label">{t('对话模型', 'Model')}</span>}
          <button
            type="button"
            ref={picker}
            className="agent-picker"
            aria-expanded={open}
            aria-label={agent ? t('选择模型', 'Choose model') : label}
            onClick={() => {
              setOpen(!open)
              search('')
            }}
          >
            <span title={config.model || label}>
              {agent ? current?.name || config.model || label : label}
            </span>
            <ChevronDown size={15} />
          </button>
        </>
      )}
      {open && (
        <div className="agent-pop">
          <div className="agent-search">
            <Search size={15} />
            <Input
              type="search"
              autoFocus
              autoComplete="off"
              aria-label={t('搜索模型', 'Search models')}
              value={query}
              placeholder={
                manual
                  ? t('搜索或输入模型名称', 'Find or enter a model ID')
                  : t('搜索服务商或模型', 'Find a provider or model')
              }
              onChange={(e) => search(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault()
                  if (!e.nativeEvent.isComposing && filtered.length === 1) pick(filtered[0])
                }
              }}
            />
            <button
              type="button"
              onClick={retry}
              disabled={!models}
              title={refreshLabel}
              aria-label={refreshLabel}
            >
              <RefreshCw size={15} />
            </button>
          </div>
          <div className="agent-results">
            {agent && (
              <button type="button" aria-pressed={!config.model} onClick={() => pick()}>
                {label}
                {!config.model && <Check size={14} />}
              </button>
            )}
            {filtered.map((item) => (
              <button
                key={item.id}
                type="button"
                title={item.id}
                aria-pressed={item.id === config.model}
                onClick={() => pick(item)}
              >
                <span>{item.name}</span>
                {item.contextWindow && (
                  <small title={t('上下文窗口', 'Context window')}>
                    {item.catalogEstimate ? t('约 ', '~') : ''}
                    {item.contextWindow.toLocaleString()}
                  </small>
                )}
                {item.id === config.model && <Check size={14} />}
              </button>
            ))}
            {manual &&
              /^[a-zA-Z0-9_][a-zA-Z0-9.:/_@-]{0,159}$/.test(query.trim()) &&
              !filtered.some((m) => m.id === query.trim()) && (
                <button type="button" onClick={() => pick({ id: query.trim(), name: query.trim() })}>
                  {t('使用', 'Use')} {query.trim()}
                </button>
              )}
            {!models ? (
              <p role="status">{t('正在读取模型列表…', 'Loading models…')}</p>
            ) : !models.length ? (
              <button type="button" onClick={retry}>
                <RefreshCw size={13} />
                {t('没有读到列表，重试', 'No models returned. Try again')}
              </button>
            ) : !filtered.length && !manual ? (
              <p role="status">{t('没有匹配的模型', 'No matching models')}</p>
            ) : null}
          </div>
        </div>
      )}
      {!props.compact && manual && (
        <p className="subtle">
          {agent === 'qwen'
            ? t(
                '列表来自千问本机配置，也可手填模型名称。',
                'Local Qwen settings. You can also enter a model ID.',
              )
            : t(
                '这里列出常用模型，也可手填。实际可用范围取决于账号。',
                'Common choices, not an account list. You can also enter a model ID.',
              )}
        </p>
      )}
      {!props.compact && agent && current && !open && <ModelOptions {...props} model={current} />}
    </div>
  )
}

export function initialModel(agent?: LocalAgent): Model {
  return { agent, model: '', baseURL: agent ? '' : defaultUrl, apiKey: '' }
}

export function AgentChooser(props: Props) {
  const { config, t, change } = props
  const canDetect = isTauri() && typeof native.agents === 'function'
  const [available, setAvailable] = useState<LocalAgent[] | undefined>(canDetect ? undefined : [])
  const [attempt, refresh] = useState(0)
  const current = useRef(props)
  current.current = props
  const saved = useRef<Partial<Record<LocalAgent, Model>>>({})
  const selected = useRef(false)
  useEffect(() => {
    if (!canDetect) return
    let active = true
    native
      .agents()
      .then(({ agents: found }) => {
        if (!active) return
        const list = agents.filter((id) => found.some((a) => a.id === id && a.callable))
        setAvailable(list)
        const { config: now, change: choose } = current.current
        if (
          !selected.current &&
          list.length &&
          !now.agent &&
          !now.model &&
          !now.apiKey &&
          (!now.baseURL || now.baseURL === defaultUrl)
        )
          choose(initialModel(list[0]))
      })
      .catch(() => {
        if (active) setAvailable([])
      })
    return () => {
      active = false
    }
  }, [canDetect, attempt])

  if (!canDetect && !config.agent) return <ApiFields {...props} />
  if (!available)
    return (
      <p className="subtle" role="status">
        {t('正在查找这台电脑上的助手…', 'Looking for assistants on this computer…')}
      </p>
    )
  const previous = config.agent
  const missing = previous && !available.includes(previous)
  const select = (agent?: LocalAgent) => {
    if (config.agent === agent) return
    selected.current = true
    if (config.agent) saved.current[config.agent] = config
    change((agent && saved.current[agent]) || initialModel(agent))
  }
  return (
    <div className="agent-chooser">
      <div className="agent-label">
        <span>
          {available.length
            ? t('使用这台电脑上的助手', 'Use a desktop assistant')
            : t('还没检测到可用的助手', 'No compatible assistant found')}
        </span>
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={t('重新查找助手', 'Detect assistants again')}
          onClick={() => {
            setAvailable(undefined)
            refresh((v) => v + 1)
          }}
        >
          <RefreshCw />
        </Button>
      </div>
      <div role="group" className="agent-options" aria-label={t('对话方式', 'Chat provider')}>
        {available.map((id) => (
          <button type="button" key={id} aria-pressed={id === config.agent} onClick={() => select(id)}>
            <AgentIcon id={id} /> {t(assistants[id].zh ?? agentName(id), agentName(id))}
            {id === config.agent && <CircleCheck size={15} />}
          </button>
        ))}
        <button type="button" aria-pressed={!config.agent} onClick={() => select()}>
          <AgentIcon />
          {t('自定义 API', 'Custom API')}
          {!config.agent && <CircleCheck size={15} />}
        </button>
      </div>
      {config.agent ? (
        <>
          {missing ? (
            <p className="warning" role="alert">
              {t(
                '未找到 ' + agentName(config.agent) + '。重新安装它的命令行程序，或切换助手。',
                agentName(config.agent) + ' was not found. Reinstall its CLI or choose another assistant.',
              )}
            </p>
          ) : (
            <p className="subtle">
              {t(
                '在 ' + agentName(config.agent) + ' 登录后就能用，无需另填密钥。',
                'Sign in to ' + agentName(config.agent) + ' first. No separate key required.',
              )}
            </p>
          )}
          {!missing && <ModelList key={config.agent} {...props} />}
        </>
      ) : (
        <ApiFields {...props} />
      )}
      <p className="subtle agent-privacy">
        {t(
          '连上米家后，助手可按需查询设备和自动化。服务商可能保留对话和查询结果。',
          'Once connected, your assistant can look up devices and automations. The provider may retain chats and results.',
        )}
      </p>
    </div>
  )
}
