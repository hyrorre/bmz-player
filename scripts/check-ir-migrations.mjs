import { execFileSync } from 'node:child_process'
import { readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

export function checkMigrationTarget(source, worker) {
  const database = source.d1_databases?.find(({ binding }) => binding === 'DB')
  const target = worker.d1_databases?.find(({ binding }) => binding === 'DB')
  if (!database?.database_id || database.database_id !== target?.database_id) {
    throw new Error('Worker DB does not match wrangler.jsonc. Rebuild before deploying.')
  }
  if (
    !database.migrations_dir ||
    (database.migrations_table ?? 'd1_migrations') !== 'd1_migrations'
  ) {
    throw new Error('Unexpected D1 migration settings in wrangler.jsonc')
  }
  return database.migrations_dir
}

function migrationNames(files) {
  const required = files.filter((file) => file.endsWith('.sql')).sort()
  if (!required.length) throw new Error('No IR migrations found')
  return required
}

export function checkBuildMigrations(files, manifest) {
  const required = migrationNames(files)
  if (JSON.stringify(manifest) !== JSON.stringify(required)) {
    throw new Error('Worker migrations do not match the checkout. Rebuild before deploying.')
  }
  return required
}

export function checkMigrationHistory(files, response) {
  const required = migrationNames(files)
  const [query] = response
  if (query?.success !== true || !Array.isArray(query.results)) {
    throw new Error('Cannot verify D1 migration history')
  }
  const applied = new Set(query.results.map(({ name }) => name))
  const missing = required.filter((name) => !applied.has(name))
  if (missing.length) throw new Error(`Missing D1 migrations: ${missing.join(', ')}`)
}

if (import.meta.main === undefined) throw new Error('Use a supported Node.js version to deploy IR')
if (import.meta.main) {
  const { unstable_readConfig: readConfig } = await import('wrangler')
  const config = '.output/server/wrangler.json'
  const directory = checkMigrationTarget(
    readConfig({ config: 'wrangler.jsonc' }),
    readConfig({ config }),
  )
  const manifest = '.output/server/ir-migrations.json'
  const files = readdirSync(directory)
  if (process.argv[2] === '--record-build') {
    // Nuxt creates a fresh server output. Never retag an existing build.
    writeFileSync(manifest, JSON.stringify(migrationNames(files)), { flag: 'wx' })
    process.exit(0)
  }
  const required = checkBuildMigrations(files, JSON.parse(readFileSync(manifest, 'utf8')))
  // The project applies migrations via root Wrangler, independent of NuxtHub's
  // generated migrations_table. Read the ledger without creating or modifying it.
  const cli = fileURLToPath(
    new URL('bin/wrangler.js', import.meta.resolve('wrangler/package.json')),
  )
  const output = execFileSync(
    process.execPath,
    [
      cli,
      'd1',
      'execute',
      'DB',
      '--config',
      config,
      '--remote',
      '--json',
      '--command',
      'SELECT name FROM d1_migrations',
    ],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] },
  )
  checkMigrationHistory(required, JSON.parse(output))
  console.log('D1 migrations verified.')
}
