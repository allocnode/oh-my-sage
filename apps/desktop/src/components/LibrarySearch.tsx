import type { ReactNode } from 'react'
import { Finder } from './DeviceGrid'
import type { Text } from '@/lib/model'

export function LibrarySearch({
  t,
  query,
  search,
  matches,
  total,
  children,
}: {
  t: Text
  query: string
  search: (next: string) => void
  matches: number
  total: number
  children: ReactNode
}) {
  return (
    <div className="controls">
      <Finder t={t} hint={t('搜索名称或编号', 'Find by name or ID')} query={query} change={search} />
      <span className="subtle">
        {matches} / {total}
      </span>
      {children}
    </div>
  )
}
