/*
 * Every rule that lets a literal string in the sources stay out of the dictionary, with its
 * reason. Test-only: the literal text test (`no-hardcoded-text.test.ts`) reads it, no app code
 * imports it, and the test pins this inventory, so a new rule or a longer list fails that test
 * until the inventory there is updated in the same change.
 *
 * Besides the rules below, the grammar itself puts some strings out of reach: module specifiers,
 * type annotations and literal types, property keys, operands of comparisons and `case` labels,
 * and directives such as 'use strict'. These are named in the test's header.
 */

/** A class of strings that are never interface text, recognised by the string alone. */
export interface ValueClass {
  readonly id: string
  readonly reason: string
  readonly matches: (text: string) => boolean
  /** Strings the class must cover; the test checks each one. */
  readonly examples: readonly string[]
}

/** A closed list of names, with why a literal in that position is never interface text. */
export interface NameList {
  readonly id: string
  readonly reason: string
  readonly names: readonly string[]
}

/** A file the scan skips or reads as data, by exact path. */
export interface FileExemption {
  readonly path: string
  readonly reason: string
}

const MODIFIER_NAMES: readonly string[] = ['Alt', 'AltGraph', 'Control', 'Meta', 'Shift']
const FUNCTION_KEY_COUNT = 12
const KEY_NAMES: readonly string[] = [
  'Backspace',
  'Enter',
  'Escape',
  'Tab',
  ...Array.from({ length: FUNCTION_KEY_COUNT }, (_, index) => `F${index + 1}`),
]
const CHORD_JOINER = '+'
const CHORD_KEY = /^(?:[A-Z0-9]|[\p{P}\p{S}])$/u

const HTML_TAG_NAMES: ReadonlySet<string> = new Set(
  [
    'a', 'abbr', 'article', 'aside', 'b', 'blockquote', 'body', 'button', 'code', 'details', 'div',
    'em', 'figure', 'footer', 'form', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'header', 'html', 'i',
    'img', 'input', 'kbd', 'label', 'li', 'main', 'nav', 'ol', 'option', 'p', 'pre', 'section',
    'select', 'small', 'span', 'strong', 'summary', 'svg', 'table', 'tbody', 'td', 'textarea',
    'th', 'thead', 'tr', 'ul',
  ],
)
const SELECTOR_LIST_SEPARATOR = ','
const SELECTOR_COMBINATOR = /\s*[>+~]\s*|\s+/u
const SELECTOR_COMPOUND =
  /^(?<tag>[a-z][a-z0-9]*|\*)?(?:\.[\w-]+|#[\w-]+|\[[\w-]+(?:[~|^$*]?=(?:"[^"]*"|'[^']*'|[\w-]+))?\]|::?[\w-]+(?:\([^()]*\))?)*$/u
const SELECTOR_SIGIL = /[.#[:]/u
const MEDIA_FEATURE = String.raw`\((?:[a-z]+-)*[a-z]+:\s[a-z0-9.]+\)`
const MEDIA_QUERY = new RegExp(String.raw`^${MEDIA_FEATURE}(?:\sand\s${MEDIA_FEATURE})*$`, 'u')

const isKeyChord = (text: string): boolean => {
  const parts = text.split(CHORD_JOINER)
  const key = parts.pop() ?? ''
  return (
    parts.length > 0 &&
    parts.every((part) => MODIFIER_NAMES.includes(part)) &&
    (KEY_NAMES.includes(key) || CHORD_KEY.test(key))
  )
}

const isSelectorCompound = (compound: string): boolean => {
  const match = SELECTOR_COMPOUND.exec(compound)
  const tag = match?.groups?.tag
  return compound.length > 0 && match !== null && (tag === undefined || tag === '*' || HTML_TAG_NAMES.has(tag))
}

const isSelectorList = (text: string): boolean =>
  SELECTOR_SIGIL.test(text) &&
  text
    .split(SELECTOR_LIST_SEPARATOR)
    .every((selector) => selector.trim().split(SELECTOR_COMBINATOR).every(isSelectorCompound))

/** Classes of strings that are names, not text. Inside a position that is shown, none applies. */
export const VALUE_CLASSES: readonly ValueClass[] = [
  {
    id: 'code-token',
    reason:
      'No whitespace and a lower-case first letter: identifiers, keys, event and class names, ' +
      'paths, addresses and MIME types. A single lower-case word that is shown is still flagged ' +
      'where the test can follow it to a shown position.',
    matches: (text) => !/\s/u.test(text) && /^\P{L}*\p{Ll}/u.test(text),
    examples: ['route.days', 'keydown', '#/session/', 'text/plain', 'en-GB', 'selector(:has(a))'],
  },
  {
    id: 'compound-identifier',
    reason: 'An upper-case word with an inner capital: type, class, error and event names.',
    matches: (text) => /^\p{Lu}[\p{L}\p{N}]*\p{Ll}\p{Lu}[\p{L}\p{N}]*$/u.test(text),
    examples: ['IpcError', 'DOMContentLoaded', 'TemplateLiteral', 'ArrowDown', 'AltGraph'],
  },
  {
    id: 'key-name',
    reason: 'Values of `KeyboardEvent.key` and modifier names, compared against events.',
    matches: (text) => KEY_NAMES.includes(text) || MODIFIER_NAMES.includes(text),
    examples: ['Escape', 'Enter', 'F5', 'Control', 'Shift'],
  },
  {
    id: 'key-chord',
    reason: 'Modifier names joined to a key with `+`, as `aria-keyshortcuts` writes them.',
    matches: isKeyChord,
    examples: ['Control+K', 'Control+Shift+F', 'Alt+Enter'],
  },
  {
    id: 'media-query',
    reason: 'A CSS media query of `(feature: value)` conditions.',
    matches: (text) => MEDIA_QUERY.test(text),
    examples: ['(prefers-color-scheme: dark)', '(prefers-reduced-motion: reduce) and (min-width: 40rem)'],
  },
  {
    id: 'css-selector',
    reason:
      'A CSS selector list of known tag names with at least one class, id, attribute or ' +
      'pseudo-class part; plain words such as "pre code" are not recognised.',
    matches: isSelectorList,
    examples: ['a[href^="#"], a[href^="https:"]', 'pre > code.shiki', '.row:hover'],
  },
]

/** Attributes whose value is a name, a token list, an address or a style, never shown text. */
export const CODE_ATTRIBUTES: NameList = {
  id: 'code-attributes',
  reason: 'The value is read by the engine or by code, never shown or read out.',
  names: [
    'accept', 'aria-controls', 'aria-describedby', 'aria-details', 'aria-errormessage', 'aria-flowto',
    'aria-keyshortcuts', 'aria-labelledby', 'aria-owns', 'aria-relevant', 'charset', 'class', 'd',
    'data-testid', 'for', 'headers', 'href', 'id', 'lang', 'media', 'pattern', 'points', 'rel',
    'sizes', 'src', 'srcset', 'style', 'transform', 'viewbox',
  ],
}

/** Input types whose `value` is not shown as text; `value` elsewhere than input or textarea is never shown. */
export const VALUE_HIDDEN_INPUT_TYPES: NameList = {
  id: 'value-hidden-input-types',
  reason: 'The value of these inputs is submitted or compared, never drawn.',
  names: ['checkbox', 'hidden', 'radio'],
}

/** Calls whose literal arguments are names: selectors, queries, event and attribute names, matches. */
export const NAME_ARGUMENT_CALLS: NameList = {
  id: 'name-argument-calls',
  reason:
    'Each argument names an element, attribute, event, selector or media query, or is matched ' +
    'against a string; none is drawn.',
  names: [
    'addEventListener', 'closest', 'createElement', 'createElementNS', 'endsWith', 'getAttribute',
    'getElementById', 'getPropertyValue', 'hasAttribute', 'includes', 'matchMedia',
    'matches', 'querySelector', 'querySelectorAll', 'removeAttribute', 'removeEventListener',
    'startsWith', 'supports',
  ],
}

/** Built-in error constructors; every shown error text is flagged, so their message stays code. */
export const ERROR_CONSTRUCTORS: NameList = {
  id: 'error-constructors',
  reason:
    'The message of a built-in error is for developers. Showing the text of any error (its ' +
    '`.message`, or a caught error turned into text) is flagged wherever the error was thrown.',
  names: [
    'AggregateError', 'DOMException', 'Error', 'EvalError', 'RangeError', 'ReferenceError', 'SyntaxError',
    'TypeError', 'URIError',
  ],
}

/** Namespace whose constructors take a locale and options, never text. */
export const LOCALE_NAMESPACE: NameList = {
  id: 'locale-namespace',
  reason: 'Arguments of `new Intl.X(...)` are locale tags and option values such as a time zone.',
  names: ['Intl'],
}

/** Files the scan reads not at all, or reads as data without rules for code. */
export const FILE_EXEMPTIONS: readonly FileExemption[] = [
  { path: '/src/lib/i18n/messages.ts', reason: 'The dictionary: the one place interface text lives.' },
  { path: '/src/lib/i18n/text-exemptions.ts', reason: 'This list; its reasons are prose for reviewers.' },
  {
    path: '/src/lib/smoke/samples.json',
    reason: 'Inputs of the debug smoke page (Markdown and attack samples); never shown as interface text.',
  },
  {
    path: '/src/lib/smoke/worker-targets.json',
    reason: 'What the smoke probe worker serves to itself; never shown as interface text.',
  },
  {
    path: '/src/lib/markdown/prepare-sample.txt',
    reason: 'Source code that warms up the highlighter; never shown.',
  },
]

/** Names of every list above, for the inventory the test pins. */
export const NAME_LISTS: readonly NameList[] = [
  CODE_ATTRIBUTES,
  VALUE_HIDDEN_INPUT_TYPES,
  NAME_ARGUMENT_CALLS,
  ERROR_CONSTRUCTORS,
  LOCALE_NAMESPACE,
]
