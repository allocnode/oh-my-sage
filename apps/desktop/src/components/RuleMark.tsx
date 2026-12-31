import type { ReactNode } from 'react'
import {
  Bell,
  Blinds,
  CirclePlay,
  Clock3,
  Droplets,
  Footprints,
  House,
  LampDesk,
  LockKeyhole,
  Moon,
  Snowflake,
  Sun,
  Tv,
  Workflow,
} from 'lucide-react'
const motifs: [RegExp, typeof House, string][] = [
  [/制热|取暖|加热|heat/i, Sun, 'gold'],
  [/空调|温度|制冷|cool|climate/i, Snowflake, 'blue'],
  [/窗帘|百叶|curtain|blind/i, Blinds, 'gold'],
  [/影音|电视|电影|观影|movie|tv/i, Tv, 'purple'],
  [/睡眠|晚安|夜|sleep|night/i, Moon, 'purple'],
  [/门锁|开门|解锁|lock/i, LockKeyhole, 'green'],
  [/湿|水|雨|洗澡|shower|rain|humidity/i, Droplets, 'blue'],
  [/有人|无人|走廊|人体|motion|presence/i, Footprints, 'green'],
  [/灯|照明|light|lamp/i, LampDesk, 'gold'],
  [/早|晨|起床|日出|morning|wake/i, Sun, 'gold'],
  [/通知|提醒|播报|notify|alert/i, Bell, 'gold'],
  [/回家|离家|home/i, House, 'green'],
  [/定时|时间|周末|timer/i, Clock3, 'blue'],
]

export function RuleMark({ name, manual }: { name: string; manual?: boolean }) {
  const motif = motifs.find(([re]) => re.test(name))
  const Icon = motif?.[1] ?? (manual ? CirclePlay : Workflow)
  return (
    <i className="rule-mark" data-tone={motif?.[2] ?? 'green'} aria-hidden>
      <Icon size={19} />
    </i>
  )
}

export function AutomationRow({
  name,
  manual,
  subtitle,
  hint,
  disabled,
  onOpen,
  status,
  children,
}: {
  name: string
  manual?: boolean
  subtitle?: string
  hint?: string
  disabled: boolean
  onOpen: () => void
  status?: ReactNode
  children?: ReactNode
}) {
  return (
    <div className="home-library-row rule-line">
      <button className="row-link" title={hint} disabled={disabled} onClick={onOpen}>
        <RuleMark name={name} manual={manual} />
        <span className="min-w-0">
          <span className="block truncate">{name}</span>
          {subtitle && <small className="block truncate">{subtitle}</small>}
        </span>
        {status && (
          <>
            <span className="spacer" />
            {status}
          </>
        )}
      </button>
      {children}
    </div>
  )
}
