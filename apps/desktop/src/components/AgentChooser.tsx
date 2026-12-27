import { useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { Check, ChevronDown, CircleCheck, RefreshCw, Search } from 'lucide-react'
import { Input } from './ui/input'
import { Button } from './ui/button'
import type { Model } from './Chat'
import type { Text } from '@/lib/model'
import type { LocalAgent } from '@/lib/agent'
import { native } from '@/lib/native'
import './agents.css'

const agents: LocalAgent[] = ['codex', 'opencode', 'claude']
export function agentName(id: string) {
  switch (id) {
    case 'codex':
      return 'Codex'
    case 'opencode':
      return 'OpenCode'
    case 'claude':
      return 'Claude Code'
    default:
      return id
  }
}

export function normalizeModel(config: Model): Model {
  if (config.agent) {
    if (!agents.includes(config.agent)) throw Error('invalid_model')
    return { ...config, model: config.model.trim(), apiKey: '', baseURL: '' }
  }
  const model = config.model.trim()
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

type Props = { config: Model; change: (config: Model) => void; t: Text }
const defaultUrl = 'https://api.openai.com/v1'

function ApiFields({ config, change, t }: Props) {
  return (
    <div className="agent-api">
      <p className="subtle">
        {t(
          '使用兼容 OpenAI 的接口，需支持流式回复和工具调用。',
          'Use an OpenAI-compatible endpoint with streaming and tool calls.',
        )}
      </p>
      <label>
        {t('接口地址', 'Base URL')}
        <Input
          type="url"
          value={config.baseURL}
          placeholder={defaultUrl}
          required
          onChange={(e) => change({ ...config, baseURL: e.target.value, apiKey: '', allowReads: false })}
        />
      </label>
      <label>
        {t('模型名称', 'Model ID')}
        <Input
          required
          value={config.model}
          autoComplete="off"
          placeholder={t('填写服务商给出的模型名', 'Your provider’s model ID')}
          maxLength={512}
          onChange={(e) => change({ ...config, model: e.target.value, allowReads: false })}
        />
      </label>
      <label>
        {t('API 密钥', 'API key')}
        <Input
          type="password"
          value={config.apiKey}
          autoComplete="off"
          placeholder={t('仅本次使用，本地模型可留空', 'This session only. Optional for local models.')}
          onChange={(e) => change({ ...config, apiKey: e.target.value })}
        />
      </label>
    </div>
  )
}

function ModelList({ config, change, t }: Props) {
  const [open, setOpen] = useState(false)
  const [models, setModels] = useState<string[]>()
  const [attempt, reload] = useState(0)
  const [query, search] = useState('')
  const picker = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    let active = true
    if (open && models === undefined) {
      native
        .models()
        .then((result) => {
          if (active) setModels(result)
        })
        .catch(() => {
          if (active) setModels([])
        })
    }
    return () => {
      active = false
    }
  }, [open, models, attempt])
  const filtered =
    models?.filter((m) => m.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())) ?? []
  const label = t('由 OpenCode 选择', 'OpenCode default')
  const pick = (name: string) => {
    if (name !== config.model) change({ ...config, model: name, allowReads: false })
    setOpen(false)
    search('')
    picker.current?.focus()
  }
  return (
    <div className="agent-model">
      <button
        className="agent-picker"
        ref={picker}
        type="button"
        aria-expanded={open}
        aria-label={t('选择模型', 'Choose model')}
        onClick={() => {
          setOpen(!open)
          search('')
        }}
      >
        <span title={config.model || label}>{config.model || label}</span>
        <ChevronDown size={15} />
      </button>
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
              placeholder={t('搜索服务商或模型', 'Find a provider or model')}
              onChange={(e) => search(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault()
                  if (!e.nativeEvent.isComposing && filtered.length === 1) pick(filtered[0])
                }
              }}
            />
          </div>
          <div className="agent-results">
            {['', ...filtered].map((id) => (
              <button
                key={id}
                type="button"
                title={id || label}
                aria-pressed={id === config.model}
                onClick={() => pick(id)}
              >
                <span>{id || label}</span>
                {id === config.model && <Check size={14} />}
              </button>
            ))}
            {!models ? (
              <p role="status">{t('正在读取 OpenCode 的模型列表…', 'Reading the OpenCode model list…')}</p>
            ) : !models.length ? (
              <button
                type="button"
                onClick={() => {
                  setModels(undefined)
                  reload((n) => n + 1)
                }}
              >
                <RefreshCw size={13} />
                {t('没有读到列表，重试', 'No models returned. Try again')}
              </button>
            ) : !filtered.length ? (
              <p role="status">{t('没有匹配的模型', 'No matching models')}</p>
            ) : null}
          </div>
        </div>
      )}
      {!open && (
        <p className="subtle">
          {t(
            '可选模型来自 OpenCode，实际可用范围取决于登录的账号。',
            'OpenCode lists these models. Your account determines which ones you can use.',
          )}
        </p>
      )}
    </div>
  )
}

function initial(agent?: LocalAgent): Model {
  return { agent, model: '', baseURL: agent ? '' : defaultUrl, apiKey: '', allowReads: false }
}

export function AgentChooser(props: Props) {
  const { config, t, change } = props
  const canDetect = isTauri() && typeof native.agents === 'function'
  const [available, setAvailable] = useState<LocalAgent[] | undefined>(canDetect ? undefined : [])
  const [attempt, refresh] = useState(0)
  const current = useRef(props)
  current.current = props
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
          choose(initial(list[0]))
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
    change(initial(agent))
  }
  return (
    <div className="agent-chooser">
      <div className="agent-label">
        <span>
          {available.length
            ? t('使用这台电脑上的助手', 'Use a desktop assistant')
            : t('没找到可以调用的助手', 'No compatible assistant found')}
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
            {agentName(id)}
            {id === config.agent && <CircleCheck size={15} />}
          </button>
        ))}
        <button type="button" aria-pressed={!config.agent} onClick={() => select()}>
          {t('自定义 API', 'Custom API')}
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
          {config.agent === 'opencode' && !missing && <ModelList {...props} />}
        </>
      ) : (
        <ApiFields {...props} />
      )}
      <p className="subtle agent-privacy">
        {t(
          '所选助手会收到对话和授权数据，可能保留记录。',
          'The provider may retain this conversation and any data you share.',
        )}
      </p>
    </div>
  )
}
