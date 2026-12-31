import type { Text } from '@/lib/model'
import type { ReactNode } from 'react'
import { Dialog, DialogContent, DialogTitle, DialogHeader, DialogDescription } from './ui/dialog'
import { Select, SelectTrigger, SelectContent, SelectItem, SelectValue } from './ui/select'

export function Sheet({
  title,
  description,
  close,
  children,
  wide = false,
  icon,
}: {
  title: string
  description: string
  close: () => void
  children: ReactNode
  wide?: boolean
  icon?: ReactNode
}) {
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <DialogContent className={wide ? 'app-sheet sm:max-w-3xl' : 'app-sheet sm:max-w-lg'}>
        <DialogHeader className={icon ? 'sheet-hero' : ''}>
          {icon}
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        {children}
      </DialogContent>
    </Dialog>
  )
}

export function Choose({
  label,
  value,
  options,
  change,
}: {
  label: string
  value: string
  options: [string, string][]
  change: (v: string) => void
}) {
  return (
    <Select
      value={value}
      onValueChange={(v) => {
        if (v) change(v)
      }}
    >
      <SelectTrigger aria-label={label}>
        <SelectValue placeholder={label} />
      </SelectTrigger>
      <SelectContent>
        {options.map(([k, v]) => (
          <SelectItem value={k} key={k}>
            {v}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}

export function Table({
  t,
  headers,
  items,
  empty,
}: {
  empty?: ReactNode
  t: Text
  headers: string[]
  items: ReactNode[][]
}) {
  return items.length ? (
    <div className="scroll home-table">
      <table>
        <thead>
          <tr>
            {headers.map((h) => (
              <th key={h}>{h}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {items.map((r, i) => (
            <tr key={i}>
              {r.map((cell, j) => (
                <td key={j}>{cell || cell === 0 ? cell : '—'}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  ) : (
    (empty ?? <p className="subtle">{t('没有记录', 'No records')}</p>)
  )
}
