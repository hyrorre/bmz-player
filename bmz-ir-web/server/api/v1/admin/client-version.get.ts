import { setHeader } from 'h3'
import { getClientVersionPolicy } from '../../../services/ir/client_version'
import { requireIrAdmin } from '../../../utils/admin'

export default defineEventHandler(async (event) => {
  await requireIrAdmin(event)
  setHeader(event, 'Cache-Control', 'no-store')
  return getClientVersionPolicy()
})
