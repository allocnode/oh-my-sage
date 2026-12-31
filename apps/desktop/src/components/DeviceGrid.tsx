import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { ChevronLeft, ChevronRight, Search, X } from 'lucide-react'
import type { Text } from '@/lib/model'
import { productCategory, productLabel, productTypes, useProducts } from '@/lib/products'
import { DeviceArt } from './DeviceArt'
import { Input } from './ui/input'
import './devices.css'

type Tile = {
  did: string
  name?: string
  model?: string
  room?: string
  roomName?: string
  modelName?: string
  urn?: string
  icon?: string
  online?: boolean
}
function roomOf(d: Tile) {
  return d.room ?? d.roomName ?? ''
}

export function Finder({
  t,
  query,
  change,
  hint,
}: {
  t: Text
  query: string
  change: (s: string) => void
  hint: string
}) {
  return (
    <div className="finder">
      <Search size={16} />
      <Input
        type="text"
        aria-label={t('搜索', 'Search')}
        placeholder={hint}
        value={query}
        onChange={(e) => change(e.target.value)}
      />
      {query && (
        <button type="button" aria-label={t('清空搜索', 'Clear search')} onClick={() => change('')}>
          <X size={15} />
        </button>
      )}
    </div>
  )
}

export function DeviceGrid<T extends Tile>({
  t,
  devices,
  choose,
  disabled,
  tools,
  compact = false,
  empty,
}: {
  t: Text
  devices: T[]
  choose: (d: T) => void
  disabled?: boolean
  tools?: ReactNode
  compact?: boolean
  empty?: ReactNode
}) {
  const catalog = useProducts(devices.map((d) => d.model ?? ''))
  const [term, search] = useState('')
  const [room, pick] = useState<string>()
  const strip = useRef<HTMLDivElement>(null)
  const rooms = [...new Set(devices.map(roomOf))].sort((a, b) =>
    a && b ? a.localeCompare(b, 'zh-Hans-CN') : a ? -1 : 1,
  )
  const current = room !== undefined && rooms.includes(room) ? room : undefined
  const find = term.trim().toLocaleLowerCase()
  const label = (d: Tile) =>
    d.name?.trim() || catalog.get(d.model ?? '')?.name || d.modelName || d.model || t('未命名', 'Untitled')
  const identity = (d: Tile) => roomOf(d) + '\0' + label(d)
  const matchesProduct = (d: Tile) => {
    const p = catalog.get(d.model ?? '')
    const types = productTypes(p, d.urn)
    return [
      d.name,
      d.did,
      d.model,
      d.modelName,
      roomOf(d),
      p?.name,
      p?.brand,
      p?.group,
      p?.manufacturer,
      types?.zh_cn,
      types?.en,
    ]
      .join(' ')
      .toLocaleLowerCase()
      .includes(find)
  }
  const matches = devices
    .filter((d) => (current === undefined || current === roomOf(d)) && (!find || matchesProduct(d)))
    .sort(
      (a, b) =>
        rooms.indexOf(roomOf(a)) - rooms.indexOf(roomOf(b)) ||
        (a.name ?? '').localeCompare(b.name ?? '', 'zh-Hans-CN'),
    )
  const identities = new Map<string, number>()
  for (const d of devices) {
    const id = identity(d)
    identities.set(id, (identities.get(id) ?? 0) + 1)
  }
  const scroll = (dir: number) =>
    strip.current?.scrollBy({ left: dir * strip.current.clientWidth * 0.72, behavior: 'smooth' })
  const [scrollable, arrows] = useState(false)
  const roomsKey = JSON.stringify(rooms)
  useLayoutEffect(() => {
    const list = strip.current
    const bar = list?.parentElement
    if (!list || !bar || typeof ResizeObserver === 'undefined') return
    const measure = () => {
      const width = Array.from(list.children).reduce(
        (sum, node) => sum + node.getBoundingClientRect().width,
        0,
      )
      const gap = parseFloat(getComputedStyle(list).columnGap) || 0
      arrows(width + gap * (list.childElementCount - 1) > bar.clientWidth + 1)
    }
    const observer = new ResizeObserver(measure)
    observer.observe(bar)
    measure()
    return () => observer.disconnect()
  }, [roomsKey, compact, t])
  return (
    <div className={'device-browser' + (compact ? ' compact' : '')}>
      <div className="device-filters">
        <div className="filter-line">
          <Finder
            t={t}
            query={term}
            change={search}
            hint={t('搜索设备、房间或品牌', 'Find a device, room or brand')}
          />
          {!compact && (
            <span className="meta">
              {matches.length} / {devices.length}
            </span>
          )}
          {tools}
        </div>
        {rooms.length > 1 && (
          <div className="room-rail">
            {scrollable && (
              <button aria-label={t('往前查看房间', 'Previous rooms')} onClick={() => scroll(-1)}>
                <ChevronLeft size={15} />
              </button>
            )}
            <div
              ref={strip}
              role="group"
              aria-label={t('按房间筛选', 'Filter by room')}
              className="room-list"
            >
              {[undefined, ...rooms].map((r) => (
                <button
                  key={r === undefined ? 'all' : 'room' + r}
                  aria-pressed={r === current}
                  onClick={() => pick(r)}
                >
                  {r === undefined ? t('全部', 'All') : r || t('未分组', 'Unassigned')}
                </button>
              ))}
            </div>
            {scrollable && (
              <button aria-label={t('往后查看房间', 'Next rooms')} onClick={() => scroll(1)}>
                <ChevronRight size={15} />
              </button>
            )}
          </div>
        )}
      </div>
      {!matches.length ? (
        <div className="empty">
          {devices.length
            ? t('没有找到匹配项', 'No matches')
            : empty || t('暂时没有可选的设备', 'No compatible devices')}
        </div>
      ) : (
        <div className="device-grid">
          {matches.map((d) => {
            const product = catalog.get(d.model ?? '')
            const name = label(d)
            const room = roomOf(d)
            const duplicate = !d.did.startsWith('name:') && (identities.get(identity(d)) ?? 0) > 1
            const status =
              d.online == null ? '' : d.online ? t('在线', 'Online') : t('中枢不可达', 'Unreachable via hub')
            const about = [productCategory(product, t, d.urn), product?.brand]
              .filter((s) => s && s !== name)
              .join(' · ')
            const meta = [
              room || about || (d.modelName !== name && d.modelName),
              duplicate && d.did.slice(-6),
            ]
              .filter(Boolean)
              .join(' · ')
            return (
              <button
                type="button"
                key={d.did}
                className="device-tile"
                disabled={disabled}
                onClick={() => choose(d)}
                title={[
                  name,
                  room,
                  productLabel(product, t, d.urn),
                  d.model,
                  !d.did.startsWith('name:') && d.did,
                  status,
                ]
                  .filter(Boolean)
                  .join(' · ')}
              >
                <DeviceArt name={name} model={d.model} urn={d.urn} icon={d.icon} size={compact ? 50 : 60} />
                <span className="tile-label">
                  <b>{name}</b>
                  {meta && <small>{meta}</small>}
                </span>
                {status && (
                  <span className="tile-status" data-online={d.online}>
                    <span />
                    {status}
                  </span>
                )}
              </button>
            )
          })}
        </div>
      )}
    </div>
  )
}
