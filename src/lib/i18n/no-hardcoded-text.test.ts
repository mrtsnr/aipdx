import { parse } from 'svelte/compiler'
import { describe, expect, it } from 'vitest'

/*
 * Fails on user-facing text written anywhere but the dictionary (`src/lib/i18n/messages.ts`).
 *
 * Scanned: every `.svelte` file under `src/` (markup, scripts and styles), every other `.ts` file
 * under `src/` except tests, and every `.css` file under `src/`.
 *
 * Flagged as user-facing text:
 *  1. Markup text: a text node with a letter.
 *  2. Shown values: inside an output tag (`{…}`, `{@html …}`), the value of a TEXT_ATTRIBUTES
 *     attribute, a value assigned to a TEXT_PROPERTIES property, or the value passed to
 *     `setAttribute` with a text attribute, any string with a letter that can become the shown
 *     value: the literal itself, either branch of `?:`, either side of `??`, `||`, `&&` and `+`,
 *     and the text of a template literal.
 *  3. Styles: a quoted string with a letter in a CSS `content` declaration.
 *  4. Prose anywhere else, in code and in other attribute values: a string with a letter that holds
 *     whitespace or whose first letter is upper case.
 *
 * Not user-facing, so ignored:
 *  a. The whole value of a CODE_ATTRIBUTES attribute (class lists, ids, links, relations).
 *  b. Code positions: module specifiers, property keys, TypeScript types, operands of `===`, `!==`,
 *     `==`, `!=`, `in` and `instanceof`, `case` labels, the key passed to `t()` or `plural()`,
 *     the modifier name passed to `getModifierState()`,
 *     the message of `new …Error()`, the name an error class gives itself (`this.name = …`), and
 *     directives such as 'use strict'.
 *  c. Under rule 4, a string without whitespace whose first letter is lower case: identifiers,
 *     dictionary keys, route segments, event names, class names, test ids, state names.
 *
 * Known gaps: a single lower-case word under rule 4 (`<X heading="close">`, `const L = 'close'`),
 * text put together at runtime from parts that are not literals, and files outside `src/`.
 */

/** Attributes whose value is shown to or read out to the user. */
const TEXT_ATTRIBUTES: ReadonlySet<string> = new Set([
  'alt',
  'aria-braillelabel',
  'aria-brailleroledescription',
  'aria-description',
  'aria-label',
  'aria-placeholder',
  'aria-roledescription',
  'aria-valuetext',
  'label',
  'placeholder',
  'title',
])

/** Attributes whose value is never shown: lists of tokens, references, addresses and styles. */
const CODE_ATTRIBUTES: ReadonlySet<string> = new Set([
  'accept',
  'aria-controls',
  'aria-describedby',
  'aria-details',
  'aria-errormessage',
  'aria-flowto',
  'aria-labelledby',
  'aria-owns',
  'aria-relevant',
  'charset',
  'class',
  'd',
  'data-testid',
  'for',
  'headers',
  'href',
  'id',
  'lang',
  'media',
  'pattern',
  'points',
  'rel',
  'sizes',
  'src',
  'srcset',
  'style',
  'transform',
  'viewbox',
])

/** DOM properties whose value is shown to or read out to the user. */
const TEXT_PROPERTIES: ReadonlySet<string> = new Set([
  'alt',
  'ariaBrailleLabel',
  'ariaBrailleRoleDescription',
  'ariaDescription',
  'ariaLabel',
  'ariaPlaceholder',
  'ariaRoleDescription',
  'ariaValueText',
  'innerHTML',
  'innerText',
  'label',
  'outerHTML',
  'placeholder',
  'textContent',
  'title',
])

/** Calls whose first argument is a name, never text: message keys and keyboard modifier names. */
const NAME_ARGUMENT_CALLS: ReadonlySet<string> = new Set(['t', 'plural', 'getModifierState'])

const COMPARISON_OPERATORS: ReadonlySet<string> = new Set(['===', '!==', '==', '!=', 'in', 'instanceof'])

/** Nodes that only wrap an expression, for types or grouping. */
const EXPRESSION_WRAPPERS: ReadonlySet<string> = new Set([
  'ChainExpression',
  'ParenthesizedExpression',
  'TSAsExpression',
  'TSInstantiationExpression',
  'TSNonNullExpression',
  'TSSatisfiesExpression',
  'TSTypeAssertion',
])

const TYPE_NODE_PREFIX = 'TS'
const ERROR_CLASS_SUFFIX = 'Error'
const SET_ATTRIBUTE = 'setAttribute'
const NAME_PROPERTY = 'name'
const CSS_CONTENT = 'content'
const TEMPLATE_PLACEHOLDER = '${…}'
const SCRIPT_END = '</script'

const LETTER = /\p{L}/u
const PROSE = /\s|^\P{L}*\p{Lu}/u
const CSS_STRING = /(["'])((?:\\.|(?!\1)[^\\])*)\1/gu
const CSS_ESCAPE = /\\[0-9a-f]{1,6}\s?/giu

interface Node {
  readonly type?: unknown
  readonly [key: string]: unknown
}

type TextTest = (text: string) => boolean
type Visitor = (node: Node, finder: Finder) => void

const isNode = (value: unknown): value is Node => typeof value === 'object' && value !== null
const hasLetter: TextTest = (text) => LETTER.test(text)
const isProse: TextTest = (text) => hasLetter(text) && PROSE.test(text)
const isStringLiteral = (value: unknown): boolean =>
  isNode(value) && value.type === 'Literal' && typeof value.value === 'string'

/** Walks a Svelte or ESTree AST and collects the user-facing text it finds. */
class Finder {
  readonly found: string[] = []
  readonly #seen = new WeakSet<object>()

  /** Visits any node: markup, script or style. */
  code(value: unknown): void {
    if (Array.isArray(value)) return value.forEach((item) => this.code(item))
    if (!isNode(value) || this.#seen.has(value)) return
    this.#seen.add(value)
    const type = typeof value.type === 'string' ? value.type : ''
    const visit = VISITORS.get(type)
    if (visit !== undefined) return visit(value, this)
    if (EXPRESSION_WRAPPERS.has(type)) return this.code(value.expression)
    if (type.startsWith(TYPE_NODE_PREFIX)) return
    this.children(value)
  }

  /** Visits an expression whose value is shown to the user. */
  shown(value: unknown): void {
    if (!isNode(value)) return
    switch (value.type) {
      case 'Literal':
        return this.flagIf(value.value, hasLetter)
      case 'TemplateLiteral':
        this.flagIf(templateText(value), hasLetter)
        return (value.expressions as unknown[]).forEach((expression) => this.shown(expression))
      case 'ConditionalExpression':
        this.code(value.test)
        this.shown(value.consequent)
        return this.shown(value.alternate)
      case 'LogicalExpression':
        this.shown(value.left)
        return this.shown(value.right)
      default:
        return this.#shownOther(value)
    }
  }

  children(node: Node): void {
    Object.entries(node).forEach(([key, child]) => key !== 'metadata' && this.code(child))
  }

  flagIf(text: unknown, test: TextTest): void {
    if (typeof text === 'string' && test(text)) this.found.push(text.trim())
  }

  #shownOther(value: Node): void {
    if (value.type === 'BinaryExpression' && value.operator === '+') {
      this.shown(value.left)
      return this.shown(value.right)
    }
    if (typeof value.type === 'string' && EXPRESSION_WRAPPERS.has(value.type)) return this.shown(value.expression)
    this.code(value)
  }
}

const VISITORS: ReadonlyMap<string, Visitor> = new Map<string, Visitor>([
  ['Text', (node, f) => f.flagIf(node.data, hasLetter)],
  ['Comment', () => {}],
  ['ExpressionTag', (node, f) => f.shown(node.expression)],
  ['HtmlTag', (node, f) => f.shown(node.expression)],
  ['Attribute', visitAttribute],
  ['StyleDirective', () => {}],
  ['Declaration', visitDeclaration],
  ['Literal', (node, f) => f.flagIf(node.value, isProse)],
  ['TemplateLiteral', visitTemplate],
  ['ImportDeclaration', () => {}],
  ['ExportAllDeclaration', () => {}],
  ['ImportExpression', () => {}],
  ['ExportNamedDeclaration', (node, f) => f.code(node.declaration)],
  ['Property', visitKeyed],
  ['PropertyDefinition', visitKeyed],
  ['MethodDefinition', visitKeyed],
  ['MemberExpression', visitMember],
  ['BinaryExpression', visitBinary],
  ['SwitchCase', visitCase],
  ['CallExpression', visitCall],
  ['NewExpression', visitNew],
  ['AssignmentExpression', visitAssignment],
  ['ExpressionStatement', visitStatement],
])

function visitAttribute(node: Node, f: Finder): void {
  const name = String(node.name).toLowerCase()
  if (CODE_ATTRIBUTES.has(name)) return
  const isText = TEXT_ATTRIBUTES.has(name)
  const parts: unknown[] = Array.isArray(node.value) ? node.value : [node.value]
  for (const part of parts) {
    if (!isNode(part)) continue
    if (part.type === 'Text') f.flagIf(part.data, isText ? hasLetter : isProse)
    else if (isText) f.shown(part.expression)
    else f.code(part.expression)
  }
}

function visitDeclaration(node: Node, f: Finder): void {
  if (node.property !== CSS_CONTENT || typeof node.value !== 'string') return
  for (const [, , text] of node.value.matchAll(CSS_STRING)) f.flagIf(text.replace(CSS_ESCAPE, ''), hasLetter)
}

function visitTemplate(node: Node, f: Finder): void {
  f.flagIf(templateText(node), isProse)
  f.code(node.expressions)
}

function visitCase(node: Node, f: Finder): void {
  codeUnlessLiteral(node.test, f)
  f.code(node.consequent)
}

// A directive such as 'use strict' is not text.
function visitStatement(node: Node, f: Finder): void {
  if (node.directive === undefined) f.code(node.expression)
}

function visitKeyed(node: Node, f: Finder): void {
  if (node.computed === true) f.code(node.key)
  f.code(node.value)
}

function visitMember(node: Node, f: Finder): void {
  f.code(node.object)
  if (node.computed === true) codeUnlessLiteral(node.property, f)
}

function visitBinary(node: Node, f: Finder): void {
  if (typeof node.operator !== 'string' || !COMPARISON_OPERATORS.has(node.operator)) return f.children(node)
  codeUnlessLiteral(node.left, f)
  codeUnlessLiteral(node.right, f)
}

function visitCall(node: Node, f: Finder): void {
  const callee = calleeName(node.callee)
  const [first, second, ...rest] = node.arguments as unknown[]
  f.code(node.callee)
  if (NAME_ARGUMENT_CALLS.has(callee)) codeUnlessLiteral(first, f)
  else f.code(first)
  if (callee === SET_ATTRIBUTE && isTextAttributeName(first)) f.shown(second)
  else f.code(second)
  f.code(rest)
}

function visitNew(node: Node, f: Finder): void {
  f.code(node.callee)
  const args = node.arguments as unknown[]
  if (calleeName(node.callee).endsWith(ERROR_CLASS_SUFFIX)) args.forEach((arg) => codeUnlessLiteral(arg, f))
  else f.code(args)
}

function visitAssignment(node: Node, f: Finder): void {
  f.code(node.left)
  const target = isNode(node.left) && node.left.type === 'MemberExpression' ? node.left : undefined
  const property = target === undefined || target.computed === true ? '' : calleeName(target)
  if (TEXT_PROPERTIES.has(property)) return f.shown(node.right)
  const onThis = isNode(target?.object) && target.object.type === 'ThisExpression'
  if (property === NAME_PROPERTY && onThis) return codeUnlessLiteral(node.right, f)
  f.code(node.right)
}

function codeUnlessLiteral(value: unknown, f: Finder): void {
  if (!isStringLiteral(value)) f.code(value)
}

/** The called name: `f` for `f()` and `obj.f()`. */
function calleeName(callee: unknown): string {
  if (!isNode(callee)) return ''
  if (callee.type === 'Identifier') return String(callee.name)
  if (callee.type === 'MemberExpression' && isNode(callee.property)) return calleeName(callee.property)
  return ''
}

function isTextAttributeName(value: unknown): boolean {
  return isNode(value) && typeof value.value === 'string' && TEXT_ATTRIBUTES.has(value.value.toLowerCase())
}

/** The literal text of a template literal, with a placeholder for each embedded expression. */
function templateText(node: Node): string {
  const quasis = node.quasis as ReadonlyArray<{ readonly value: { readonly cooked: string | null } }>
  return quasis.map((quasi) => quasi.value.cooked ?? '').join(TEMPLATE_PLACEHOLDER)
}

/** User-facing text in a Svelte component: markup, scripts and styles. */
function findInComponent(source: string): string[] {
  const finder = new Finder()
  finder.code(parse(source, { modern: true }))
  return finder.found
}

/** User-facing text in a TypeScript module, parsed through the Svelte script parser. */
function findInModule(source: string): string[] {
  if (source.includes(SCRIPT_END)) throw new Error('a module that contains a closing script tag cannot be scanned')
  return findInComponent(`<script lang="ts" module>${source}</script>`)
}

/** User-facing text in a stylesheet. */
function findInStylesheet(source: string): string[] {
  return findInComponent(`<style>${source}</style>`)
}

// Glob options have to be written out: Vite reads them before the module runs.
const components = import.meta.glob<string>('/src/**/*.svelte', { query: '?raw', import: 'default', eager: true })
const modules = import.meta.glob<string>(
  ['/src/**/*.ts', '!/src/**/*.test.ts', '!/src/**/*.d.ts', '!/src/lib/i18n/messages.ts'],
  { query: '?raw', import: 'default', eager: true },
)
const stylesheets = import.meta.glob<string>('/src/**/*.css', { query: '?raw', import: 'default', eager: true })

describe('literal text detection in components', () => {
  it.each([
    ['a text node', '<p>Loading sessions</p>'],
    ['a visible attribute', '<input placeholder="Search" />'],
    ['an aria label', '<button aria-label="Close">x</button>'],
    ['a role description', '<span aria-roledescription="badge"></span>'],
    ['a title attribute', '<button title="Copy id"></button>'],
    ['an alt text', '<img alt="Logo" src="/a.png" />'],
    ['a string expression', `<p>{'Loading'}</p>`],
    ['a lower-case string expression', `<p>{'loading'}</p>`],
    ['a template literal', '<p>{`Loading`}</p>'],
    ['a template literal around a value', '<p>{`${n} items`}</p>'],
    ['a template literal in a title', '<p title={`${n} sessions`}></p>'],
    ['a literal in an attribute expression', `<button aria-label={'Close'}></button>`],
    ['text inside a block', '{#if ok}<span>Done</span>{/if}'],
    ['text in an else branch', '{#each items as item}<p>{item}</p>{:else}<p>No sessions</p>{/each}'],
    ['text inside a snippet', '{#snippet row()}<td>Name</td>{/snippet}'],
    ['a number with a unit', '<p>{n} items</p>'],
    ['a document title', '<svelte:head><title>AIPDX</title></svelte:head>'],
    ['a conditional', `<p>{ok ? 'ready' : 'loading'}</p>`],
    ['a default value', `<p>{name ?? 'Untitled'}</p>`],
    ['a concatenation', `<p>{n + ' items'}</p>`],
    ['a conditional attribute', `<button aria-label={ok ? 'Open' : 'Close'}></button>`],
    ['a script constant', `<script>const LABEL = 'Close'</script><p>{LABEL}</p>`],
    ['a script assignment to textContent', `<script>let el; el.textContent = 'loading'</script>`],
    ['a script setAttribute with a text attribute', `<script>el.setAttribute('aria-label', 'close')</script>`],
    ['an input value', '<input type="submit" value="Send" />'],
    ['a component prop', '<Dialog heading="Delete everything" />'],
    ['a render argument', `{@render row('Name')}`],
    ['a const tag', `{#if ok}{@const label = 'Name'}<p>{label}</p>{/if}`],
    ['a spread object', `<button {...{ title: 'Close' }}></button>`],
    ['an attachment argument', `<button {@attach tip('Copy')}></button>`],
    ['a data attribute', '<button data-tooltip="Copy id"></button>'],
    ['a meta content', '<svelte:head><meta name="description" content="History viewer" /></svelte:head>'],
    ['a call argument', `<p>{String('Loading')}</p>`],
    ['an array of words', `<p>{['No', 'sessions'].join(' ')}</p>`],
    ['an html tag', `{@html '<b>Bold</b>'}`],
    ['CSS generated content', '<p></p><style>p::after { content: "Loading"; }</style>'],
  ])('flags %s', (_case, source) => {
    expect(findInComponent(source)).not.toEqual([])
  })

  it.each([
    ['dictionary lookups', `<script>import { t } from './m'</script><p>{t('route.days')}</p>`],
    ['a lookup chosen by a condition', `<p>{t(ok ? 'route.days' : 'route.usage')}</p>`],
    ['attributes that are not shown', '<div class="pane main" id="Main" data-state="open" role="tree"></div>'],
    ['test ids', '<div data-testid="Session row"></div>'],
    ['links and relations', '<a href="#/session/abc?msg=x" rel="noopener noreferrer">{t(KEY)}</a>'],
    ['punctuation and numbers', '<span>· — 42 / →</span>'],
    ['a template literal without letters', '<p>{`${n}`}</p>'],
    ['route segments and comparisons', `<p>{route.name === 'notFound' ? t('a') : t('b')}</p>`],
    ['class lists in expressions', `<p class={ok ? 'is open' : 'Closed'}>{t(KEY)}</p>`],
    ['event handlers with identifiers', `<button onclick={() => router.navigate({ name: 'days' })}></button>`],
    ['script code', `<script lang="ts">type Kind = 'Light theme' | 'dark'; const kind: Kind = 'dark'</script>`],
    [
      'styles without generated text',
      '<p></p><style>p::after { content: "→"; color: red } p { content: "\\201C"; }</style>',
    ],
    ['style directives', '<p style:font-family="Noto Sans"></p>'],
  ])('ignores %s', (_case, source) => {
    expect(findInComponent(source)).toEqual([])
  })

  it('reports a template literal by its text', () => {
    expect(findInComponent('<p>{`${n} items`}</p>')).toEqual(['${…} items'])
  })
})

describe('literal text detection in modules', () => {
  it.each([
    ['an exported constant', `export const PROBE_LABEL = 'Close'`],
    ['a sentence in a lower-case constant', `const message = 'no sessions yet'`],
    ['an assignment to a shown property', `document.title = 'aipdx'`],
    ['a conditional label', `export const label = (ok: boolean) => (ok ? 'Ready' : 'Wait')`],
  ])('flags %s', (_case, source) => {
    expect(findInModule(source)).not.toEqual([])
  })

  it.each([
    ['imports and exports', `import { a } from './Some Module'\nexport * from './Other'`],
    ['type unions and interfaces', `type Theme = 'Light' | 'Dark'\ninterface X { readonly kind: 'Some kind' }`],
    ['identifiers and keys', `const PAGES = ['days', 'projects'] as const\nconst map = { 'Route Days': 'route.days' }`],
    ['comparisons and case labels', `if (e.key === 'Escape') {}\nswitch (n.type) { case 'TemplateLiteral': break }`],
    ['a keyboard modifier name', `const altGraph = e.getModifierState('AltGraph')`],
    [
      'error class names and messages',
      `class E extends Error { constructor() { super(); this.name = 'IpcError' } }\nthrow new TypeError('Not here')`,
    ],
    ['a directive', `'use strict'`],
    ['addresses and selectors', `const PATH = '#/session/'\nconst QUERY = '(prefers-color-scheme:dark)'`],
  ])('ignores %s', (_case, source) => {
    expect(findInModule(source)).toEqual([])
  })
})

describe('literal text detection in stylesheets', () => {
  it('flags generated content with letters only', () => {
    expect(findInStylesheet('a::after { content: " (opens a dialog)"; } b::before { content: "·"; }')).toEqual([
      '(opens a dialog)',
    ])
  })
})

describe('source files', () => {
  it('finds the files to check', () => {
    expect(Object.keys(components)).toContain('/src/App.svelte')
    expect(Object.keys(modules)).toEqual(expect.arrayContaining(['/src/main.ts', '/src/lib/ipc.ts']))
    expect(Object.keys(modules)).not.toContain('/src/lib/i18n/messages.ts')
    expect(Object.keys(stylesheets)).toContain('/src/lib/theme/tokens.css')
    expect(Object.values(stylesheets).every((source) => source.length > 0)).toBe(true)
  })

  it.each(Object.entries(components))('%s has no literal UI text', (_path, source) => {
    expect(findInComponent(source)).toEqual([])
  })

  it.each(Object.entries(modules))('%s has no literal UI text', (_path, source) => {
    expect(findInModule(source)).toEqual([])
  })

  it.each(Object.entries(stylesheets))('%s has no literal UI text', (_path, source) => {
    expect(findInStylesheet(source)).toEqual([])
  })
})
