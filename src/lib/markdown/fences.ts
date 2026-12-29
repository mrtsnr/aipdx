/**
 * The opening line that makes the rest of a code block code again when the block was cut in two.
 *
 * A part shown as text was not parsed, and parsing it on the main thread could take as long as the
 * budget it ran past. Its lines are read here instead, by the rules markdown-it has for code blocks
 * and list items. A line before the rest can open only a code block that begins in one of the first
 * columns, so there is none for one in a quote or further in. Two rare forms are not followed: a line
 * of a list item's paragraph that begins before the item's content is taken for the end of the item,
 * and a marker with nothing after it always for an item.
 */
import { isFencePrefix } from './protocol'

/** What markdown-it takes for a line break. */
export const LINE_BREAK = /\r\n?|\n/gu
/** The marker of a code block and what follows it on its line. */
const FENCE = /^(`{3,}|~{3,})(.*)$/su
const LIST_MARKER = /^(?:[-+*]|\d+[.)])(?=[\t ]|$)/u
/** Begins like a list item, but is a line across the page. */
const RULE = /^([-*])[\t ]*(?:\1[\t ]*){2,}$/u
const SPACES_ONLY = /^[\t ]*$/u
const TAB_WIDTH = 4
/** Indented this far past its container, a line opens and closes nothing. */
const CODE_INDENT = 4

/** Where the text of a line begins, as the column it is shown in, and that text. */
interface Line {
  readonly column: number
  readonly text: string
}

interface OpenFence {
  readonly marker: string
  /** The column its list item has its content in, 0 outside lists; a line before it ends the item and the block. */
  readonly container: number
  readonly prefix: string
}

/** The opening line, for the rest of `text`, of the code block that is still open at its end; empty when there is none. */
export function openFencePrefix(text: string): string {
  let open: OpenFence | null = null
  // The columns the open list items have their content in, from the outermost.
  let items: number[] = []
  for (const source of text.split(LINE_BREAK)) {
    const line = skipSpaces(source, 0)
    if (line.text === '') continue
    if (open !== null && line.column >= open.container) {
      if (closes(open, line)) open = null
      continue
    }
    items = items.filter((column) => column <= line.column)
    open = opensFence(enterItems(line, items), items.at(-1) ?? 0)
  }
  return open?.prefix ?? ''
}

/** `opening`, the indent and marker, with the language of `info` when the name fits; empty when nothing does. */
export function openingLine(opening: string, info: string): string {
  const language = info.trim().split(/\s+/u)[0]
  return [`${opening}${language}\n`, `${opening}\n`].find(isFencePrefix) ?? ''
}

function skipSpaces(text: string, from: number): Line {
  let column = from
  let at = 0
  for (; text[at] === ' ' || text[at] === '\t'; at += 1) column += text[at] === '\t' ? TAB_WIDTH - (column % TAB_WIDTH) : 1
  return { column, text: text.slice(at) }
}

/**
 * What follows the list markers `line` begins with; each adds the column of its content to `items`.
 * One indented so far that it is code counts too: what begins in it is too far in to be opened again.
 */
function enterItems(line: Line, items: number[]): Line {
  if (RULE.test(line.text)) return line
  let content = line
  for (let marker = LIST_MARKER.exec(line.text); marker !== null; marker = LIST_MARKER.exec(content.text)) {
    const end = content.column + marker[0].length
    content = skipSpaces(content.text.slice(marker[0].length), end)
    // With nothing after the marker, or indented code, the content begins one column after it.
    items.push(content.text === '' || content.column - end > CODE_INDENT ? end + 1 : content.column)
  }
  return content
}

function opensFence({ column, text }: Line, container: number): OpenFence | null {
  const [, marker, info] = (column - container < CODE_INDENT && FENCE.exec(text)) || []
  // With a backtick after it, a marker of backticks begins code within a line.
  if (marker === undefined || (marker.startsWith('`') && info.includes('`'))) return null
  return { marker, container, prefix: openingLine(' '.repeat(column) + marker, info) }
}

function closes(open: OpenFence, { column, text }: Line): boolean {
  const [, marker, after] = (column - open.container < CODE_INDENT && FENCE.exec(text)) || []
  return marker !== undefined && marker.startsWith(open.marker) && SPACES_ONLY.test(after)
}
