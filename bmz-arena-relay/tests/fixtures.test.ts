// The frames written by `serde_json` for the Rust types, shared with
// crates/bmz-arena-proto/tests/relay_fixtures.rs.

import { expect, test } from 'bun:test'
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import * as limits from '../src/limits'
import * as wire from '../src/wire'

const dir = join(import.meta.dir, '../../crates/bmz-arena-proto/tests/fixtures/relay')
const read = (file: string) => JSON.parse(readFileSync(join(dir, file), 'utf8'))

const builders: Record<string, (args: any) => string> = {
  welcome: (a) => wire.welcomeText(a),
  joined: (a) => wire.joinedText(a.seat, a.name, a.conn, a.membership_id),
  left: (a) => wire.leftText(a.seat),
  down: (a) => wire.downText(a.seat),
  up: (a) => wire.upText(a.seat, a.conn),
  msg: (a) => wire.msgText(a.from, a.conn, a.body),
  closed: (a) => wire.closedText(a.reason),
}

const cases = readdirSync(dir)
  .filter((file) => file !== 'constants.json')
  .map((file) => read(file))

test('there are cases of both directions', () => {
  expect(new Set(cases.map((c) => c.direction))).toEqual(new Set(['to_relay', 'from_relay']))
})

test.each(cases.map((c) => [c.name, c]))('%s', (_name, { direction, text, args }) => {
  if (direction === 'to_relay') {
    expect(wire.parseFrame(text)).toEqual(args)
  } else {
    expect(builders[args.type](args)).toBe(text)
  }
})

test('the constants are the ones of the Rust crates', () => {
  const constants = read('constants.json')
  for (const [name, value] of Object.entries(constants)) {
    expect(limits[name as keyof typeof limits]).toBe(value as number)
  }
})
