export const linkKinds = ['body', 'diff', 'video'] as const
export interface ChartInfo {
  revision: number
  description: string
  body: string[]
  diff: string[]
  video: string[]
}

export function parseChartInfo(input: unknown): ChartInfo | null {
  if (!input || typeof input !== 'object') return null
  const data = input as Partial<ChartInfo>
  const { revision, description } = data
  if (
    typeof revision !== 'number' ||
    !Number.isSafeInteger(revision) ||
    revision < 0 ||
    typeof description !== 'string' ||
    description.length > 2000
  )
    return null
  const info: ChartInfo = {
    revision,
    description: description.trim(),
    body: [],
    diff: [],
    video: [],
  }
  for (const kind of linkKinds) {
    const links = data[kind]
    if (!Array.isArray(links) || links.length > 10) return null
    for (const link of links) {
      if (typeof link !== 'string' || link.length > 2048 || !/^https?:\/\/[^\s\\]+$/i.test(link))
        return null
      const url = URL.parse(link)
      if (!url || url.username || url.password || url.href.length > 2048) return null
      if (!info[kind].includes(url.href)) info[kind].push(url.href)
    }
  }
  return info
}
