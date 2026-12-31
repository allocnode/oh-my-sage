import type { Text } from './model'
export type Data = Record<string, unknown>
export type Supports = (name: string) => boolean
export type Intent = (name: string, args: Data, summary: string) => void
export const isCamera3Pro = (model?: string) => model === 'chuangmi.camera.061a01'
export function healthReasons(t: Text): Record<string, string> {
  return {
    normal: t('正常检查', 'Standard checks'),
    removable: t('偶尔拔下', 'Occasionally unplugged'),
    local_unreachable: t('仅中枢不可达', 'Unreachable via hub only'),
    event_only: t('只发送事件', 'Events only'),
  }
}
export function route(v: unknown, t: Text) {
  switch (v) {
    case 'hub':
      return t('中枢直读', 'Hub')
    case 'hub_event':
      return t('中枢事件', 'Hub event')
    case 'ha_cache':
      return t('HA 缓存', 'HA cache')
    case 'unavailable':
      return t('无本地通道', 'Unavailable')
    default:
      return text(v)
  }
}
export function object(v: unknown): Data {
  return v && typeof v === 'object' && !Array.isArray(v) ? (v as Data) : {}
}
export const rows = (v: unknown): Data[] => (Array.isArray(v) ? v.map(object) : [])
export function text(v: unknown) {
  return typeof v === 'string' || typeof v === 'number' ? String(v) : ''
}
export function value(v: unknown, t: Text) {
  return typeof v === 'boolean' ? (v ? t('开', 'On') : t('关', 'Off')) : text(v) || '—'
}
export function timestamp(v: unknown, t: Text) {
  if (typeof v !== 'number' || !Number.isFinite(v)) return '—'
  const date = new Date(v < 1e11 ? v * 1000 : v)
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleString(t('zh-CN', 'en-US'))
}
export function property(row: Data) {
  return [row.siid, row.piid ?? row.aiid ?? row.eiid].map(text).filter(Boolean).join('/')
}
export function reading(row: Data, t: Text) {
  if (row.error) return text(row.error) || t('未读到', 'Unavailable')
  return [text(row.label) || value(row.value, t), text(row.unit), row.stale ? t('已过期', 'Stale') : '']
    .filter(Boolean)
    .join(' ')
}
