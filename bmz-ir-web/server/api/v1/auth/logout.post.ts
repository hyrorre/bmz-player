import { getCookie, getHeader, type H3Event, type SessionConfig } from 'h3'
import { getBearerToken } from '../../../utils/auth'
import { revokeToken, revokeWebSession } from '../../../utils/auth_tokens'
import { assertSameOriginForCookieMutation } from '../../../utils/csrf'

interface LogoutBody {
  refresh_token?: string
}

// H3 also accepts a sealed session in a header. Calling getUserSession without
// either credential would issue a new cookie on desktop logout.
function hasWebSessionCredential(event: H3Event): boolean {
  const config: Partial<SessionConfig> = useRuntimeConfig(event).session
  const name = config.name || 'h3'
  if (getCookie(event, name) !== undefined) return true
  if (config.sessionHeader === false) return false
  const header =
    typeof config.sessionHeader === 'string' ? config.sessionHeader : `x-${name}-session`
  return !!getHeader(event, header)
}

export default defineEventHandler(async (event) => {
  // A mixed request logs out every credential. Check before revoking any group.
  const web = hasWebSessionCredential(event)
  if (web) assertSameOriginForCookieMutation(event)
  const body = ((await readBody(event).catch(() => undefined)) ?? {}) as LogoutBody
  // 提示された有効な token が属するセッショングループ全体をログアウトする（他の端末には触れない）。
  // 失効済み・期限切れの token では何も変更しないが、クライアントがローカルの token を破棄できる
  // よう、送信元を確認した後は失効対象がなくても成功を返す。
  const accessToken = getBearerToken(event)
  if (accessToken) {
    await revokeToken(accessToken, 'access')
  }
  if (body.refresh_token) {
    await revokeToken(body.refresh_token, 'refresh')
  }

  if (web) {
    const session = await getUserSession(event)
    if (session.user?.id && session.secure?.sessionGroupId) {
      await revokeWebSession(session.user.id, session.secure.sessionGroupId)
    }
    await clearUserSession(event)
  }

  return { logged_out: true }
})
