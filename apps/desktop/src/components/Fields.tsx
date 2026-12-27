import type { ReactNode } from 'react'
import { Dialog, DialogContent, DialogTitle, DialogHeader, DialogDescription } from './ui/dialog'
import { Select, SelectTrigger, SelectContent, SelectItem, SelectValue } from './ui/select'

export function Sheet({
  title,
  description,
  close,
  children,
  wide = false,
}: {
  title: string
  description: string
  close: () => void
  children: ReactNode
  wide?: boolean
}) {
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <DialogContent className={wide ? 'sm:max-w-3xl' : 'sm:max-w-md'}>
        <DialogHeader>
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
