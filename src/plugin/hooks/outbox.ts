// This box's outbox, and how the plugin files an envelope into it (SKEIN-1517, slice 5 of
// docs/designs/one-outbox.md).
//
// The launcher makes `<fleet root>/.skein/outbox/<box>/` outside the box and binds it, alone,
// read-write into this box (`src/box-session.sh`, "This box's outbox"), so the directory says which
// box asked. skein reads each envelope there ONCE and copies it (`src/outbox.rs`), so an envelope is
// written under a dot name first and renamed into place whole: a half-written one would be refused,
// and rewriting it afterwards changes nothing. A request is taken back with a `withdraw` envelope,
// never by deleting its file, which looks exactly like a file lost by accident.
//
// Used by permask.ts for permission prompts and keeper.ts for rule asks. skein-mcp's
// `write_envelope` is the same rule for the tools.

import type { EngineInterface } from 'claude-code'

const BOX_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/

/**
 * This box's outbox, or null: outside a box skein launched, or in a box started before its outbox
 * existed, which has none it can write. The plugin never makes it: every outbox but this box's own
 * is under a read-only cover here.
 */
export async function ownOutbox($: EngineInterface): Promise<string | null> {
  const box = (await $.env.get('SKEIN_BOX')) ?? ''
  const fleet = (await $.env.get('SKEIN_FLEET_ROOT')) || '/boxes'
  if (!BOX_NAME.test(box) || box.includes('..')) return null
  const dir = `${fleet}/.skein/outbox/${box}`
  try {
    const ran = await $.process.run(['bash', '-c', '[ -d "$1" ] && [ ! -L "$1" ] && [ -w "$1" ]', 'skein-outbox', dir])

    return ran.exitCode === 0 ? dir : null
  } catch {
    return null
  }
}

/** File one envelope into the outbox `dir` as `<id>.json`, named only once it is whole. Whether it was filed. */
export async function fileEnvelope($: EngineInterface, dir: string, envelope: { id: string } & Record<string, unknown>): Promise<boolean> {
  const tmp = `${dir}/.tmp.${envelope.id}`
  try {
    await $.fs.write(tmp, `${JSON.stringify(envelope)}\n`)
    const ran = await $.process.run(['bash', '-c', 'mv -f -- "$1" "$2"', 'skein-outbox', tmp, `${dir}/${envelope.id}.json`])

    return ran.exitCode === 0
  } catch {
    return false
  }
}

/**
 * The id of the withdrawal that settles request `id`: `x-` and the id, cut to an id's 64
 * characters. skein spells it the same (`permask::withdrawal_of`), so a request is withdrawn once.
 */
export function withdrawalOf(id: string): string {
  return `x-${id}`.slice(0, 64)
}
