/**
 * Collects Shiki's colour classes into one constructed style sheet. The rules
 * come from the worker, so the whole text must match the narrow shape Shiki emits:
 * rules on `.__shiki_*` classes that only set Shiki's own colour and font variables.
 * Those variables do nothing outside highlighted code (see `shiki.css`).
 */
import './shiki.css'

/** Something that can adopt constructed style sheets (the document, a shadow root). */
export interface StyleSheetHost {
  adoptedStyleSheets: CSSStyleSheet[]
}

const HEX_DIGIT = '[0-9a-fA-F]'

// Declarations Shiki writes for a token class: a variable per theme, a colour or a font keyword.
const PROPERTY = '--shiki-(?:light|dark)(?:-bg|-font-style|-font-weight|-text-decoration)?'
const VALUE = `(?:#(?:${HEX_DIGIT}{3,4}|${HEX_DIGIT}{6}|${HEX_DIGIT}{8})|italic|bold|normal|underline|line-through|none|inherit)`
const DECLARATION = `${PROPERTY}:${VALUE}`
const RULE = `\\.__shiki_[0-9a-z]+\\{${DECLARATION}(?:;${DECLARATION})*;?\\}`

// The whole text, start to end, is a run of rules; nothing may come before, between or after them.
const SHEET = new RegExp(`^(?:${RULE})+$`, 'u')
const RULES = new RegExp(RULE, 'gu')

export class ShikiStyleSheet {
  readonly #host: StyleSheetHost
  readonly #rules = new Set<string>()
  #sheet: CSSStyleSheet | null = null

  constructor(host: StyleSheetHost = document) {
    this.#host = host
  }

  /** Adds the rules; false (and nothing added) when the text is not made of the expected rules. */
  add(css: string): boolean {
    const rules = parseRules(css)
    if (rules === null) return false
    const fresh = rules.filter((rule) => !this.#rules.has(rule))
    if (fresh.length === 0) return true
    for (const rule of fresh) this.#rules.add(rule)
    this.#sheet ??= this.#adoptSheet()
    this.#sheet.replaceSync([...this.#rules].join('\n'))
    return true
  }

  #adoptSheet(): CSSStyleSheet {
    const sheet = new CSSStyleSheet()
    this.#host.adoptedStyleSheets = [...this.#host.adoptedStyleSheets, sheet]
    return sheet
  }
}

function parseRules(css: string): string[] | null {
  if (css === '') return []
  if (!SHEET.test(css)) return null
  return css.match(RULES) ?? []
}
