export const linkKinds = ['body', 'diff', 'video'] as const
export const bundledDiff = '同梱'

function parseUrl(link: string): URL | null {
  try {
    return new URL(link)
  } catch {
    return null
  }
}

export function youtubeEmbedUrl(link: string): string | null {
  const url = parseUrl(link)
  if (
    !url ||
    !['http:', 'https:'].includes(url.protocol) ||
    url.username ||
    url.password ||
    url.port
  )
    return null
  const host = url.hostname.replace(/^www\./, '')
  let id: string | null | undefined
  if (host === 'youtu.be') {
    id = url.pathname.slice(1)
  } else if (['youtube.com', 'm.youtube.com', 'music.youtube.com'].includes(host)) {
    id =
      url.pathname === '/watch'
        ? url.searchParams.get('v')
        : url.pathname.match(/^\/(?:shorts|live|embed)\/([^/]+)\/?$/)?.[1]
  }
  return id && /^[\w-]{11}$/.test(id) ? 'https://www.youtube-nocookie.com/embed/' + id : null
}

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
    if (kind === 'diff' && links.length === 1 && links[0] === bundledDiff) {
      info.diff.push(bundledDiff)
      continue
    }
    for (const link of links) {
      if (typeof link !== 'string' || link.length > 2048 || !/^https?:\/\/[^\s\\]+$/i.test(link))
        return null
      const url = parseUrl(link)
      if (!url || url.username || url.password || url.href.length > 2048) return null
      if (!info[kind].includes(url.href)) info[kind].push(url.href)
    }
  }
  return info
}
