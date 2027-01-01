import { useEffect, useState, type ReactNode } from 'react'
import { Popover } from 'radix-ui'
import { RefreshCw } from 'lucide-react'
import { invoke, isTauri } from '@tauri-apps/api/core'
import type { Model, Thread } from './Chat'
import type { ModelInfo } from '@/lib/agent'
import type { Text } from '@/lib/model'
function Meter({
  value,
  label,
  color,
  children,
}: {
  value?: number
  label: string
  color: string
  children: ReactNode
}) {
  return (
    <Popover.Root>
      <Popover.Trigger className="quick-meter" aria-label={label} title={label}>
        <svg viewBox="0 0 20 20" width="20" height="20" fill="none" strokeWidth="2.8">
          <circle cx="10" cy="10" r="8" stroke="currentColor" opacity=".24" />
          {value != null ? (
            <circle
              cx="10"
              cy="10"
              r="8"
              pathLength="100"
              transform="rotate(-90 10 10)"
              stroke={color}
              strokeDasharray={Math.min(100, value) + ' 100'}
            />
          ) : (
            <path stroke="currentColor" strokeWidth="1.5" d="M7 10h6" />
          )}
        </svg>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content className="quick-pop meter-tip" side="top" collisionPadding={12} sideOffset={10}>
          <strong>{label}</strong>
          {children}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  )
}
type WindowInfo = { name: string; remaining: number; resetAt?: number; resetText?: string }
type Quota = {
  remaining: number | null
  source: string
  reason?: string
  windows: WindowInfo[]
  others?: Quota[]
}
const estimatedTokens = (text: string) => Math.ceil(text.replace(/[^\x00-\x7f]/gu, 'xxxx').length / 4)
const fmt = (n: number) => n.toLocaleString(undefined, { maximumFractionDigits: 1 }) + '%'
const date = (sec: number) =>
  new Date(sec * 1000).toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  })
function period(name: string, t: Text) {
  return name
    .replace(/(\d+)h\b/g, (_, n) => t(n + ' 小时', n + ' h'))
    .replace(/(\d+)d\b/g, (_, n) => t(n + ' 天', n + ' days'))
    .replace(/weekly/i, t('每周', 'Weekly'))
}
function Rows({ rows, t }: { rows: WindowInfo[]; t: Text }) {
  return (
    <>
      {rows.map((w, i) => (
        <div key={i} className="usage-window">
          <div>
            <span>{period(w.name, t)}</span>
            <strong>{fmt(w.remaining)}</strong>
          </div>
          <progress max="100" value={w.remaining} />
          {(w.resetAt || w.resetText) && (
            <small>{w.resetAt ? t('重置于 ', 'Resets ') + date(w.resetAt) : w.resetText}</small>
          )}
        </div>
      ))}
    </>
  )
}

export function UsageMeters({
  config,
  t,
  thread,
  ask,
  current,
  models = [],
}: {
  config: Model
  t: Text
  thread: Thread
  ask: string
  current?: ModelInfo
  models?: ModelInfo[]
}) {
  const { agent, model } = config
  const [quota, read] = useState<Quota>()
  const [pending, busy] = useState(false)
  const [attempt, retry] = useState(0)
  const [reference, setReference] = useState<Quota>()
  const provider = JSON.stringify([agent || config.baseURL, model])
  const matches = !thread.provider || thread.provider === provider
  const rate = !agent && matches ? thread.rate : undefined
  const key = 'sage.context.v1.' + provider
  const [override, setOverride] = useState(() => {
    try {
      const n = Number(localStorage.getItem(key))
      return Number.isSafeInteger(n) && n > 0 ? n : undefined
    } catch {
      return undefined
    }
  })
  useEffect(() => {
    if (!agent || !isTauri()) return
    let active = true,
      repeat = true,
      polling = false,
      due = false,
      timer: number | undefined
    const refresh = async () => {
      if (!active || polling) return
      due = true
      if (document.visibilityState === 'hidden') return
      polling = true
      due = false
      busy(true)
      setReference(undefined)
      try {
        const q = await invoke<Quota>('assistant_quota', { provider: agent, model })
        if (!active) return
        read(q)
        if (q?.reason === 'unsupported' && !q.others?.length) {
          repeat = false
          return
        }
        if (agent === 'grok' && q?.reason === 'managed') {
          const extra = await invoke<Quota>('assistant_quota', {
            provider: 'opencode',
            model: 'cursor/usage',
          })
          if (active) setReference(extra)
        }
      } catch {
        if (active) read(undefined)
      } finally {
        if (active) {
          busy(false)
          polling = false
          if (repeat) timer = window.setTimeout(refresh, 300000)
        }
      }
    }
    const resume = () => {
      if (due && document.visibilityState === 'visible') void refresh()
    }
    document.addEventListener('visibilitychange', resume)
    const start = window.setTimeout(refresh, 200)
    return () => {
      document.removeEventListener('visibilitychange', resume)
      active = false
      clearTimeout(start)
      clearTimeout(timer)
    }
  }, [agent, model, attempt, thread.messages.length])
  const sizes = model ? [] : models.flatMap((m) => (m.contextWindow ? [m.contextWindow] : []))
  const range = sizes.length ? [Math.min(...sizes), Math.max(...sizes)] : undefined
  const limit = override || current?.contextWindow || range?.[0]
  const exact = matches ? thread.tokens : undefined
  const pendingTokens = estimatedTokens(ask)
  const used =
    exact == null
      ? estimatedTokens((matches ? thread.messages.map((m) => m.content).join('') : '') + ask)
      : exact + pendingTokens
  const remaining = limit ? Math.max(0, limit - used) : undefined
  const fraction = limit && remaining != null ? (100 * remaining) / limit : undefined
  const pools =
    quota?.reason === 'select_model'
      ? [...(quota.windows ?? []), ...(quota.others ?? [])].flatMap((w) =>
          w.remaining == null ? [] : [w.remaining],
        )
      : []
  const balance = quota?.remaining ?? rate?.remaining ?? (pools.length ? Math.min(...pools) : undefined)
  const reason = !agent
    ? t('发出请求后，若接口返回速率限制，会显示本次读数。', 'Rate limits appear after a request if reported.')
    : quota?.reason === 'managed'
      ? t('独立 Grok Build 未提供剩余额度。', 'Grok Build did not report an individual balance.')
      : quota?.reason === 'select_model'
        ? t('选择具体模型后显示对应的额度。', 'Choose a model to see its quota.')
        : quota?.reason === 'unsupported'
          ? t('这个助手没有接入可用的额度查询接口。', 'Quota lookup is not available for this assistant.')
          : t('暂时没有读到额度，请检查助手的登录状态。', 'No reading. Check the assistant sign-in.')
  return (
    <>
      <Meter
        value={balance}
        color={balance != null && balance < 15 ? '#e49d42' : '#4795ec'}
        label={
          rate
            ? t('上次请求的速率余量 ', 'Last rate headroom ') + fmt(rate.remaining)
            : balance == null
              ? pending
                ? t('正在查询额度', 'Checking quota')
                : t('额度详情', 'Quota details')
              : (pools.length
                  ? t('各组最低剩余额度 ', 'Lowest quota left ')
                  : t('剩余额度 ', 'Quota left ')) + fmt(balance)
        }
      >
        {rate && (
          <small>
            {rate.name === 'tokens' ? t('令牌速率', 'Token rate') : t('请求速率', 'Request rate')} ·{' '}
            {new Date(rate.at).toLocaleTimeString()} ·{' '}
            {t('仅反映当时的限流窗口', 'Last reported rate window only')}
          </small>
        )}
        {balance == null && !pending && <p>{reason}</p>}
        {!!pools.length && (
          <small>
            {t(
              '当前由助手选模型。选择具体型号后，圆圈只显示对应的额度。',
              'Automatic model selection. Pick a model to see its own quota.',
            )}
          </small>
        )}
        {quota && <Rows rows={quota.windows ?? []} t={t} />}
        {!!quota?.others?.length && (
          <details className="meter-others" open={quota.remaining == null}>
            <summary>{t('OpenCode 中的其他额度', 'Other OpenCode quotas')}</summary>
            {quota.others.map((q) => (
              <div key={q.source}>
                <strong>{q.source}</strong>
                <Rows rows={q.windows} t={t} />
              </div>
            ))}
          </details>
        )}
        {reference?.remaining != null && (
          <>
            <small>
              {t(
                '另一个连接 · OpenCode 中的 Grok Build（可能是不同账号）',
                'Separate connection · OpenCode Grok Build (account may differ)',
              )}
            </small>
            <Rows rows={reference.windows} t={t} />
          </>
        )}
        {agent && (
          <button
            className="meter-reload"
            disabled={pending}
            onClick={() => {
              setReference(undefined)
              retry((n) => n + 1)
            }}
          >
            <RefreshCw size={14} />
            {pending ? t('正在查询…', 'Checking…') : t('刷新额度', 'Refresh quota')}
          </button>
        )}
      </Meter>
      <Meter
        value={fraction}
        color={fraction != null && fraction < 15 ? '#e49d42' : 'var(--green)'}
        label={
          t('上下文剩余', 'Context left') +
          (fraction != null
            ? ' · ' +
              (range || exact == null || pendingTokens > 0 || (!override && current?.catalogEstimate)
                ? t('约 ', '~')
                : '') +
              fmt(fraction)
            : t(' · 窗口未知', ' · Unknown limit'))
        }
      >
        {remaining != null && limit && (
          <div className="usage-window">
            <div>
              {remaining.toLocaleString()} / {limit.toLocaleString()} tokens
            </div>
            <progress value={remaining} max={limit} />
          </div>
        )}
        <small>
          {exact == null
            ? t('按对话文字估算，约占用 ', 'Estimated chat text · ')
            : t('上次请求实际使用 ', 'Last request · ')}
          {(exact ?? used).toLocaleString()} tokens
          {exact != null &&
            pendingTokens > 0 &&
            t('，草稿约增加 ', ' + draft ~') + pendingTokens.toLocaleString()}
        </small>
        {current?.catalogEstimate && !override && (
          <small>
            {agent === 'agy' && model.startsWith('gemini-pro-orchestrator')
              ? t(
                  '按对应的 Neon 或 Carbon 基础模型估算，agy 没有公布编排模式的实际窗口。',
                  'Estimate from the Neon or Carbon base model. agy does not report the orchestrator limit.',
                )
              : t(
                  '窗口参考 models.dev，同名模型在不同套餐下可能有差异。',
                  'Window from models.dev. Actual plan limits may vary.',
                )}
          </small>
        )}
        {current?.maxContextWindow && current.maxContextWindow !== limit && (
          <small>
            {t('模型可选上限 ', 'Selectable maximum ') + current.maxContextWindow.toLocaleString()}
          </small>
        )}
        {range && (
          <small>
            {t('可用模型的参考窗口', 'Advertised windows')} · {range[0].toLocaleString()}
            {range[1] !== range[0] ? ' – ' + range[1].toLocaleString() : ''} tokens
            <br />
            {t(
              '助手自动选模型时，按已知的最小窗口估算。选定型号后会按该模型计算。',
              'Automatic mode uses the smallest known window. Select a model to use its own limit.',
            )}
          </small>
        )}
        {!model && !range && (
          <small>{t('选择具体模型后可读取其窗口。', 'Choose a model to load its window.')}</small>
        )}
        {model && (!current?.contextWindow || current?.catalogEstimate || override) && (
          <form
            className="meter-form"
            onSubmit={(e) => {
              e.preventDefault()
              const raw = new FormData(e.currentTarget).get('size')
              const n = Number(raw)
              if (raw && !(Number.isSafeInteger(n) && n > 0)) return
              setOverride(raw ? n : undefined)
              try {
                if (raw) localStorage.setItem(key, String(n))
                else localStorage.removeItem(key)
              } catch {
                // Keep the display override for this session when storage is unavailable.
              }
            }}
          >
            <input
              name="size"
              type="number"
              aria-label={t('实际窗口大小', 'Window in tokens')}
              min="1"
              step="1"
              defaultValue={override}
              placeholder={t('手动填写窗口，留空自动', 'Window, blank for auto')}
            />
            <button>{t('应用', 'Apply')}</button>
          </form>
        )}
        {override && (
          <small>{t('使用手动填写的上限，仅影响显示。', 'Manual override for display only.')}</small>
        )}
      </Meter>
    </>
  )
}
