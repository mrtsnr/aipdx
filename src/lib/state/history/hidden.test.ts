import { describe, expect, it } from 'vitest'
import type { BlockKind } from '../../gen/BlockKind'
import type { BlockView } from '../../gen/BlockView'
import type { MessageView } from '../../gen/MessageView'
import { hiddenReason, type HiddenReason } from './hidden'

// Every block kind once: a kind added to or removed from the generated type fails the type check.
const EVERY_BLOCK_KIND = {
  text: true,
  tool_use: true,
  tool_result: true,
  thinking: true,
  redacted_thinking: true,
  image: true,
  document: true,
  title: true,
  other: true,
} as const satisfies Record<BlockKind, true>
const BLOCK_KINDS = Object.keys(EVERY_BLOCK_KIND) as BlockKind[]

function block(kind: BlockKind, text: string | null, truncated = false): BlockView {
  return { index: 0, kind, text, truncated, tool_name: kind === 'tool_use' ? 'Bash' : null, is_error: null }
}

function message(blocks: BlockView[], flags: Partial<MessageView> = {}): MessageView {
  return { id: 1, role: 'user', ts: null, is_sidechain: false, is_meta: false, is_compact_summary: false, blocks, ...flags }
}

const SHOWN = [block('text', 'hello')]

describe('hiddenReason', () => {
  it('shows a line with text and no flag', () => {
    expect(hiddenReason(message(SHOWN))).toBeNull()
  })

  it.each([
    [{ is_compact_summary: true }, 'compact'],
    [{ is_sidechain: true }, 'sidechain'],
    [{ is_meta: true }, 'meta'],
    [{ is_compact_summary: true, is_sidechain: true }, 'compact'],
    [{ is_compact_summary: true, is_meta: true }, 'compact'],
    [{ is_sidechain: true, is_meta: true }, 'sidechain'],
    [{ is_compact_summary: true, is_sidechain: true, is_meta: true }, 'compact'],
  ] as const)('hides a line flagged %o as %s', (flags, reason) => {
    expect(hiddenReason(message(SHOWN, flags))).toBe(reason)
    expect(hiddenReason(message([], flags))).toBe(reason)
  })

  it.each([
    ['no blocks', []],
    ['one text block without text', [block('text', null)]],
    ['several text blocks without text', [block('text', null), block('text', null)]],
  ])('hides a line with %s as empty', (_, blocks) => {
    expect(hiddenReason(message(blocks))).toBe('empty')
  })

  it.each(BLOCK_KINDS.filter((kind) => kind !== 'text'))('shows a line whose only block is %s, even without text', (kind) => {
    expect(hiddenReason(message([block(kind, null)]))).toBeNull()
  })

  it.each([
    ['a text block left out for the page size', [block('text', null, true)]],
    ['a text block without text beside one cut short', [block('text', null), block('text', null, true)]],
    ['a text block without text beside a tool call', [block('text', null), block('tool_use', null)]],
    ['a thinking block cut short', [block('thinking', null, true)]],
    ['an empty string as text', [block('text', '')]],
  ])('shows a line with %s', (_, blocks) => {
    expect(hiddenReason(message(blocks))).toBeNull()
  })

  it.each([
    ['a system reminder', '<system-reminder>synthetic note</system-reminder>'],
    ['a command note', '<command-name>/synthetic</command-name>'],
    ['blank space', '   '],
  ])('reads the flags and never the text: a user line that is %s is shown', (_, text) => {
    expect(hiddenReason(message([block('text', text)], { role: 'user' }))).toBeNull()
  })

  it('leaves the message as it was', () => {
    const shown = Object.freeze(message(Object.freeze([Object.freeze(block('text', null))]) as BlockView[], { is_meta: true }))
    const copy = structuredClone(shown)
    expect(hiddenReason(shown)).toBe('meta' satisfies HiddenReason)
    expect(shown).toEqual(copy)
  })
})
