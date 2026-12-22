/**
 * What the app adds to markdown-it: task lists and alerts, classes in place of inline styles, and
 * the element around a table that scrolls. This is about shape only: whatever comes out of here is
 * cleaned on the main thread, which decides what may reach the page.
 */
import { alert } from '@mdit/plugin-alert'
import { tasklist } from '@mdit/plugin-tasklist'
import type { MarkdownIt, StateCore, Token } from 'markdown-it'

const CLASS = 'class'
const STYLE = 'style'
const TABLE_CLASS = 'markdown-table'
const ALIGNMENT_CLASS_PREFIX = 'markdown-align-'
// The style markdown-it writes on the cells of an aligned column; the policy for styles is classes only.
const ALIGNMENT_STYLE = /^text-align:(left|center|right)$/u

/** Adds the plugins and token changes to `md`. */
export function addMarkdownRules(md: MarkdownIt): void {
  md.use(alert)
  // The label wraps box and text, so the box has a name; the plugin writes no ids that could repeat.
  md.use(tasklist, { disabled: true, label: true })
  md.core.ruler.push('app_tables', restyleTables)
}

/** Turns column alignment into classes and puts every table into an element that can scroll. */
function restyleTables(state: StateCore): void {
  const tokens: Token[] = []
  let depth = 0
  for (const token of state.tokens) {
    if (token.type === 'table_open') {
      tokens.push(tableWrapper(state, token, 1))
      depth = 1
    }
    token.level += depth
    alignByClass(token)
    tokens.push(token)
    if (token.type === 'table_close') {
      tokens.push(tableWrapper(state, token, -1))
      depth = 0
    }
  }
  state.tokens = tokens
}

/** The opening (1) or closing (-1) token around `table`, at the level and lines the table had. */
function tableWrapper(state: StateCore, table: Token, nesting: 1 | -1): Token {
  const wrapper = new state.Token(nesting === 1 ? 'table_wrapper_open' : 'table_wrapper_close', 'div', nesting)
  wrapper.block = true
  wrapper.level = nesting === 1 ? table.level : table.level - 1
  wrapper.map = table.map
  if (nesting === 1) wrapper.attrSet(CLASS, TABLE_CLASS)
  return wrapper
}

function alignByClass(token: Token): void {
  const alignment = ALIGNMENT_STYLE.exec(String(token.attrGet(STYLE)))?.[1]
  if (alignment !== undefined) token.attrs = [[CLASS, `${ALIGNMENT_CLASS_PREFIX}${alignment}`]]
}
