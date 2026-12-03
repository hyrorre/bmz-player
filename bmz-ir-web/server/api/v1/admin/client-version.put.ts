import { readBody, setHeader } from 'h3'
import { updateClientVersionPolicy } from '../../../services/ir/client_version'
import { requireIrAdmin } from '../../../utils/admin'

export default defineEventHandler(async (event) => {
  const admin = await requireIrAdmin(event)
  setHeader(event, 'Cache-Control', 'no-store')
  return updateClientVersionPolicy(admin.id, await readBody(event))
})
