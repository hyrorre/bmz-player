import { requireIrAdmin } from '../../../../utils/admin'

export default defineEventHandler(async (event) => {
  await requireIrAdmin(event)
  const task = await runTask('difficulty-tables:sync', {
    context: { cloudflare: event.context.cloudflare ?? event.context._platform?.cloudflare },
  })
  return task.result
})
