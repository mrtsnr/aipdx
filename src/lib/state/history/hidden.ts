/**
 * Which lines of a transcript the view hides by default, and why. Pure, and decided by the flags
 * and the shape of the blocks alone: the text of a message is never read.
 */

import type { MessageView } from '../../gen/MessageView'

/**
 * Why a line is hidden: a compaction summary, a side conversation, a line Claude Code added
 * (`is_meta`), or a line with nothing to show.
 */
export type HiddenReason = 'compact' | 'sidechain' | 'meta' | 'empty'

/**
 * The reason `message` is hidden, the first that applies in the order compaction summary, side
 * conversation, added by Claude Code, empty; `null` when it is shown. A message is empty when
 * every block is a text block whose text is `null` and that is not cut short, so a message with
 * no blocks is empty, while one with a thinking or tool block, or with a block left out for
 * the page size, is not. The index stores an empty text as no text, so `empty` covers a line
 * that held only a system reminder and a line sent with no text alike.
 */
export function hiddenReason(message: MessageView): HiddenReason | null {
  if (message.is_compact_summary) return 'compact'
  if (message.is_sidechain) return 'sidechain'
  if (message.is_meta) return 'meta'
  const empty = message.blocks.every((block) => block.kind === 'text' && block.text === null && !block.truncated)
  return empty ? 'empty' : null
}
