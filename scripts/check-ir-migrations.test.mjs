import { expect, test } from 'bun:test'
import { checkMigrationHistory, checkMigrationTarget } from './check-ir-migrations.mjs'

test('deployment checks the root ledger against the actual Worker DB', () => {
  const db = { binding: 'DB', database_id: 'ir', migrations_dir: 'migrations' }
  const source = { d1_databases: [db] }
  expect(
    checkMigrationTarget(source, {
      d1_databases: [{ ...db, migrations_table: '_hub_migrations' }],
    }),
  ).toBe('migrations')
  expect(() => checkMigrationTarget(source, {})).toThrow()
  expect(() =>
    checkMigrationTarget(source, { d1_databases: [{ ...db, database_id: 'other' }] }),
  ).toThrow()
})

test('deployment fails on missing intermediate migrations and unreadable history', () => {
  const files = ['0027_repair.sql', '0026_delete.sql', 'meta']
  const results = [{ name: '0027_repair.sql' }]
  const history = [{ success: true, results }]
  expect(() => checkMigrationHistory(files, history)).toThrow('0026_delete.sql')
  results.push({ name: '0026_delete.sql' })
  expect(() => checkMigrationHistory(files, history)).not.toThrow()
  expect(() => checkMigrationHistory([], history)).toThrow()
  for (const bad of [[], [{ success: false, results }], [{ success: true }]]) {
    expect(() => checkMigrationHistory(files, bad)).toThrow()
  }
})
