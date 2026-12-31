import { useId, useState, useSyncExternalStore } from 'react'
import { createRoot } from 'react-dom/client'
import { flushSync } from 'react-dom'
import { object, text } from '@/lib/home'
import {
  deviceType,
  editorCategory,
  localPhoto,
  requestProducts,
  useProduct,
  validPortrait,
} from '@/lib/products'

type Kind =
  | 'air'
  | 'bath'
  | 'lamp'
  | 'light'
  | 'camera'
  | 'sensor'
  | 'screen'
  | 'lock'
  | 'curtain'
  | 'speaker'
  | 'outlet'
  | 'cleaner'
  | 'fan'
  | 'hub'
  | 'switch'
  | 'single'
  | 'blind'
const families: [RegExp, Kind][] = [
  [/浴霸|bath.heater|\.bhf_light\./i, 'bath'],
  [/开关$|开关\s|\.switch\.|\.remote\.|遥控器/i, 'switch'],
  [/空调|aircondition|air.condition|\.ac\.|vrf/i, 'air'],
  [/窗帘|curtain|blind/i, 'curtain'],
  [/灯泡|台灯|床头灯|夜灯|bulb|lamp/i, 'lamp'],
  [/照明|灯|light/i, 'light'],
  [/门锁|门铃|doorbell|lock/i, 'lock'],
  [/摄像|camera|webcam/i, 'camera'],
  [/音箱|音响|小爱|speaker|wifispeaker/i, 'speaker'],
  [/开关|遥控|switch|remote/i, 'switch'],
  [/插座|插排|plug|outlet/i, 'outlet'],
  [/扫地|扫拖|机器人|vacuum|cleaner/i, 'cleaner'],
  [/温湿|传感|人体|探测|sensor|motion|presence/i, 'sensor'],
  [/电视|显示器|电脑|屏幕|monitor|display|screen|television|tv/i, 'screen'],
  [/风扇|风机|净化器|新风|purifier|fan|heater/i, 'fan'],
  [/中枢|网关|gateway|hub/i, 'hub'],
]
function deviceKind(name: string, model: string, family = ''): Kind {
  // A product's identity survives renames such as “ceiling light switch”.
  // Use the owner-provided name only when no model or type is available.
  const type = family.toLowerCase()
  const subtype = type || (model.split('.')[1] ?? model).toLowerCase()
  if (/bath.heater|bathroom.heater|bhf_light/.test(subtype)) return 'bath'
  if (/remote|switch|button/.test(subtype))
    return /单开|单键|single[ -]button/i.test(name) ? 'single' : 'switch'
  if (subtype === 'ac') return 'air'
  if (/gateway|hub/.test(subtype)) return 'hub'
  return families.find(([re]) => re.test(subtype || name))?.[1] ?? 'blind'
}

// Consistent small product drawings for room cards, scene steps and pickers.
type Product = { name?: string; model?: string; size?: number; urn?: string; icon?: string }
const photos = new Map<string, string>()
const listeners = new Set<() => void>()
function listen(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}
export function DeviceArt({ name = '', model = '', size = 54, urn, icon }: Product) {
  const profile = useProduct(model)
  const hub = useSyncExternalStore(listen, () => photos.get(model))
  const [failure, fail] = useState<{ profile: typeof profile; missed: Set<string> }>()
  // A refreshed model may have the same photo URL as before the outage.
  const missed = failure?.profile === profile ? failure?.missed : undefined
  const link = [localPhoto(icon), hub, profile?.icon, profile?.fallbackIcon].find(
    (src) => src && !missed?.has(src),
  )
  if (link)
    return (
      <img
        className="device-art"
        alt=""
        width={size}
        height={size}
        src={link}
        onError={() => fail({ profile, missed: new Set(missed).add(link) })}
      />
    )
  return (
    <DeviceDrawing kind={deviceKind(profile?.name || name, model, deviceType(urn, profile))} size={size} />
  )
}

const drawings = new Map<Kind, string>()
// The editor lives in an opaque document. Transfer a product illustration
// as an image, so it can use the same drawings without a second React tree.
function illustration(name: string, model: string, family: string) {
  const k = deviceKind(name, model, family)
  const previous = drawings.get(k)
  if (previous) return previous
  const host = document.createElement('div')
  const root = createRoot(host)
  try {
    flushSync(() => root.render(<DeviceDrawing kind={k} size={64} />))
    const svg = host.querySelector('svg')
    if (!svg) return ''
    const value =
      'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(new XMLSerializer().serializeToString(svg))
    drawings.set(k, value)
    return value
  } finally {
    root.unmount()
  }
}

export function devicePhotos(result: unknown, origin: string) {
  const rows = object(object(result).devList)
  const next = new Map<string, string>()
  const models = new Set<string>()
  for (const entry of Object.values(rows)) {
    const device = object(entry)
    const model = text(device.model)
    if (model) models.add(model)
    const category = editorCategory(model, text(device.urn))
    if (category) device.sageCategory = category
    const fallback = illustration(
      text(device.modelName) || text(device.name),
      model,
      deviceType(text(device.urn)),
    )
    if (validPortrait(text(device.icon), model)) {
      if (model && text(device.icon).startsWith('./product/'))
        next.set(model, new URL(text(device.icon), origin).href)
      device.placeholder = fallback
    } else device.icon = fallback
  }
  requestProducts(models)
  photos.clear()
  next.forEach((value, k) => photos.set(k, value))
  for (const f of listeners) f()
  return result
}

function DeviceDrawing({ kind, size }: { kind: Kind; size: number }) {
  const ref = 'd' + useId().replace(/[^a-z0-9]/gi, '')
  const body = 'url(#' + ref + ')',
    face = 'url(#' + ref + 'f)'
  const on = 'var(--device-led, #00b990)'
  const shape = () => {
    switch (kind) {
      case 'bath':
        return (
          <>
            <rect x="6" y="9" width="52" height="47" rx="6" fill={body} />
            <rect x="6" y="8" width="52" height="45" rx="6" fill={face} />
            <rect x="10" y="13" width="44" height="16" rx="2" fill="#fff8dc" stroke="#d4cdac" />
            <rect x="10" y="34" width="44" height="13" rx="2" fill="#65706e" stroke="none" />
            {[37, 40, 43].map((y) => (
              <path key={y} d={'M12 ' + y + 'h40'} stroke="#cbd5d3" strokeWidth="1.6" />
            ))}
            <path d="M28 50h8" stroke={on} strokeWidth="1.2" />
          </>
        )

      case 'air':
        return (
          <>
            <rect x="4" y="19" width="56" height="26" rx="5" fill={body} />
            <path d="M5 23q0-3 4-3h46q4 0 4 3v12H5z" fill={face} />
            <path d="M8 39h48l-2 3H10Z" fill="#57605f" />
            <path d="M10 40h44" stroke="#bbc2c1" />
            <path d="M45 30h4" stroke={on} strokeWidth="2" />
          </>
        )
      case 'light':
        return (
          <>
            <path d="M8 26v11c0 11 48 11 48 0V26" fill={body} />
            <ellipse cx="32" cy="26" rx="24" ry="8" fill={face} />
            <ellipse cx="32" cy="36.5" rx="22" ry="6.6" fill="#ffecbd" stroke="#ddd1b4" />
            <ellipse cx="32" cy="36.5" rx="18" ry="5.8" fill="#fff6dc" stroke="none" />
          </>
        )
      case 'lamp':
        return (
          <>
            <path
              d="M23 42C23 35 14 33 14 23a18 18 0 0136 0c0 10-9 12-9 19Z"
              fill="#ffebbd"
              stroke="#dbccab"
            />
            <path d="M14 26q18 7 36 0c-3 8-8 9-9 19H23c-1-10-6-11-9-19Z" fill={face} />
            <path d="M24 45h16v8l-5 4h-6l-5-4Z" fill={body} />
            <path d="M25 48h14m-14 3h14" stroke="#949e9b" />
          </>
        )
      case 'camera':
        return (
          <>
            <rect x="12" y="42" width="40" height="14" rx="6" fill={body} />
            <rect x="12" y="7" width="40" height="40" rx="18" fill={face} />
            <circle cx="32" cy="27" r="14" fill="#282d30" />
            <circle cx="32" cy="26" r="7" fill="#101517" stroke="#536067" />
            <circle cx="34" cy="24" r="2.3" fill="#6c818c" stroke="none" />
            <circle cx="32" cy="51" r="1.35" fill={on} stroke="none" />
          </>
        )
      case 'sensor':
        return (
          <>
            <rect x="10" y="10" width="44" height="44" rx="14" fill={body} />
            <rect x="11" y="10" width="42" height="40" rx="13" fill={face} />
            <circle cx="32" cy="30" r="14" fill={body} />
            <circle cx="32" cy="30" r="11" fill="#f9faf9" />
          </>
        )
      case 'screen':
        return (
          <>
            <path d="M19 52h26m-13-8v8" stroke="#6f7979" strokeWidth="3" />
            <rect x="4" y="11" width="56" height="34" rx="3" fill="#22292b" stroke="#505758" />
            <rect x="6" y="13" width="52" height="30" rx="1" fill="#94c4bd" stroke="none" />
            <path d="m6 39 20-14 11 5 21-12v25H6" fill="#5d9890" stroke="none" />
          </>
        )
      case 'curtain':
        return (
          <>
            <path d="M6 10h52" stroke="#7f8a88" strokeWidth="3" />
            {[10, 42].map((x) => (
              <g key={x}>
                <rect x={x} y="12" width="13" height="42" rx="3" fill={body} />
                <rect x={x - 3} y="12" width="7" height="43" rx="2" fill={face} />
                <rect x={x + 9} y="12" width="7" height="43" rx="2" fill={face} />
              </g>
            ))}
          </>
        )
      case 'lock':
        return (
          <>
            <rect x="21" y="5" width="22" height="54" rx="8" fill="#2c3233" stroke="#575f60" />
            <circle cx="32" cy="18" r="6" fill="#0d1518" stroke="#55605e" />
            <path d="M32 34h22" stroke="#151c1e" strokeWidth="8" />
            <circle cx="32" cy="34" r="3" fill="#626765" stroke="none" />
            <circle cx="32" cy="50" r="1.5" fill={on} stroke="none" />
          </>
        )
      case 'outlet':
      case 'switch':
      case 'single':
        return (
          <>
            <rect x="11" y="10" width="42" height="45" rx="8" fill={body} />
            <rect x="12" y="10" width="40" height="41" rx="7" fill={face} />
            {kind === 'outlet' ? (
              <path d="M25 20v6m14-6v6M32 32v5m-9 0 4 4m14-4-4 4" stroke="#52595b" strokeWidth="3" />
            ) : kind === 'single' ? (
              <path d="M28 42h8" stroke={on} strokeWidth="1.6" />
            ) : (
              <>
                <path d="M32 11v39" />
                <path d="M19 42h5m16 0h5" stroke={on} strokeWidth="1.6" />
              </>
            )}
          </>
        )
      case 'cleaner':
        return (
          <>
            <ellipse cx="32" cy="36" rx="26" ry="16" fill={body} />
            <ellipse cx="32" cy="30" rx="26" ry="16" fill={face} />
            <ellipse cx="32" cy="25" rx="8" ry="5" fill={body} />
            <ellipse cx="32" cy="22" rx="8" ry="5" fill={face} />
            <path d="M29 37h6" stroke={on} strokeWidth="2" />
          </>
        )
      case 'speaker':
      case 'fan':
        return (
          <>
            <rect x="16" y="11" width="32" height="44" rx="8" fill={body} />
            <ellipse cx="32" cy="13" rx="15" ry="5" fill="#414948" stroke={on} strokeWidth="1.5" />
            <circle cx="32" cy="26" r="4" fill="#313836" />
            {[36, 40, 44, 48].map((y) => (
              <path key={y} d={'M21 ' + y + 'h22'} stroke="#96a09d" strokeDasharray="0 3" strokeWidth="1.3" />
            ))}
          </>
        )
      default:
        return (
          <>
            <rect x="8" y="17" width="48" height="31" rx="10" fill={body} />
            <rect x="8" y="15" width="48" height="25" rx="9" fill={face} />
            <circle cx="32" cy="43" r="1.1" fill={on} stroke="none" />
            <path d="M29 28h6" stroke="#c6ccce" strokeWidth="2" />
          </>
        )
    }
  }
  return (
    <svg
      aria-hidden
      className="device-art"
      width={size}
      height={size}
      data-kind={kind}
      viewBox="0 0 64 64"
      strokeWidth=".7"
      stroke="#c4cbcb"
      strokeLinejoin="round"
      strokeLinecap="round"
    >
      <defs>
        <linearGradient id={ref} x2=".87" y2=".6">
          <stop stopColor="#d6dcdf" />
          <stop offset=".35" stopColor="#f0f3f4" />
          <stop offset="1" stopColor="#b5bfc1" />
        </linearGradient>
        <linearGradient id={ref + 'f'} x2=".4" y2="1">
          <stop stopColor="#fff" />
          <stop offset=".57" stopColor="#f9fbfa" />
          <stop offset="1" stopColor="#e1e7e8" />
        </linearGradient>
      </defs>
      {shape()}
    </svg>
  )
}
