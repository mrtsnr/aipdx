/**
 * Where a long source is cut. What is shown ends between two blocks, or inside a block that is
 * longer than a whole piece, and says where the rest begins, so nothing of the source is lost or
 * shown twice: apart from the prefix, both parts together are the source, character for character.
 *
 * The limit bounds the work of a render, so it counts UTF-16 code units like the other limits.
 */
import type { Env, MarkdownIt, Token } from 'markdown-it'
import { LINE_BREAK, openingLine } from './fences'

/** The part of a source that is rendered. */
export interface SourcePiece {
  readonly tokens: Token[]
  /** Where the rest of the source begins; null when nothing is left. */
  readonly restStart: number | null
  /** Put before the rest so that it keeps its meaning: the opening line of a code block cut in two. */
  readonly restPrefix: string
}

/** A piece longer than this for the embedded images in it is cut before the image that is too much. */
const LONGEST_PIECE = 1_048_576
// Without the `u` flag, or `i` would let a letter outside ASCII stand for one in the prefix.
const EMBEDDED_IMAGE = /data:image\/[0-9a-z.+-]{1,64};base64,([0-9a-z+/]+={0,2})/gi
/** The lines of a token's content, where every line break is one character; the last may lack it. */
const CONTENT_LINE = /[^\n]*\n|[^\n]+$/gu
/** Two code units that make one character or one line break; under the `u` flag a pair would be read as one. */
const PAIR = /^(?:\r\n|[\uD800-\uDBFF][\uDC00-\uDFFF])$/
const FENCE_INDENT = /^ {0,3}/u
/** A cut inside a line is better than one that leaves more than this share of the piece out. */
const LINE_BREAK_SHARE = 0.5

/**
 * Parses the first piece of `source`: about `limit` long, not counting the payloads of embedded
 * images. Only the parsed piece tells which payloads belong to an image; in code or in a text they
 * are shown like any other text, so when that makes too much text those payloads count.
 */
export function parsePiece(md: MarkdownIt, source: string, limit: number, env: Env): SourcePiece {
  const longest = pieceLength(source, limit, new Map())
  const piece = parseUpTo(md, source, longest, env)
  if (longest === limit || shownLength(piece.tokens) <= limit) return piece
  const shorter = parseUpTo(md, source, pieceLength(source, limit, shownAddresses(piece.tokens, source)), env)
  // A shorter piece can take in an address the first one had cut, and show that one too.
  return shownLength(shorter.tokens) <= limit ? shorter : parseUpTo(md, source, limit, env)
}

function parseUpTo(md: MarkdownIt, source: string, longest: number, env: Env): SourcePiece {
  if (source.length <= longest) return { tokens: md.parse(source, env), restStart: null, restPrefix: '' }
  const end = cutBefore(source, longest)
  const piece = source.slice(0, end)
  const tokens = md.parse(piece, env)
  const starts = lineStarts(piece)
  const blocks = tokens.flatMap((token, index) => (opensBlock(token) ? [index] : []))
  const last = blocks.at(-1)
  // A block that ends before the piece does is whole; one that reaches its end may go on after it.
  if (last === undefined || lastLine(tokens[last]) < starts.length) return { tokens, restStart: end, restPrefix: '' }
  if (blocks.length > 1) {
    return { tokens: tokens.slice(0, last), restStart: starts[firstLine(tokens, last)], restPrefix: '' }
  }
  const prefix = fencePrefix(tokens[last], piece.slice(starts[firstLine(tokens, last)]))
  // Each rest has to be shorter than its source, or asking for more would never come to an end.
  return { tokens, restStart: end, restPrefix: prefix.length < end ? prefix : '' }
}

/** The length of the first piece of `source` when it is shown as text, where only the limit counts. */
export function textPieceLength(source: string, limit: number): number {
  return source.length <= limit ? source.length : cutBefore(source, limit)
}

/** The code and text `tokens` show. */
function shownTexts(tokens: readonly Token[]): string[] {
  return tokens.flatMap(({ children, content }) => (children === null ? [content] : shownTexts(children)))
}

function shownLength(tokens: readonly Token[]): number {
  return shownTexts(tokens).reduce((length, text) => length + text.length, 0)
}

/** The addresses of embedded images that are shown as text, and where the first block begins that shows each. */
function shownAddresses(tokens: readonly Token[], source: string): Map<string, number> {
  const starts = lineStarts(source)
  const shown = new Map<string, number>()
  let line = 0
  for (const token of tokens) {
    line = token.map?.[0] ?? line
    for (const address of shownTexts([token]).flatMap((text) => text.match(EMBEDDED_IMAGE) ?? [])) {
      if (!shown.has(address)) shown.set(address, starts[line])
    }
  }
  return shown
}

/** `limit` and the payloads of the embedded images that begin before it, but for those `shown` as text from a place on. */
function pieceLength(source: string, limit: number, shown: ReadonlyMap<string, number>): number {
  let length = limit
  for (const match of source.slice(0, LONGEST_PIECE).matchAll(EMBEDDED_IMAGE)) {
    if (match.index >= (shown.get(match[0]) ?? source.length)) continue
    const payload = match[1].length
    const payloadStart = match.index + match[0].length - payload
    if (payloadStart >= length || length + payload > LONGEST_PIECE) break
    length += payload
  }
  return length
}

/** The last place up to `longest` where a line ends, or else one between two characters. */
function cutBefore(source: string, longest: number): number {
  for (let at = longest; at > longest * LINE_BREAK_SHARE; at -= 1) if (isLineEnd(source, at)) return at
  return PAIR.test(source.slice(longest - 1, longest + 1)) ? longest - 1 : longest
}

function isLineEnd(source: string, at: number): boolean {
  const before = source[at - 1]
  return before === '\n' || (before === '\r' && source[at] !== '\n')
}

/** Where each line of `text` begins. */
function lineStarts(text: string): number[] {
  const starts = [0]
  for (const match of text.matchAll(LINE_BREAK)) starts.push(match.index + match[0].length)
  // Nothing follows the last line break.
  if (starts.at(-1) === text.length) starts.pop()
  return starts
}

function opensBlock(token: Token): boolean {
  return token.level === 0 && token.nesting >= 0
}

/** The line after the last one of the block. */
function lastLine(token: Token): number {
  return token.map?.[1] ?? 0
}

/** The first line of the block at `index`. An alert says it begins after its title, which is a token of its own. */
function firstLine(tokens: readonly Token[], index: number): number {
  const lines = tokens.slice(index, index + 2).flatMap((token) => token.map?.[0] ?? [])
  return Math.min(...lines)
}

/** The opening line that makes the rest of `block` code again, or nothing when it is no code block or is closed. */
function fencePrefix(block: Token, source: string): string {
  if (block.type !== 'fence' || block.map === null) return ''
  const linesAfterOpening = block.map[1] - block.map[0] - 1
  const contentLines = block.content.match(CONTENT_LINE)?.length ?? 0
  if (linesAfterOpening > contentLines) return ''
  return openingLine((FENCE_INDENT.exec(source)?.[0] ?? '') + block.markup, block.info)
}
