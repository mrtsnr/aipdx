import { parse } from 'svelte/compiler'
import { describe, expect, it } from 'vitest'
import {
  CODE_ATTRIBUTES,
  ERROR_CONSTRUCTORS,
  FILE_EXEMPTIONS,
  LOCALE_NAMESPACE,
  NAME_ARGUMENT_CALLS,
  NAME_LISTS,
  VALUE_CLASSES,
  VALUE_HIDDEN_INPUT_TYPES,
  type NameList,
} from './text-exemptions'

/*
 * Fails on user-facing text written anywhere but the dictionary (`src/lib/i18n/messages.ts`).
 *
 * Scanned: every file under `src/` except tests (`*.test.ts`), type declarations (`*.d.ts`) and
 * the files listed in `text-exemptions.ts`. Components (`.svelte`: markup, scripts, styles) and
 * modules (`.ts`, `.js`, `.mjs`, `.cjs`, `.mts`, `.cts`) are parsed; stylesheets are read for the
 * strings CSS draws (CSS_TEXT_PROPERTIES); data files (`.json`, `.txt`) are read as strings. Any other file type fails.
 *
 * Every string literal, template literal and text node with a letter is a suspect. It is flagged
 *  1. always, when it is shown: markup text; an output tag (`{…}`, `{@html …}`, `{@render …}`
 *     arguments); a text attribute (TEXT_ATTRIBUTES, a `data-` attribute named like text, an
 *     attribute a stylesheet shows with `attr()`, even a code attribute or a hidden value, `value`
 *     of a text input), also when bound
 *     (BOUND_TEXT); a literal action argument (`use:x={'…'}`); a value assigned to a shown DOM
 *     property (TEXT_PROPERTIES; `value` unless the object is known not to draw it: an element of
 *     another type, an object literal, a local class instance, `this`), a `dataset` entry named
 *     like text, set under such a key with `Object.assign`, `Reflect.set` or
 *     `Object.defineProperty`; an argument of a call that draws text (TEXT_CALLS, `setAttribute`
 *     of a text attribute, the text of `new Option`, the literals of a `console` call); a thrown
 *     string; a literal interpolated into a template or added to another literal. A shown value
 *     is followed through `?:`, `??`, `||`, `+`, templates, arrays, objects, member access (only
 *     the member read, when the object is an object literal or a local class instance),
 *     `String()`, runes, string methods and formatters (TEXT_METHODS), the keys and values a
 *     shown call reads from a collection (COLLECTION_READERS, STATIC_READERS: an object literal,
 *     `new Map` and `Object.fromEntries` pairs), the items array methods pass on (ITEM_METHODS,
 *     MAPPING_METHODS, `Array.from`), tagged templates, local functions (arguments and return
 *     values), instances of local classes (field values and getters) and every binding of a name
 *     in the same file (declarations, assignments, `{#each}`, `for…of` and `for…in` items and the
 *     item parameter of an array method's callback, where the `[key, value]` items of an entries
 *     call hold only their part, `{@const}`, destructuring and parameter defaults of functions and
 *     snippets, enums, whose string-named members show by name), and from a caught error to every
 *     value thrown in the file;
 *  1b. always, as the text of an error, when a shown value is an error or reads a field of one,
 *     wherever the error was thrown. An error is what the file shows to be one: a caught error
 *     (`catch`, `{:catch}`, the callback of `.catch()` or the rejection callback of `.then()`,
 *     written in place or named), the parameter of a local function called with an error, the
 *     `error`, `message` and `reason` of an error event listener's event, a name declared with an
 *     error, error event or rejected result type, `new XError()`, and every name or field
 *     (`state.error`) assigned one in the file. Logging an error to the `console` is not showing it;
 *  2. otherwise, unless `text-exemptions.ts` covers it: by one of its value classes (the
 *     string alone), or by its position (code attributes, name arguments of the listed calls,
 *     messages of built-in errors, `Intl` constructor arguments). Every rule there must keep a
 *     string of a source file or of a probe in EXEMPTION_USES out of the findings; a rule that
 *     nothing needs fails.
 *
 * Never a suspect, by the grammar: module specifiers, type annotations and literal types,
 * property keys, operands of `===`, `!==`, `==`, `!=`, `in`, `instanceof` and `case` labels,
 * directives such as 'use strict', and the key passed to `t()`/`plural()` from the dictionary
 * (imported from `i18n/messages` or taken from `createTranslator()`).
 *
 * Known gaps: text assembled at run time from values that are not literals; a single lower-case
 * word (a value of the `code-token` class) in any position this test does not model as shown,
 * such as a value imported from another file, a component prop, an argument a function shows
 * through its parameter, an action or attachment argument that is not a literal, or a property
 * set in a way not listed above; a value class that happens to fit a word (`Enter`, `Tab`).
 */

const VALUE_ATTRIBUTE_NAME = 'value'

/** Attributes whose value is shown to or read out to the user. */
const TEXT_ATTRIBUTES: ReadonlySet<string> = new Set([
  'abbr',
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
  'data',
  'innerHTML',
  'innerText',
  'label',
  'nodeValue',
  'outerHTML',
  'outerText',
  'placeholder',
  'textContent',
  'title',
  'value',
])

/** Bindings whose value is shown: `bind:value` counts only on a text input or a text area. */
const BOUND_TEXT: ReadonlySet<string> = new Set(['innerHTML', 'innerText', 'textContent', VALUE_ATTRIBUTE_NAME])

/** Calls that set a property: the property name, then the value or a property descriptor. */
const PROPERTY_SETTERS: ReadonlyMap<string, 'value' | 'descriptor'> = new Map([
  ['Object.defineProperty', 'descriptor'],
  ['Reflect.set', 'value'],
])

/** Keys of a property descriptor that give the value. */
const DESCRIPTOR_VALUE_KEYS: ReadonlySet<string> = new Set(['get', 'value'])

/** Last words of `data-` attributes and `dataset` entries that hold text for a tooltip or label. */
const TEXT_DATA_WORDS: ReadonlySet<string> = new Set([
  'caption',
  'description',
  'hint',
  'label',
  'message',
  'placeholder',
  'text',
  'title',
  'tooltip',
])

/** Calls that draw their string arguments, from the given argument on. */
const TEXT_CALLS: ReadonlyMap<string, number> = new Map([
  ['after', 0],
  ['alert', 0],
  ['append', 0],
  ['before', 0],
  ['confirm', 0],
  ['createTextNode', 0],
  ['insertAdjacentHTML', 1],
  ['insertAdjacentText', 1],
  ['prepend', 0],
  ['prompt', 0],
  ['replaceChildren', 0],
  ['replaceWith', 0],
  ['write', 0],
  ['writeln', 0],
])

/** Calls that set an attribute, by the position of the attribute name. */
const SET_ATTRIBUTE_CALLS: ReadonlyMap<string, number> = new Map([
  ['setAttribute', 0],
  ['setAttributeNS', 1],
])

/** Methods whose result is text made of the receiver and the arguments. */
const TEXT_METHODS: ReadonlySet<string> = new Set([
  'at',
  'concat',
  'format',
  'join',
  'normalize',
  'padEnd',
  'padStart',
  'repeat',
  'replace',
  'replaceAll',
  'slice',
  'substring',
  'toLocaleLowerCase',
  'toLocaleUpperCase',
  'toLowerCase',
  'toString',
  'toUpperCase',
  'trim',
  'trimEnd',
  'trimStart',
])

/** What a call reads from a collection: its keys, its values or both. */
type CollectionPart = 'keys' | 'values' | 'entries'

/** Static calls whose result shows what they read from their first argument. */
const STATIC_READERS: ReadonlyMap<string, CollectionPart> = new Map([
  ['JSON.stringify', 'entries'],
  ['Object.entries', 'entries'],
  ['Object.getOwnPropertyNames', 'keys'],
  ['Object.keys', 'keys'],
  ['Object.values', 'values'],
  ['Reflect.ownKeys', 'keys'],
])

/** Methods that read from a map, set or array they are called on. */
const COLLECTION_READERS: ReadonlyMap<string, CollectionPart> = new Map([
  ['entries', 'entries'],
  ['get', 'values'],
  ['keys', 'keys'],
  ['values', 'values'],
])

/** Array methods whose result holds items of the array they are called on. */
const ITEM_METHODS: ReadonlySet<string> = new Set([
  'filter',
  'find',
  'findLast',
  'flat',
  'reverse',
  'sort',
  'toReversed',
  'toSorted',
])

/** Array methods whose result is what their callback returns. */
const MAPPING_METHODS: ReadonlySet<string> = new Set(['flatMap', 'map'])

/** Array methods whose callback gets each item as its first parameter. */
const ITEM_CALLBACK_METHODS: ReadonlySet<string> = new Set([
  'every',
  'filter',
  'find',
  'findIndex',
  'findLast',
  'findLastIndex',
  'flatMap',
  'forEach',
  'map',
  'some',
])

/** Makes an array of the items of its first argument, or of what its callback returns for each. */
const ARRAY_FROM = 'Array.from'

/** Constructors and calls that build a collection from `[key, value]` pairs. */
const PAIR_SOURCES: ReadonlySet<string> = new Set(['Map', 'Object.fromEntries'])

/** Properties that read a count, never the text of their object. */
const COUNT_PROPERTIES: ReadonlySet<string> = new Set(['length', 'size'])

/** Calls and runes whose value is their argument. */
const PASS_THROUGH_CALLS: ReadonlySet<string> = new Set(['$derived', '$state', 'String'])

const DICTIONARY_FUNCTIONS: ReadonlySet<string> = new Set(['t', 'plural'])
const TRANSLATOR_FACTORY = 'createTranslator'
const DICTIONARY_MODULE = /(?:^|\/)i18n\/messages$/u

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

const FUNCTION_NODES: ReadonlySet<string> = new Set([
  'ArrowFunctionExpression',
  'FunctionDeclaration',
  'FunctionExpression',
])

const CODE_ATTRIBUTE_NAMES: ReadonlySet<string> = new Set(CODE_ATTRIBUTES.names)
const VALUE_HIDDEN_TYPES: ReadonlySet<string> = new Set(VALUE_HIDDEN_INPUT_TYPES.names)
const NAME_ARGUMENT_CALL_NAMES: ReadonlySet<string> = new Set(NAME_ARGUMENT_CALLS.names)
const ERROR_CONSTRUCTOR_NAMES: ReadonlySet<string> = new Set(ERROR_CONSTRUCTORS.names)
const LOCALE_NAMESPACES: ReadonlySet<string> = new Set(LOCALE_NAMESPACE.names)
const EXEMPT_FILES: ReadonlySet<string> = new Set(FILE_EXEMPTIONS.map(({ path }) => path))

const TYPE_NODE_PREFIX = 'TS'
const REGULAR_ELEMENT = 'RegularElement'
const TEXT_VALUE_ELEMENTS: ReadonlySet<string> = new Set(['input', 'textarea'])
/** Input types whose value the engine keeps to a number, date or colour format and draws as a control. */
const FORMATTED_INPUT_TYPES: ReadonlySet<string> = new Set([
  'color',
  'date',
  'datetime-local',
  'month',
  'number',
  'range',
  'time',
  'week',
])
/** DOM types whose `value` may be drawn as text; any other element type does not draw it. */
const VALUE_TEXT_TYPES: ReadonlySet<string> = new Set([
  'Element',
  'HTMLElement',
  'HTMLInputElement',
  'HTMLOutputElement',
  'HTMLTextAreaElement',
])
const ELEMENT_TYPE = /^(?:HTML|SVG)\w*Element$|^Element$/u
const THIS_BINDING = 'this'
const TYPE_ATTRIBUTE = 'type'
const DATA_ATTRIBUTE_PREFIX = 'data-'
const DATASET_PROPERTY = 'dataset'
const CONSOLE_OBJECT = 'console'
const OBJECT_GLOBAL = 'Object'
const ASSIGN_METHOD = 'assign'
const OPTION_CONSTRUCTOR = 'Option'
const CLASS_NODES: ReadonlySet<string> = new Set(['ClassDeclaration', 'ClassExpression'])
const GETTER_KIND = 'get'
const RUNE_PREFIX = '$'
/** CSS properties and `@counter-style` descriptors whose strings are drawn; `attr()` in them shows an attribute. */
const CSS_TEXT_PROPERTIES: ReadonlySet<string> = new Set([
  'additive-symbols',
  'content',
  'list-style',
  'list-style-type',
  'negative',
  'pad',
  'prefix',
  'quotes',
  'suffix',
  'symbols',
  'text-overflow',
])
/** Reported, once per file, for an error whose own text is shown. */
const ERROR_TEXT = '<text of an error>'
/** Promise methods that pass a rejection to a callback, by the position of that callback. */
const REJECTION_CALLBACKS: ReadonlyMap<string, number> = new Map([
  ['catch', 0],
  ['then', 1],
])
/** Events whose listener gets an event that carries an error. */
const ERROR_EVENTS: ReadonlySet<string> = new Set(['error', 'rejectionhandled', 'unhandledrejection'])
const LISTENER_METHOD = 'addEventListener'
/** Fields of an error event or a rejected result that hold the error or its text. */
const ERROR_CARRIER_FIELDS: ReadonlySet<string> = new Set(['error', 'message', 'reason'])
/** Declared types of a value that carries an error on those fields. */
const ERROR_CARRIER_TYPES: ReadonlySet<string> = new Set(['ErrorEvent', 'PromiseRejectedResult', 'PromiseRejectionEvent'])
/** Names of error classes: a value made with `new` or declared with such a type is an error. */
const ERROR_CLASS_NAME = /(?:Error|Exception)$/u
/** A call that reads the property its second argument names from its first. */
const PROPERTY_READER = 'Reflect.get'
/** Methods that call their receiver with the arguments they are given. */
const INVOKE_METHODS: ReadonlySet<string> = new Set(['apply', 'call'])
const THIS_PATH = 'this'
const TEMPLATE_PLACEHOLDER = '${…}'
const SCRIPT_END = '</script'
const REPLACEMENT_CHARACTER = '\uFFFD'
const HEX_RADIX = 16
const MAX_CODE_POINT = 0x10ffff

const LETTER = /\p{L}/u
const WORD_BOUNDARY = /-|(?<=\p{Ll})(?=\p{Lu})/u
const CSS_STRING = /(["'])((?:\\.|(?!\1)[^\\])*)\1/gu
const CSS_HEX_ESCAPE = /\\([0-9a-f]{1,6})\s?/giu
const CSS_CHARACTER_ESCAPE = /\\(.)/gu
const CSS_ATTR = /attr\(\s*([\w-]+)/gu

interface Node {
  readonly type?: unknown
  readonly [key: string]: unknown
}

type TextTest = (text: string) => boolean
type Visitor = (node: Node, finder: Finder) => void

/** Where a name in a file gets its value from. */
type Binding =
  | { readonly kind: 'value'; readonly node: unknown }
  | { readonly kind: 'entry'; readonly node: unknown; readonly part: 'keys' | 'values' }
  | { readonly kind: ErrorKind }
  | { readonly kind: 'dictionary' }

/** A name that holds an error (`thrown`), or an event or result whose fields hold one. */
type ErrorKind = 'thrown' | 'error-carrier'

/** What the scan knows about one file before it looks for text. */
interface FileFacts {
  readonly bindings: Map<string, Binding[]>
  readonly thrown: unknown[]
  readonly translators: Set<string>
  readonly shownAttributes: Set<string>
  /** Member paths (`state.error`, `this.failure`) that are assigned an error. */
  readonly errorPaths: Set<string>
  /** For a name bound to an element (`bind:this`, a declared DOM type): whether that element draws its `value`. */
  readonly elementValues: Map<string, boolean[]>
}

const isNode = (value: unknown): value is Node => typeof value === 'object' && value !== null
const isType = (value: unknown, type: string): value is Node => isNode(value) && value.type === type
const hasLetter: TextTest = (text) => LETTER.test(text)
const isTextInCode: TextTest = (text) => hasLetter(text) && !VALUE_CLASSES.some((rule) => rule.matches(text))
/** The name of one entry of an exemption list, as the usage check counts it. */
const ruleId = (list: NameList, name: string): string => `${list.id}:${name}`
const isStringLiteral = (value: unknown): value is Node => isType(value, 'Literal') && typeof value.value === 'string'
const isFixedString = (value: unknown): boolean =>
  isStringLiteral(value) || (isType(value, 'TemplateLiteral') && (value.expressions as unknown[]).length === 0)
const lastWord = (name: string): string => name.split(WORD_BOUNDARY).at(-1)?.toLowerCase() ?? ''

/** Walks a Svelte or ESTree AST and collects the user-facing text it finds. */
class Finder {
  readonly found: string[] = []
  /** Exemption rules that kept a string of this file out of `found`. */
  readonly used = new Set<string>()
  readonly #flagged = new WeakSet<object>()
  readonly #visitedAsCode = new WeakSet<object>()
  readonly #visitedAsShown = new WeakSet<object>()
  readonly #visitedAsLogged = new WeakSet<object>()
  #errorTextShown = false
  #logging = false

  constructor(readonly facts: FileFacts) {}

  /** Visits any node: markup, script or style. */
  code(value: unknown): void {
    if (Array.isArray(value)) return value.forEach((item) => this.code(item))
    if (!isNode(value) || this.#visitedAsCode.has(value)) return
    this.#visitedAsCode.add(value)
    const type = typeof value.type === 'string' ? value.type : ''
    const visit = CODE_VISITORS.get(type)
    if (visit !== undefined) return visit(value, this)
    if (EXPRESSION_WRAPPERS.has(type)) return this.code(value.expression)
    if (typeof value.name === 'string' && Array.isArray(value.attributes)) return visitElement(value, this)
    if (type.startsWith(TYPE_NODE_PREFIX)) return
    this.children(value)
  }

  /** Visits an expression whose value is shown to the user. */
  shown(value: unknown): void {
    if (Array.isArray(value)) return value.forEach((item) => this.shown(item))
    const visited = this.#logging ? this.#visitedAsLogged : this.#visitedAsShown
    if (!isNode(value) || visited.has(value)) return
    visited.add(value)
    const type = typeof value.type === 'string' ? value.type : ''
    const visit = SHOWN_VISITORS.get(type)
    if (visit !== undefined) return visit(value, this)
    if (EXPRESSION_WRAPPERS.has(type)) return this.shown(value.expression)
    if (FUNCTION_NODES.has(type)) return shownFunction(value, this)
    this.code(value)
  }

  /** Visits what a call writes to the console: its literals are text, but an error there is not shown to the user. */
  logged(value: unknown): void {
    const logging = this.#logging
    this.#logging = true
    this.shown(value)
    this.#logging = logging
  }

  /**
   * Visits a value whose literal parts are exempt by position; nested code is still visited.
   * `rule` names the exemption rule that grants the position, when it is not the grammar.
   */
  exempt(value: unknown, rule?: string): void {
    if (Array.isArray(value)) return value.forEach((item) => this.exempt(item, rule))
    if (isStringLiteral(value)) return this.use(rule, value.value)
    if (isType(value, 'TemplateLiteral')) {
      this.use(rule, templateText(value))
      return this.code(value.expressions)
    }
    if (isType(value, 'ArrayExpression')) return (value.elements as unknown[]).forEach((item) => this.exempt(item, rule))
    if (!isType(value, 'ObjectExpression')) return this.code(value)
    for (const property of value.properties as unknown[]) {
      if (!isType(property, 'Property')) this.code(property)
      else if (property.computed === true) this.code([property.key, property.value])
      else this.exempt(property.value, rule)
    }
  }

  /** Counts `rule` as used when the string it exempts would be flagged as code. */
  use(rule: string | undefined, text: unknown): void {
    if (rule !== undefined && typeof text === 'string' && isTextInCode(text)) this.used.add(rule)
  }

  /** Everything a name in this file can hold, followed as shown text. */
  resolve(name: string): void {
    for (const binding of this.facts.bindings.get(name) ?? []) {
      if (binding.kind === 'value') this.shown(binding.node)
      else if (binding.kind === 'thrown') this.shown(this.facts.thrown)
      else if (binding.kind === 'entry') shownEntries(binding.node, binding.part, this)
    }
  }

  /** True when `value` is an error, or a field that holds one, as far as this file shows. */
  isError(value: unknown): boolean {
    return isErrorValue(value, this.facts)
  }

  isDictionary(callee: unknown): boolean {
    if (!isType(callee, 'Identifier')) return false
    const bindings = this.facts.bindings.get(String(callee.name)) ?? []
    return bindings.length > 0 && bindings.every((binding) => binding.kind === 'dictionary')
  }

  children(node: Node): void {
    Object.entries(node).forEach(([key, child]) => key !== 'metadata' && this.code(child))
  }

  /** Flags a string in code unless a value class covers it; that class then counts as used. */
  flagCode(node: object | undefined, text: unknown): void {
    if (typeof text !== 'string' || !hasLetter(text)) return
    const rule = VALUE_CLASSES.find((candidate) => candidate.matches(text))
    if (rule === undefined) this.flag(node, text, hasLetter)
    else this.used.add(rule.id)
  }

  flag(node: object | undefined, text: unknown, test: TextTest): void {
    if (typeof text !== 'string' || !test(text) || (node !== undefined && this.#flagged.has(node))) return
    if (node !== undefined) this.#flagged.add(node)
    this.found.push(text.trim())
  }

  flagErrorText(): void {
    if (this.#errorTextShown || this.#logging) return
    this.#errorTextShown = true
    this.found.push(ERROR_TEXT)
  }
}

const CODE_VISITORS: ReadonlyMap<string, Visitor> = new Map<string, Visitor>([
  ['Text', (node, f) => f.flag(node, node.data, hasLetter)],
  ['Comment', () => {}],
  ['ExpressionTag', (node, f) => f.shown(node.expression)],
  ['HtmlTag', (node, f) => f.shown(node.expression)],
  ['RenderTag', visitRender],
  ['Attribute', (node, f) => visitAttribute(node, undefined, f)],
  ['SpreadAttribute', (node, f) => assignedObject(node.expression, TEXT_ATTRIBUTES, f)],
  ['StyleDirective', () => {}],
  ['UseDirective', (node, f) => (isFixedString(node.expression) ? f.shown(node.expression) : f.code(node.expression))],
  ['Declaration', visitDeclaration],
  ['Literal', (node, f) => f.flagCode(node, node.value)],
  ['TemplateLiteral', visitTemplate],
  ['ImportDeclaration', () => {}],
  ['ExportAllDeclaration', () => {}],
  ['ImportExpression', (node, f) => f.exempt(node.source)],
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
  ['ThrowStatement', (node, f) => (isFixedString(node.argument) ? f.shown(node.argument) : f.code(node.argument))],
  ['TSEnumDeclaration', (node, f) => f.code(node.members)],
  ['TSEnumMember', (node, f) => f.code(node.initializer)],
  ['TSModuleDeclaration', (node, f) => f.code(node.body)],
  ['TSModuleBlock', (node, f) => f.code(node.body)],
  ['TSParameterProperty', (node, f) => f.code(node.parameter)],
  ['TSExportAssignment', (node, f) => f.code(node.expression)],
])

const SHOWN_VISITORS: ReadonlyMap<string, Visitor> = new Map<string, Visitor>([
  ['Literal', (node, f) => f.flag(node, node.value, hasLetter)],
  [
    'TemplateLiteral',
    (node, f) => {
      f.flag(node, templateText(node), hasLetter)
      f.shown(node.expressions)
    },
  ],
  [
    'TaggedTemplateExpression',
    (node, f) => {
      f.code(node.tag)
      f.shown(node.quasi)
    },
  ],
  [
    'ConditionalExpression',
    (node, f) => {
      f.code(node.test)
      f.shown([node.consequent, node.alternate])
    },
  ],
  ['LogicalExpression', (node, f) => f.shown([node.left, node.right])],
  ['BinaryExpression', (node, f) => (node.operator === '+' ? f.shown([node.left, node.right]) : f.code(node))],
  [
    'Identifier',
    (node, f) => {
      if (f.isError(node)) f.flagErrorText()
      f.resolve(String(node.name))
    },
  ],
  [
    'MemberExpression',
    (node, f) => {
      if (COUNT_PROPERTIES.has(propertyName(node))) return f.code(node)
      // A field of an error is reported when its object is shown below: an error is never a literal.
      if (f.isError(node)) f.flagErrorText()
      if (node.computed === true) f.code(node.property)
      if (!shownMember(node.object, propertyName(node), f)) f.shown(node.object)
    },
  ],
  ['ArrayExpression', (node, f) => f.shown(node.elements)],
  ['SpreadElement', (node, f) => f.shown(node.argument)],
  ['ObjectExpression', (node, f) => (node.properties as unknown[]).forEach((property) => shownProperty(property, f))],
  ['CallExpression', visitShownCall],
  [
    'NewExpression',
    (node, f) => {
      if (isLocaleConstructor(node.callee)) return visitNew(node, f)
      shownInstance(node.callee, f)
      f.shown(node.arguments)
    },
  ],
  ['AwaitExpression', (node, f) => f.shown(node.argument)],
  ['SequenceExpression', (node, f) => f.shown((node.expressions as unknown[]).at(-1))],
  ['AssignmentExpression', (node, f) => f.shown(node.right)],
  [
    'TSEnumDeclaration',
    // A numeric member is shown by its name through the reverse mapping (`Range[7]`).
    (node, f) =>
      (node.members as Node[]).forEach((member) => {
        if (isStringLiteral(member.id)) f.flag(member.id, member.id.value, hasLetter)
        f.shown(member.initializer)
      }),
  ],
])

function visitElement(node: Node, f: Finder): void {
  for (const attribute of node.attributes as unknown[]) {
    if (isType(attribute, 'Attribute')) visitAttribute(attribute, node, f)
    else if (isType(attribute, 'BindDirective')) visitBind(attribute, node, f)
    else f.code(attribute)
  }
  Object.entries(node).forEach(([key, child]) => key !== 'attributes' && key !== 'metadata' && f.code(child))
}

function visitAttribute(node: Node, element: Node | undefined, f: Finder): void {
  const name = String(node.name).toLowerCase()
  const isValue = name === VALUE_ATTRIBUTE_NAME && element?.type === REGULAR_ELEMENT
  const isShownValue = isValue && isTextValue(element)
  // A stylesheet that shows the attribute with `attr()` overrides the exemptions below.
  const isShownByStyle = f.facts.shownAttributes.has(name)
  if (CODE_ATTRIBUTE_NAMES.has(name) && !isShownByStyle) return useAttribute(node, ruleId(CODE_ATTRIBUTES, name), f)
  if (isValue && !isShownValue && !isShownByStyle) return useAttribute(node, hiddenValueRule(element), f)
  const isText =
    TEXT_ATTRIBUTES.has(name) ||
    isShownByStyle ||
    (name.startsWith(DATA_ATTRIBUTE_PREFIX) && TEXT_DATA_WORDS.has(lastWord(name))) ||
    isShownValue
  const parts: unknown[] = Array.isArray(node.value) ? node.value : [node.value]
  for (const part of parts) {
    if (!isNode(part)) continue
    if (part.type === 'Text' && isText) f.flag(part, part.data, hasLetter)
    else if (part.type === 'Text') f.flagCode(part, part.data)
    else if (isText) f.shown(part.expression)
    else f.code(part.expression)
  }
}

function visitBind(node: Node, element: Node, f: Finder): void {
  const name = String(node.name)
  const isValue = name === VALUE_ATTRIBUTE_NAME
  const shown = BOUND_TEXT.has(name) && (!isValue || (element.type === REGULAR_ELEMENT && isTextValue(element)))
  if (shown) f.shown(node.expression)
  else f.code(node.expression)
}

// An attribute exempt by its position is not visited; the strings it holds count its rule as used.
function useAttribute(node: Node, rule: string | undefined, f: Finder): void {
  walk(node.value, (part) => {
    if (part.type === 'Text') f.use(rule, part.data)
    else if (isStringLiteral(part)) f.use(rule, part.value)
  })
}

// `value` is drawn only by text inputs and text areas; elsewhere it is a form value.
function isTextValue(element: Node): boolean {
  return (
    TEXT_VALUE_ELEMENTS.has(String(element.name)) &&
    hiddenValueRule(element) === undefined &&
    !FORMATTED_INPUT_TYPES.has(inputType(element))
  )
}

/** The rule that hides the value of an input of a listed type. */
function hiddenValueRule(element: Node): string | undefined {
  const name = inputType(element)
  return VALUE_HIDDEN_TYPES.has(name) ? ruleId(VALUE_HIDDEN_INPUT_TYPES, name) : undefined
}

/** The `type` an element is written with, when it is plain text. */
function inputType(element: Node): string {
  const type = (element.attributes as unknown[]).find(
    (attribute) => isType(attribute, 'Attribute') && String(attribute.name).toLowerCase() === TYPE_ATTRIBUTE,
  )
  const parts = isNode(type) && Array.isArray(type.value) ? (type.value as Node[]) : []
  return parts.length === 1 && parts[0].type === 'Text' ? String(parts[0].data).toLowerCase() : ''
}

/**
 * Whether setting `value` on this object may draw text. Not on `this`, on a name bound only to an
 * element that does not draw its value, or on an object literal or a local class instance; an
 * object of unknown type may be a text input, so it counts as one.
 */
function mayDrawValue(object: unknown, f: Finder): boolean {
  if (isType(object, 'ThisExpression')) return false
  if (!isType(object, 'Identifier')) return true
  const drawn = f.facts.elementValues.get(String(object.name))
  if (drawn !== undefined) return drawn.some(Boolean)
  const sources = memberSources(object, f)
  return sources === undefined || sources.length === 0
}

function visitRender(node: Node, f: Finder): void {
  const call = isType(node.expression, 'ChainExpression') ? node.expression.expression : node.expression
  if (!isType(call, 'CallExpression')) return f.code(call)
  f.code(call.callee)
  f.shown(call.arguments)
}

function visitDeclaration(node: Node, f: Finder): void {
  if (!CSS_TEXT_PROPERTIES.has(String(node.property)) || typeof node.value !== 'string') return
  for (const [, , text] of node.value.matchAll(CSS_STRING)) f.flag(undefined, decodeCssEscapes(text), hasLetter)
}

function visitTemplate(node: Node, f: Finder): void {
  f.flagCode(node, templateText(node))
  // A literal written into a template is there only to become part of the text.
  for (const expression of node.expressions as unknown[]) {
    if (isFixedString(expression)) f.shown(expression)
    else f.code(expression)
  }
}

function visitCase(node: Node, f: Finder): void {
  f.exempt(node.test)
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
  if (node.computed === true) f.exempt(node.property)
}

function visitBinary(node: Node, f: Finder): void {
  const operator = String(node.operator)
  if (COMPARISON_OPERATORS.has(operator)) return f.exempt([node.left, node.right])
  // Two literals added together only ever make text.
  if (operator === '+' && literalSum(node)) return f.shown(node)
  f.children(node)
}

function visitCall(node: Node, f: Finder): void {
  const { callee } = node
  const args = node.arguments as unknown[]
  const name = calleeName(callee)
  f.code(callee)
  if (f.isDictionary(callee)) {
    f.exempt(args[0])
    return f.shown(args.slice(1))
  }
  if (isMethodOf(callee, CONSOLE_OBJECT)) return f.logged(args)
  const textFrom = TEXT_CALLS.get(name)
  if (textFrom !== undefined) {
    args.slice(0, textFrom).forEach((arg) => f.exempt(arg))
    return f.shown(args.slice(textFrom))
  }
  const attributeAt = SET_ATTRIBUTE_CALLS.get(name)
  if (attributeAt !== undefined) return visitSetAttribute(args, attributeAt, f)
  const setter = PROPERTY_SETTERS.get(qualifiedName(callee))
  if (setter !== undefined) return visitPropertySetter(args, setter, f)
  if (isMethodOf(callee, OBJECT_GLOBAL) && name === ASSIGN_METHOD) {
    f.code(args[0])
    return args.slice(1).forEach((source) => assignedObject(source, TEXT_PROPERTIES, f))
  }
  if (NAME_ARGUMENT_CALL_NAMES.has(name)) return f.exempt(args, ruleId(NAME_ARGUMENT_CALLS, name))
  const rule = exemptConstructorRule(callee)
  if (rule !== undefined) return f.exempt(args, rule)
  f.code(args)
}

function visitSetAttribute(args: readonly unknown[], attributeAt: number, f: Finder): void {
  const attribute = args[attributeAt]
  args.slice(0, attributeAt + 1).forEach((arg) => f.exempt(arg))
  const isText = isStringLiteral(attribute) && TEXT_ATTRIBUTES.has(String(attribute.value).toLowerCase())
  if (isText) f.shown(args[attributeAt + 1])
  else f.code(args[attributeAt + 1])
  f.code(args.slice(attributeAt + 2))
}

// `Reflect.set(el, 'textContent', v)` and `Object.defineProperty(el, 'textContent', { value: v })`.
function visitPropertySetter(args: readonly unknown[], setter: 'value' | 'descriptor', f: Finder): void {
  const [target, key, value, ...rest] = args
  f.code(target)
  f.exempt(key)
  f.code(rest)
  if (!isStringLiteral(key) || !TEXT_PROPERTIES.has(String(key.value))) return f.code(value)
  if (setter === 'value') return f.shown(value)
  assignedObject(value, DESCRIPTOR_VALUE_KEYS, f)
}

function visitNew(node: Node, f: Finder): void {
  f.code(node.callee)
  const args = node.arguments as unknown[]
  const rule = exemptConstructorRule(node.callee)
  if (rule !== undefined) return f.exempt(args, rule)
  if (!isType(node.callee, 'Identifier') || node.callee.name !== OPTION_CONSTRUCTOR) return f.code(args)
  f.shown(args[0])
  f.code(args.slice(1))
}

function visitAssignment(node: Node, f: Finder): void {
  f.code(node.left)
  const target = node.left
  const property = isType(target, 'MemberExpression') ? propertyName(target) : ''
  const shown =
    isType(target, 'MemberExpression') &&
    ((TEXT_PROPERTIES.has(property) && (property !== VALUE_ATTRIBUTE_NAME || mayDrawValue(target.object, f))) ||
      (isType(target.object, 'MemberExpression') &&
        propertyName(target.object) === DATASET_PROPERTY &&
        TEXT_DATA_WORDS.has(lastWord(property))))
  if (shown) f.shown(node.right)
  else f.code(node.right)
}

function visitShownCall(node: Node, f: Finder): void {
  const { callee } = node
  const args = node.arguments as unknown[]
  if (f.isDictionary(callee)) {
    f.exempt(args[0])
    return f.shown(args.slice(1))
  }
  if (isPassThrough(callee)) return f.shown(args)
  if (qualifiedName(callee) === PROPERTY_READER) {
    f.shown(args[0])
    return f.exempt(args.slice(1))
  }
  if (isType(callee, 'MemberExpression') && INVOKE_METHODS.has(propertyName(callee))) {
    f.shown(callee.object)
    return f.shown(args)
  }
  if (qualifiedName(callee) === ARRAY_FROM) return shownArrayFrom(args, f)
  if (readsCollection(node, f)) return
  if (isType(callee, 'Identifier') && f.facts.bindings.has(String(callee.name))) {
    const name = String(callee.name)
    f.resolve(name)
    const passed = returnedParameters(f.facts.bindings.get(name) ?? [])
    return args.forEach((arg, index) => (passed.has(index) ? f.shown(arg) : f.code(arg)))
  }
  if (isType(callee, 'MemberExpression') && ITEM_METHODS.has(propertyName(callee))) {
    f.shown(callee.object)
    return f.code(args)
  }
  if (isType(callee, 'MemberExpression') && MAPPING_METHODS.has(propertyName(callee))) {
    f.code(callee.object)
    f.shown(args[0])
    return f.code(args.slice(1))
  }
  if (isType(callee, 'MemberExpression') && TEXT_METHODS.has(propertyName(callee))) {
    f.shown(callee.object)
    return f.shown(args)
  }
  visitCall(node, f)
}

function shownArrayFrom(args: readonly unknown[], f: Finder): void {
  const [items, mapper, ...rest] = args
  f.code(rest)
  if (mapper === undefined) return f.shown(items)
  f.code(items)
  f.shown(mapper)
}

/** A shown call that reads from a collection shows the keys, the values or both of it. */
function readsCollection(node: Node, f: Finder): boolean {
  const { callee } = node
  const args = node.arguments as unknown[]
  if (!isType(callee, 'MemberExpression')) return false
  const staticPart = STATIC_READERS.get(qualifiedName(callee))
  if (staticPart !== undefined) {
    shownEntries(args[0], staticPart, f)
    f.code(args.slice(1))
    return true
  }
  const part = COLLECTION_READERS.get(propertyName(callee))
  if (part === undefined) return false
  shownEntries(callee.object, part, f)
  f.code(args)
  return true
}

/** Shows the part of a collection that is read, following names, object literals and pairs. */
function shownEntries(value: unknown, part: CollectionPart, f: Finder): void {
  if (isNode(value) && EXPRESSION_WRAPPERS.has(String(value.type))) return shownEntries(value.expression, part, f)
  if (f.isError(value)) f.flagErrorText()
  if (isType(value, 'Identifier')) {
    const bindings = f.facts.bindings.get(String(value.name)) ?? []
    return bindings.forEach((binding) => binding.kind === 'value' && shownEntries(binding.node, part, f))
  }
  if (isType(value, 'ObjectExpression')) return shownObjectEntries(value, part, f)
  if (isType(value, 'CallExpression') && isPassThrough(value.callee)) {
    return (value.arguments as unknown[]).forEach((arg) => shownEntries(arg, part, f))
  }
  const isPairs = (isType(value, 'NewExpression') || isType(value, 'CallExpression')) && PAIR_SOURCES.has(qualifiedName(value.callee))
  if (!isPairs) return f.shown(value)
  f.code(value.callee)
  const [pairs, ...rest] = value.arguments as unknown[]
  f.code(rest)
  if (!isType(pairs, 'ArrayExpression')) return f.shown(pairs)
  for (const pair of pairs.elements as unknown[]) {
    if (!isType(pair, 'ArrayExpression')) {
      f.shown(pair)
      continue
    }
    const [key, item] = pair.elements as unknown[]
    if (part === 'values') f.code(key)
    else f.shown(key)
    if (part === 'keys') f.code(item)
    else f.shown(item)
  }
}

function shownObjectEntries(object: Node, part: CollectionPart, f: Finder): void {
  for (const property of object.properties as unknown[]) {
    if (isType(property, 'SpreadElement')) {
      shownEntries(property.argument, part, f)
      continue
    }
    if (!isType(property, 'Property')) {
      f.code(property)
      continue
    }
    if (property.computed === true) f.code(property.key)
    else if (part !== 'values') f.flag(property.key as Node, keyName(property), hasLetter)
    if (part === 'keys') f.code(property.value)
    else f.shown(property.value)
  }
}

/**
 * An instance of a local class is shown: so are its field values and what its getters return. When
 * one member is read by name, only that member, if the class declares it.
 */
function shownInstance(callee: unknown, f: Finder, name?: string): void {
  for (const members of localClassMembers(callee, f)) {
    const values = members.filter(
      (member) =>
        member.static !== true &&
        (member.type === 'PropertyDefinition' || (member.type === 'MethodDefinition' && member.kind === GETTER_KIND)),
    )
    const named = values.filter((member) => keyName(member) === name)
    for (const member of named.length > 0 ? named : values) f.shown(member.value)
  }
}

/** The members of each local class a name is bound to. */
function localClassMembers(callee: unknown, f: Finder): Node[][] {
  if (!isType(callee, 'Identifier')) return []
  return (f.facts.bindings.get(String(callee.name)) ?? []).flatMap((binding) => {
    const node = binding.kind === 'value' ? binding.node : undefined
    return isNode(node) && CLASS_NODES.has(String(node.type)) ? [(node.body as Node).body as Node[]] : []
  })
}

/** Shows only the member `name` of an object literal or local class instance; false when the object is neither. */
function shownMember(object: unknown, name: string, f: Finder): boolean {
  const sources = name === '' ? undefined : memberSources(object, f)
  if (sources === undefined) return false
  for (const source of sources) {
    if (source.type === 'NewExpression') {
      shownInstance(source.callee, f, name)
      f.shown(source.arguments)
    } else {
      shownObjectMember(source, name, f)
    }
  }
  return true
}

function shownObjectMember(object: Node, name: string, f: Finder): void {
  for (const property of object.properties as unknown[]) {
    if (isType(property, 'SpreadElement')) {
      if (!shownMember(property.argument, name, f)) f.shown(property.argument)
    } else if (isType(property, 'Property') && property.computed === true) {
      f.code(property.key)
      f.shown(property.value)
    } else if (isType(property, 'Property') && keyName(property) === name) {
      f.shown(property.value)
    }
  }
}

/**
 * The object literals and local class instances a value can be, through names and runes; undefined
 * when any of them is something else.
 */
function memberSources(value: unknown, f: Finder, seen = new Set<string>()): Node[] | undefined {
  if (isNode(value) && EXPRESSION_WRAPPERS.has(String(value.type))) return memberSources(value.expression, f, seen)
  if (isType(value, 'ObjectExpression')) return [value]
  if (isType(value, 'NewExpression')) return localClassMembers(value.callee, f).length > 0 ? [value] : undefined
  if (isType(value, 'CallExpression') && isPassThrough(value.callee)) {
    const args = value.arguments as unknown[]
    return args.length === 1 ? memberSources(args[0], f, seen) : undefined
  }
  if (!isType(value, 'Identifier')) return undefined
  const name = String(value.name)
  if (seen.has(name)) return []
  seen.add(name)
  const bindings = f.facts.bindings.get(name) ?? []
  if (bindings.length === 0) return undefined
  const sources: Node[] = []
  for (const binding of bindings) {
    if (binding.kind !== 'value') return undefined
    const found = binding.node === null ? [] : memberSources(binding.node, f, seen)
    if (found === undefined) return undefined
    sources.push(...found)
  }
  return sources
}

// A function whose call is shown: each value it returns is shown.
function shownFunction(node: Node, f: Finder): void {
  if (!isType(node.body, 'BlockStatement')) f.shown(node.body)
  else returnedValues(node.body).forEach((value) => f.shown(value))
  f.code(node)
}

/** Positions of the parameters a local function may return as they are, so its arguments show. */
function returnedParameters(bindings: readonly Binding[]): Set<number> {
  const positions = new Set<number>()
  for (const binding of bindings) {
    const fn = binding.kind === 'value' ? binding.node : undefined
    if (!isNode(fn) || !FUNCTION_NODES.has(String(fn.type))) continue
    const params = (fn.params as unknown[]).map((param) => (isType(param, 'Identifier') ? String(param.name) : ''))
    const returned = isType(fn.body, 'BlockStatement') ? returnedValues(fn.body) : [fn.body]
    for (const name of returned.flatMap(returnedNames)) if (params.includes(name)) positions.add(params.indexOf(name))
  }
  return positions
}

/** Names a returned expression can evaluate to as they are, through `?:`, `??`, `||` and wrappers. */
function returnedNames(value: unknown): string[] {
  if (isType(value, 'Identifier')) return [String(value.name)]
  if (isType(value, 'ConditionalExpression')) return [value.consequent, value.alternate].flatMap(returnedNames)
  if (isType(value, 'LogicalExpression')) return [value.left, value.right].flatMap(returnedNames)
  if (isNode(value) && EXPRESSION_WRAPPERS.has(String(value.type))) return returnedNames(value.expression)
  return []
}

function shownProperty(property: unknown, f: Finder): void {
  if (!isType(property, 'Property')) return f.shown(property)
  if (property.computed === true) f.code(property.key)
  f.shown(property.value)
}

/** An object whose properties are copied onto an element: values under a text key are shown. */
function assignedObject(value: unknown, textKeys: ReadonlySet<string>, f: Finder): void {
  if (!isType(value, 'ObjectExpression')) return f.code(value)
  for (const property of value.properties as unknown[]) {
    if (isType(property, 'Property') && textKeys.has(keyName(property))) shownProperty(property, f)
    else f.code(property)
  }
}

function returnedValues(body: unknown): unknown[] {
  const values: unknown[] = []
  const visit = (value: unknown): void => {
    if (Array.isArray(value)) return value.forEach(visit)
    if (!isNode(value) || FUNCTION_NODES.has(String(value.type))) return
    if (value.type === 'ReturnStatement') values.push(value.argument)
    Object.entries(value).forEach(([key, child]) => key !== 'metadata' && visit(child))
  }
  visit(body)
  return values
}

function literalSum(node: unknown): boolean {
  if (isType(node, 'BinaryExpression') && node.operator === '+') return literalSum(node.left) && literalSum(node.right)
  return isFixedString(node)
}

/** The rule of a built-in error or `Intl` constructor, whose arguments are not text. */
function exemptConstructorRule(callee: unknown): string | undefined {
  if (isType(callee, 'Identifier') && ERROR_CONSTRUCTOR_NAMES.has(String(callee.name))) {
    return ruleId(ERROR_CONSTRUCTORS, String(callee.name))
  }
  if (!isLocaleConstructor(callee)) return undefined
  return ruleId(LOCALE_NAMESPACE, qualifiedName((callee as Node).object))
}

function isLocaleConstructor(callee: unknown): boolean {
  return (
    isType(callee, 'MemberExpression') &&
    isType(callee.object, 'Identifier') &&
    LOCALE_NAMESPACES.has(String(callee.object.name))
  )
}

function isPassThrough(callee: unknown): boolean {
  if (isType(callee, 'Identifier')) return PASS_THROUGH_CALLS.has(String(callee.name))
  return (
    isType(callee, 'MemberExpression') &&
    isType(callee.object, 'Identifier') &&
    String(callee.object.name).startsWith(RUNE_PREFIX)
  )
}

function isMethodOf(callee: unknown, object: string): boolean {
  return isType(callee, 'MemberExpression') && isType(callee.object, 'Identifier') && callee.object.name === object
}

/** The called name: `f` for `f()` and `obj.f()`. */
function calleeName(callee: unknown): string {
  if (!isNode(callee)) return ''
  if (callee.type === 'Identifier') return String(callee.name)
  if (callee.type === 'MemberExpression') return propertyName(callee)
  return ''
}

/** `a.b` for a member of a name, the name for a name, otherwise empty. */
function qualifiedName(value: unknown): string {
  if (isType(value, 'Identifier')) return String(value.name)
  if (!isType(value, 'MemberExpression') || !isType(value.object, 'Identifier')) return ''
  return `${String(value.object.name)}.${propertyName(value)}`
}

/** `a.b.c` for a chain of names, `this.b` in a class; empty when a part is computed. */
function memberPath(value: unknown): string {
  if (isNode(value) && EXPRESSION_WRAPPERS.has(String(value.type))) return memberPath(value.expression)
  if (isType(value, 'Identifier')) return String(value.name)
  if (isType(value, 'ThisExpression')) return THIS_PATH
  if (!isType(value, 'MemberExpression')) return ''
  const object = memberPath(value.object)
  const property = propertyName(value)
  return object === '' || property === '' ? '' : `${object}.${property}`
}

/** The property a member expression reads: `b` for `a.b` and `a['b']`, empty when computed. */
function propertyName(member: Node): string {
  if (member.computed !== true) return isType(member.property, 'Identifier') ? String(member.property.name) : ''
  return isStringLiteral(member.property) ? String(member.property.value) : ''
}

function keyName(property: Node): string {
  if (property.computed === true) return ''
  if (isType(property.key, 'Identifier')) return String(property.key.name)
  return isStringLiteral(property.key) ? String(property.key.value) : ''
}

/** The literal text of a template literal, with a placeholder for each embedded expression. */
function templateText(node: Node): string {
  const quasis = node.quasis as ReadonlyArray<{ readonly value: { readonly cooked: string | null } }>
  return quasis.map((quasi) => quasi.value.cooked ?? '').join(TEMPLATE_PLACEHOLDER)
}

function decodeCssEscapes(text: string): string {
  return text
    .replace(CSS_HEX_ESCAPE, (_escape, hex: string) => {
      const codePoint = Number.parseInt(hex, HEX_RADIX)
      return codePoint > 0 && codePoint <= MAX_CODE_POINT ? String.fromCodePoint(codePoint) : REPLACEMENT_CHARACTER
    })
    .replace(CSS_CHARACTER_ESCAPE, '$1')
}

/** Names bound by a declaration pattern, each with the default value it may take. */
function patternNames(pattern: unknown, fallback?: unknown): Array<readonly [string, unknown]> {
  if (isType(pattern, 'Identifier')) return [[String(pattern.name), fallback]]
  if (isType(pattern, 'AssignmentPattern')) return patternNames(pattern.left, pattern.right)
  if (isType(pattern, 'RestElement')) return patternNames(pattern.argument)
  if (isType(pattern, 'ArrayPattern')) return (pattern.elements as unknown[]).flatMap((item) => patternNames(item))
  if (isType(pattern, 'ObjectPattern')) {
    return (pattern.properties as Node[]).flatMap((property) =>
      patternNames(property.type === 'Property' ? property.value : property),
    )
  }
  return []
}

/** Bindings, thrown values and attributes shown by the stylesheet, for one parsed file. */
function collectFacts(root: Node): FileFacts {
  const facts: FileFacts = {
    bindings: new Map(),
    thrown: [],
    translators: new Set(),
    shownAttributes: new Set(),
    errorPaths: new Set(),
    elementValues: new Map(),
  }
  const bind = (name: string, binding: Binding): void => {
    facts.bindings.set(name, [...(facts.bindings.get(name) ?? []), binding])
  }
  walk(root, (node) => collectImport(node, facts, bind))
  walk(root, (node) => collectBinding(node, facts, bind))
  collectErrorFlow(root, facts)
  return facts
}

/**
 * Where an error goes inside the file, one step at a time until nothing new turns up: a function
 * given an error (as a rejection callback, an error event listener or an argument) holds it in that
 * parameter, a name declared with an error type holds one, and a field assigned an error holds it.
 */
function collectErrorFlow(root: Node, facts: FileFacts): void {
  let known = -1
  while (known !== errorFactCount(facts)) {
    known = errorFactCount(facts)
    walk(root, (node) => collectErrorStep(node, facts))
  }
}

function errorFactCount(facts: FileFacts): number {
  return [...facts.bindings.values()].reduce((count, bindings) => count + bindings.length, facts.errorPaths.size)
}

function collectErrorStep(node: Node, facts: FileFacts): void {
  if (FUNCTION_NODES.has(String(node.type))) (node.params as unknown[]).forEach((param) => markTyped(param, facts))
  if (node.type === 'VariableDeclarator') markTyped(node.id, facts)
  if (node.type === 'AssignmentExpression' && isType(node.left, 'MemberExpression') && isErrorValue(node.right, facts)) {
    const path = memberPath(node.left)
    if (path !== '') facts.errorPaths.add(path)
  }
  if (node.type !== 'CallExpression') return
  const args = node.arguments as unknown[]
  const callbackAt = isType(node.callee, 'MemberExpression') ? REJECTION_CALLBACKS.get(propertyName(node.callee)) : undefined
  if (callbackAt !== undefined) markParameter(args[callbackAt], 0, 'thrown', facts)
  const [event, listener] = args
  if (calleeName(node.callee) === LISTENER_METHOD && isStringLiteral(event) && ERROR_EVENTS.has(String(event.value))) {
    markParameter(listener, 0, 'error-carrier', facts)
  }
  if (!isType(node.callee, 'Identifier')) return
  args.forEach((arg, index) => isErrorValue(arg, facts) && markParameter(node.callee, index, 'thrown', facts))
}

/** Binds a parameter of a function, written in place or named in this file, as an error or a carrier of one. */
function markParameter(fn: unknown, index: number, kind: ErrorKind, facts: FileFacts): void {
  const candidates = isType(fn, 'Identifier')
    ? (facts.bindings.get(String(fn.name)) ?? []).map((binding) => (binding.kind === 'value' ? binding.node : undefined))
    : [fn]
  for (const candidate of candidates) {
    if (!isNode(candidate) || !FUNCTION_NODES.has(String(candidate.type))) continue
    patternNames((candidate.params as unknown[])[index]).forEach(([name]) => markError(name, kind, facts))
  }
}

/** A name declared with an error type holds an error; with an error event or result type, it carries one. */
function markTyped(declared: unknown, facts: FileFacts): void {
  const id = isType(declared, 'AssignmentPattern') ? declared.left : declared
  if (!isType(id, 'Identifier')) return
  const types = typeNames(id.typeAnnotation)
  if (types.some((type) => ERROR_CARRIER_TYPES.has(type))) markError(String(id.name), 'error-carrier', facts)
  else if (types.some((type) => ERROR_CLASS_NAME.test(type))) markError(String(id.name), 'thrown', facts)
}

function markError(name: string, kind: ErrorKind, facts: FileFacts): void {
  const bindings = facts.bindings.get(name) ?? []
  if (!bindings.some((binding) => binding.kind === kind)) facts.bindings.set(name, [...bindings, { kind }])
}

/** Names of the types a type annotation names, through unions. */
function typeNames(annotation: unknown): string[] {
  if (isType(annotation, 'TSTypeAnnotation')) return typeNames(annotation.typeAnnotation)
  if (isType(annotation, 'TSUnionType')) return (annotation.types as unknown[]).flatMap(typeNames)
  if (!isType(annotation, 'TSTypeReference') || !isType(annotation.typeName, 'Identifier')) return []
  return [String(annotation.typeName.name)]
}

/**
 * True when a value is an error as far as the file shows: a name bound to one (a caught error, a
 * rejection, a parameter given one, a name declared with an error type, a name assigned one), a
 * field assigned one, a field of an error event or a rejected result that holds one, or `new XError()`.
 */
function isErrorValue(value: unknown, facts: FileFacts, seen = new Set<unknown>()): boolean {
  if (!isNode(value) || seen.has(value)) return false
  seen.add(value)
  if (EXPRESSION_WRAPPERS.has(String(value.type))) return isErrorValue(value.expression, facts, seen)
  switch (value.type) {
    case 'Identifier':
      return (facts.bindings.get(String(value.name)) ?? []).some(
        (binding) => binding.kind === 'thrown' || (binding.kind === 'value' && isErrorValue(binding.node, facts, seen)),
      )
    case 'MemberExpression':
      return facts.errorPaths.has(memberPath(value)) || (ERROR_CARRIER_FIELDS.has(propertyName(value)) && isCarrier(value.object, facts))
    case 'NewExpression':
      return isType(value.callee, 'Identifier') && ERROR_CLASS_NAME.test(String(value.callee.name))
    case 'AwaitExpression':
      return isErrorValue(value.argument, facts, seen)
    case 'ConditionalExpression':
      return [value.consequent, value.alternate].some((branch) => isErrorValue(branch, facts, seen))
    case 'LogicalExpression':
      return [value.left, value.right].some((side) => isErrorValue(side, facts, seen))
  }
  return false
}

function isCarrier(value: unknown, facts: FileFacts): boolean {
  if (!isType(value, 'Identifier')) return false
  return (facts.bindings.get(String(value.name)) ?? []).some((binding) => binding.kind === 'error-carrier')
}

function collectImport(node: Node, facts: FileFacts, bind: (name: string, binding: Binding) => void): void {
  if (node.type !== 'ImportDeclaration' || !isStringLiteral(node.source)) return
  const fromDictionary = DICTIONARY_MODULE.test(String(node.source.value))
  for (const specifier of node.specifiers as Node[]) {
    const imported = isType(specifier.imported, 'Identifier') ? String(specifier.imported.name) : ''
    const local = String((specifier.local as Node).name)
    if (fromDictionary && DICTIONARY_FUNCTIONS.has(imported)) bind(local, { kind: 'dictionary' })
    if (fromDictionary && imported === TRANSLATOR_FACTORY) facts.translators.add(local)
  }
}

function collectBinding(node: Node, facts: FileFacts, bind: (name: string, binding: Binding) => void): void {
  switch (node.type) {
    case 'VariableDeclarator':
      return collectDeclarator(node, facts, bind)
    case 'AssignmentExpression':
      if (isType(node.left, 'Identifier')) bind(String(node.left.name), { kind: 'value', node: node.right })
      return
    case 'FunctionDeclaration':
    case 'ClassDeclaration':
    case 'TSEnumDeclaration':
      if (isType(node.id, 'Identifier')) bind(String(node.id.name), { kind: 'value', node })
      return bindDefaults(node.params, bind)
    case 'ArrowFunctionExpression':
    case 'FunctionExpression':
      return bindDefaults(node.params, bind)
    case 'SnippetBlock':
      return bindDefaults(node.parameters, bind)
    case 'CatchClause':
      return patternNames(node.param).forEach(([name]) => bind(name, { kind: 'thrown' }))
    case 'AwaitBlock':
      patternNames(node.error).forEach(([name]) => bind(name, { kind: 'thrown' }))
      return patternNames(node.value).forEach(([name]) => bind(name, { kind: 'value', node: node.expression }))
    case 'EachBlock':
      return bindItems(node.context, node.expression, bind)
    case 'ForOfStatement':
      return bindItems(loopTarget(node.left), node.right, bind)
    case 'ForInStatement':
      return patternNames(loopTarget(node.left)).forEach(([name]) =>
        bind(name, { kind: 'entry', node: node.right, part: 'keys' }),
      )
    case 'CallExpression':
      return bindCallbackItems(node, bind)
    case 'RegularElement':
      return collectElementBinding(node, facts)
    case 'ThrowStatement':
      facts.thrown.push(node.argument)
      return
    case 'Declaration':
      if (CSS_TEXT_PROPERTIES.has(String(node.property)) && typeof node.value === 'string') {
        for (const [, name] of node.value.matchAll(CSS_ATTR)) facts.shownAttributes.add(name.toLowerCase())
      }
  }
}

function collectDeclarator(node: Node, facts: FileFacts, bind: (name: string, binding: Binding) => void): void {
  const { init } = node
  collectElementType(node.id, facts)
  const fromTranslator =
    isType(init, 'CallExpression') && isType(init.callee, 'Identifier') && facts.translators.has(String(init.callee.name))
  for (const [name, fallback] of patternNames(node.id)) {
    if (fromTranslator && DICTIONARY_FUNCTIONS.has(name)) {
      bind(name, { kind: 'dictionary' })
      continue
    }
    bind(name, { kind: 'value', node: init })
    if (fallback !== undefined) bind(name, { kind: 'value', node: fallback })
  }
}

/**
 * Binds the item names of a loop to the collection it goes through; `[key, value]` items of an
 * entries call hold only the keys or only the values of what it reads.
 */
function bindItems(pattern: unknown, collection: unknown, bind: (name: string, binding: Binding) => void): void {
  const read = entriesRead(collection)
  if (read === undefined || !isType(pattern, 'ArrayPattern')) {
    return patternNames(pattern).forEach(([name]) => bind(name, { kind: 'value', node: collection }))
  }
  const [key, value, ...rest] = pattern.elements as unknown[]
  patternNames(key).forEach(([name]) => bind(name, { kind: 'entry', node: read, part: 'keys' }))
  patternNames(value).forEach(([name]) => bind(name, { kind: 'entry', node: read, part: 'values' }))
  rest.flatMap((item) => patternNames(item)).forEach(([name]) => bind(name, { kind: 'value', node: collection }))
}

/** The first parameter of a callback given to an array method, or to `Array.from`, holds the items it goes through. */
function bindCallbackItems(call: Node, bind: (name: string, binding: Binding) => void): void {
  const { callee } = call
  const args = call.arguments as unknown[]
  const isItemCallback = isType(callee, 'MemberExpression') && ITEM_CALLBACK_METHODS.has(propertyName(callee))
  const [items, callback] = qualifiedName(callee) === ARRAY_FROM ? args : isItemCallback ? [callee.object, args[0]] : []
  if (!isNode(callback) || !FUNCTION_NODES.has(String(callback.type))) return
  bindItems((callback.params as unknown[])[0], items, bind)
}

/** The pattern a `for…of` or `for…in` loop binds. */
function loopTarget(left: unknown): unknown {
  return isType(left, 'VariableDeclaration') ? ((left.declarations as Node[])[0]?.id ?? left) : left
}

/** What an entries call reads: `x` of `Object.entries(x)` or `x.entries()`. */
function entriesRead(collection: unknown): unknown {
  if (!isType(collection, 'CallExpression') || !isType(collection.callee, 'MemberExpression')) return undefined
  if (STATIC_READERS.get(qualifiedName(collection.callee)) === 'entries') return (collection.arguments as unknown[])[0]
  return COLLECTION_READERS.get(propertyName(collection.callee)) === 'entries' ? collection.callee.object : undefined
}

/** A name bound to an element with `bind:this`: whether that element draws its `value`. */
function collectElementBinding(element: Node, facts: FileFacts): void {
  for (const attribute of element.attributes as unknown[]) {
    if (!isType(attribute, 'BindDirective') || attribute.name !== THIS_BINDING || !isType(attribute.expression, 'Identifier')) continue
    recordElement(String(attribute.expression.name), isTextValue(element), facts)
  }
}

/** A name declared with a DOM element type: whether an element of that type may draw its `value`. */
function collectElementType(id: unknown, facts: FileFacts): void {
  if (!isType(id, 'Identifier')) return
  for (const type of typeNames(id.typeAnnotation)) {
    if (ELEMENT_TYPE.test(type)) recordElement(String(id.name), VALUE_TEXT_TYPES.has(type), facts)
  }
}

function recordElement(name: string, drawsValue: boolean, facts: FileFacts): void {
  facts.elementValues.set(name, [...(facts.elementValues.get(name) ?? []), drawsValue])
}

/** A parameter with a default may hold that default: binds it as a value of the name. */
function bindDefaults(params: unknown, bind: (name: string, binding: Binding) => void): void {
  if (!Array.isArray(params)) return
  for (const [name, fallback] of params.flatMap((param) => patternNames(param))) {
    if (fallback !== undefined) bind(name, { kind: 'value', node: fallback })
  }
}

function walk(value: unknown, visit: (node: Node) => void, seen = new WeakSet<object>()): void {
  if (Array.isArray(value)) return value.forEach((item) => walk(item, visit, seen))
  if (!isNode(value) || seen.has(value)) return
  seen.add(value)
  visit(value)
  Object.entries(value).forEach(([key, child]) => key !== 'metadata' && walk(child, visit, seen))
}

/** Scans a Svelte component: markup, scripts and styles. */
function scanComponent(source: string): Finder {
  const root = parse(source, { modern: true }) as unknown as Node
  const finder = new Finder(collectFacts(root))
  finder.code(root)
  return finder
}

/** Scans a TypeScript or JavaScript module through the Svelte script parser. */
function scanModule(source: string): Finder {
  if (source.includes(SCRIPT_END)) throw new Error('a module that contains a closing script tag cannot be scanned')
  return scanComponent(`<script lang="ts" module>${source}</script>`)
}

function scanStylesheet(source: string): Finder {
  return scanComponent(`<style>${source}</style>`)
}

/** User-facing text in a Svelte component, a module or a stylesheet. */
const findInComponent = (source: string): string[] => scanComponent(source).found
const findInModule = (source: string): string[] => scanModule(source).found
const findInStylesheet = (source: string): string[] => scanStylesheet(source).found

/** Strings in a data file that would count as text in code: every key and string of a JSON file, or the whole text. */
function findInData(path: string, source: string): string[] {
  const strings: string[] = []
  const visit = (value: unknown): void => {
    if (typeof value === 'string') return void strings.push(value)
    if (typeof value !== 'object' || value === null) return
    if (!Array.isArray(value)) strings.push(...Object.keys(value))
    Object.values(value).forEach(visit)
  }
  visit(path.endsWith('.json') ? JSON.parse(source) : source)
  return strings.filter(isTextInCode)
}

// Glob options have to be written out: Vite reads them before the module runs.
const allFiles = Object.keys(import.meta.glob('/src/**/*'))
const components = import.meta.glob<string>('/src/**/*.svelte', { query: '?raw', import: 'default', eager: true })
const modules = import.meta.glob<string>(
  ['/src/**/*.{ts,mts,cts,js,mjs,cjs}', '!/src/**/*.test.ts', '!/src/**/*.d.ts'],
  { query: '?raw', import: 'default', eager: true },
)
const stylesheets = import.meta.glob<string>('/src/**/*.css', { query: '?raw', import: 'default', eager: true })
const dataFiles = import.meta.glob<string>(['/src/**/*.json', '/src/**/*.txt'], {
  query: '?raw',
  import: 'default',
  eager: true,
})
const TEST_FILE = /\.test\.ts$|\.d\.ts$/u
const EXEMPTION_FILE = '/src/lib/i18n/text-exemptions.ts'
const COMPONENT_FILE = /\.svelte$/u
const RELATIVE_SPECIFIER = /^\.{1,2}\//u
const MODULE_EXTENSION = /\.[cm]?[jt]s$/u
const SPECIFIER_QUERY = /[?#].*$/u
const NEGATED_GLOB = '!'
const GLOB_METHOD = 'glob'
const GLOB_CHARACTER = /[*?[\]{}()!+@]/u

/** A specifier a file reads, and whether it is an `import.meta.glob` pattern. */
interface ReadSpecifier {
  readonly specifier: string
  readonly glob: boolean
}

/** Specifiers a file reads: imports, `export … from`, literal `import()` and `import.meta.glob` patterns. */
function readSpecifiers(root: Node): ReadSpecifier[] {
  const found: ReadSpecifier[] = []
  const add = (value: unknown, glob: boolean): void => {
    if (isStringLiteral(value)) found.push({ specifier: String(value.value), glob })
    else if (glob && isType(value, 'ArrayExpression')) (value.elements as unknown[]).forEach((item) => add(item, glob))
  }
  walk(root, (node) => {
    const withSource =
      node.type === 'ImportDeclaration' || node.type === 'ExportAllDeclaration' || node.type === 'ExportNamedDeclaration'
    if (withSource || node.type === 'ImportExpression') add(node.source, false)
    if (node.type === 'CallExpression' && isImportMetaGlob(node.callee)) add((node.arguments as unknown[])[0], true)
  })
  return found.filter(({ specifier, glob }) => !glob || !specifier.startsWith(NEGATED_GLOB))
}

function isImportMetaGlob(callee: unknown): boolean {
  return isType(callee, 'MemberExpression') && isType(callee.object, 'MetaProperty') && propertyName(callee) === GLOB_METHOD
}

/** A specifier or glob pattern resolved from the file that holds it; package names stay as they are. */
function resolveSpecifier(file: string, specifier: string): string {
  const path = specifier.replace(SPECIFIER_QUERY, '')
  if (!RELATIVE_SPECIFIER.test(path)) return path
  const parts = file.split('/').slice(0, -1)
  for (const segment of path.split('/')) {
    if (segment === '..') parts.pop()
    else if (segment !== '.') parts.push(segment)
  }
  return parts.join('/')
}

/**
 * True when a component or module imports the exemption list, or globs a folder it lies in: a glob
 * counts when the list lies under its fixed start, whatever the rest of the pattern says.
 */
function readsExemptions(path: string, source: string): boolean {
  const root = COMPONENT_FILE.test(path)
    ? (parse(source, { modern: true }) as unknown as Node)
    : (parse(`<script lang="ts" module>${source}</script>`, { modern: true }) as unknown as Node)
  return readSpecifiers(root).some(({ specifier, glob }) => {
    const resolved = resolveSpecifier(path, specifier)
    const wildcard = glob ? GLOB_CHARACTER.exec(resolved) : null
    if (wildcard !== null) return EXEMPTION_FILE.startsWith(resolved.slice(0, wildcard.index))
    return resolved.replace(MODULE_EXTENSION, '') === EXEMPTION_FILE.replace(MODULE_EXTENSION, '')
  })
}

const scanned = <T>(files: Record<string, T>): Array<[string, T]> =>
  Object.entries(files).filter(([path]) => !EXEMPT_FILES.has(path))

/** Forms that must be flagged: [name, source, kind]. Kind `m` is a module, `s` a stylesheet. */
type Probe = readonly [string, string, ('c' | 'm' | 's')?]

const scan = ([, source, kind]: Probe): Finder =>
  kind === 'm' ? scanModule(source) : kind === 's' ? scanStylesheet(source) : scanComponent(source)
const find = (probe: Probe): string[] => scan(probe).found

const SHOWN_FORMS: readonly Probe[] = [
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
  ['a module constant', `export const PROBE_LABEL = 'Close'`, 'm'],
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
  // Forms found by an independent review after the first hardening.
  ['lower-case words joined', `<p>{['no', 'sessions'].join(' ')}</p>`],
  ['a raw template', '<p>{String.raw`loading`}</p>'],
  ['a raw template with spaces', '<p>{String.raw`Loading sessions`}</p>'],
  ['two literals added in a constant', `<script>const L = 'no' + 'sessions'</script><p>{L}</p>`],
  ['two literals added in an unused constant', `<script>const L = 'no' + 'sessions'</script>`],
  ['an object value shown by key', `<script>const LABELS = { close: 'close' }</script><button aria-label={LABELS.close}></button>`],
  ['a member of an object literal', `<p>{({ a: 'loading' }).a}</p>`],
  ['list format arguments', `<p>{new Intl.ListFormat('en').format(['apples', 'pears'])}</p>`],
  ['a literal in a template', "<script>const suffix = `${'kB'}`</script><p>{suffix}</p>"],
  ['a unit literal in an unused template', "<script>const suffix = `${'kB'}`</script>"],
  ['an abbreviation', '<th abbr="total"></th>'],
  ['an SVG title', '<svg><title>close</title></svg>'],
  ['option text and label', '<select><option>dark mode</option><option label="light"></option></select>'],
  ['a conditional alt text', `<img alt={ok ? 'logo' : ''} />`],
  ['a spread placeholder', `<input {...{ placeholder: 'search' }} />`],
  [
    'a caught error message',
    `<script>let msg = $state(''); try { x() } catch (e) { msg = e.message }; function x() { throw new Error('Session not found') }</script><p>{msg}</p>`,
  ],
  ['a thrown string', `<script>function x() { throw 'Session not found' }</script>`],
  ['console output', `<script>console.error('failed')</script>`],
  ['console output with spaces', `<script>console.log('rendering failed')</script>`],
  ['an enum value', `<script lang="ts">enum Label { Close = 'Close dialog' }</script><p>{Label.Close}</p>`],
  ['an enum value in a module', `enum Label { Close = 'close' }\nexport const shown = () => { document.title = Label.Close }`, 'm'],
  ['a namespace constant', `export namespace L { export const close = 'Close dialog' }`, 'm'],
  ['a parameter property default', `export class A { constructor(readonly label = 'Close dialog') {} }`, 'm'],
  ['a local function named t', `<script lang="ts">const t = (s: string) => s</script><p>{t('Close dialog')}</p>`],
  ['a lower-case argument of a local t', `<script lang="ts">const t = (s: string) => s</script><p>{t('close')}</p>`],
  [
    'a custom error class argument',
    `<script lang="ts">class ToastError { constructor(public text: string) {} }; const n = new ToastError('Saved successfully')</script><p>{n.text}</p>`,
  ],
  ['a computed textContent', `<script>let el; el['textContent'] = 'loading'</script>`],
  ['an assigned object', `<script>let el; Object.assign(el, { textContent: 'loading' })</script>`],
  ['a text node', `<script>document.body.append(document.createTextNode('loading'))</script>`],
  ['setAttributeNS', `<script>let el; el.setAttributeNS(null, 'aria-label', 'close')</script>`],
  ['an appended string', `<script>let el; el.append('loading')</script>`],
  ['a button input value', '<input type="button" value="send" />'],
  ['dialogs', `<script>if (confirm('delete?')) alert('done')</script>`],
  ['escaped CSS content', 'p::after { content: "\\43\\6c\\6f\\73\\65"; }', 's'],
  ['an attribute shown by CSS', '<p data-label="close"></p><style>p::after { content: attr(data-label); }</style>'],
  ['any attribute shown by CSS', '<p data-name="close"></p><style>p::after { content: attr(data-name); }</style>'],
  ['a code attribute shown by CSS', '<p class="expired"></p><style>p::after { content: attr(class); }</style>'],
  ['a radio value shown by CSS', '<input type="radio" value="dark" /><style>input::after { content: attr(value); }</style>'],
  ['each items', `{#each ['open', 'closed'] as s}<p>{s}</p>{/each}`],
  ['an html constant', `<script>const H = '<b>bold</b>'</script>{@html H}`],
  ['a template constant', '<script>const L = `loading`</script><p>{L}</p>'],
  ['a derived rune', `<script>let s = $derived('loading')</script><p>{s}</p>`],
  ['a dataset tooltip', `<script>let el; el.dataset.tooltip = 'copy'</script>`],
  ['a constant cast as const', `export const label = 'Loading sessions' as const`, 'm'],
  ['a default parameter', `export function f(label = 'Close dialog') { return label }`, 'm'],
  ['a prop default', `<script>let { heading = 'Untitled' } = $props()</script><h1>{heading}</h1>`],
  ['an error fallback', `{#await p}{:catch e}<p>{e.message ?? 'failed'}</p>{/await}`],
  ['an escaped string', '<button>{"\\u0043lose"}</button>'],
  ['an indexed array', "<p>{[`Loading`, 'x'][0]}</p>"],
  ['an upper-cased literal', `<p>{'loading'.toUpperCase()}</p>`],
  ['an aria description', '<button aria-description="opens settings"></button>'],
  ['a trimmed template', '<p>{`loading`.trim()}</p>'],
  ['a local function result', `<script>function label() { return 'loading' }</script><p>{label()}</p>`],
  ['prose in a script object', `<script>const DATA = { title: 'Session list' }</script>`],
  // The text of an error, wherever it was thrown.
  [
    'an error message caught by a promise callback',
    `<script lang="ts">let msg = $state(''); async function load() { throw new Error('Session could not be loaded') }
      load().catch((e) => { msg = e.message })</script><p>{msg}</p>`,
  ],
  [
    'an error message from another module',
    `<script lang="ts">import { loadSessions } from './sessions'</script>{#await loadSessions()}{:catch e}<p>{e.message}</p>{/await}`,
  ],
  [
    'a rejected promise shown in a catch block',
    `<script lang="ts">const p = Promise.reject(new Error('Index is not ready'))</script>{#await p}{:catch e}<p>{e.message}</p>{/await}`,
  ],
  [
    'an error of an imported function thrown in a then callback',
    `<script lang="ts">import { failRoute } from './router.svelte'; const checked = Promise.resolve().then(() => failRoute())</script>
      {#await checked}{:catch e}<p>{e.message}</p>{/await}`,
  ],
  ['a caught error shown as it is', `{#await p}{:catch e}<p>{e}</p>{/await}`],
  ['a caught error turned into a string', `<script>let m = ''; try { run() } catch (e) { m = String(e) }</script><p>{m}</p>`],
  ['a caught error in a template', '<script>let m = \'\'; try { run() } catch (e) { m = `${e}` }</script><p>{m}</p>'],
  ['a caught error turned into text by a method', `{#await p}{:catch e}<p>{e.toString()}</p>{/await}`],
  ['a rejection callback of then', `<script>let m = ''; p.then(() => {}, (e) => { m = String(e) })</script><p>{m}</p>`],
  ['the message of an error event', `<script>let m = ''; addEventListener('error', (event) => { m = event.message })</script><p>{m}</p>`],
  // Keys and values read from a collection.
  [
    'object keys listed by Object.entries',
    `<script lang="ts">const RANGES = { 'Last 7 days': 7, 'Last 30 days': 30 }</script>
      <select>{#each Object.entries(RANGES) as [label, days]}<option value={days}>{label}</option>{/each}</select>`,
  ],
  ['object keys listed by Object.keys', `{#each Object.keys({ close: 1 }) as k}<p>{k}</p>{/each}`],
  ['object values listed by Object.values', `<p>{Object.values({ a: 'loading' }).join()}</p>`],
  ['a map value read with get', `<script>const LABELS = new Map([['idle', 'waiting']])</script><p>{LABELS.get('idle')}</p>`],
  ['map keys spread into a list', `<script>const M = new Map([['loading', 1]])</script>{#each [...M.keys()] as k}<p>{k}</p>{/each}`],
  ['keys of pairs made into an object', `<p>{Object.keys(Object.fromEntries([['loading', 1]])).join()}</p>`],
  ['keys of an object spread into another', `<script>const A = { close: 1 }</script><p>{Object.keys({ ...A }).join()}</p>`],
  ['keys of an object in a rune', `<p>{Object.keys($state({ 'Last week': 1 })).join()}</p>`],
  ['an object written out as JSON', `<p>{JSON.stringify({ state: 1 })}</p>`],
  [
    'object keys sorted before they are shown',
    `<script lang="ts">const RANGES = { 'Last 7 days': 7, 'Last 30 days': 30 }</script>
      <select>{#each Object.entries(RANGES).toSorted((a, b) => a[1] - b[1]) as [label]}<option>{label}</option>{/each}</select>`,
  ],
  ['object keys mapped as they are', `<ul>{#each Object.keys({ close: 1 }).map((k) => k) as label}<li>{label}</li>{/each}</ul>`],
  ['the keys of entries mapped to them', `<p>{Object.entries({ close: 1 }).map(([label]) => label).join()}</p>`],
  ['object keys filtered', `<p>{Object.keys({ close: 1 }).filter((k) => k !== 'x').join()}</p>`],
  ['own keys of an object', `<p>{Reflect.ownKeys({ close: 1 }).join(', ')}</p>`],
  ['own property names of an object', `<p>{Object.getOwnPropertyNames({ close: 1 }).join(', ')}</p>`],
  ['keys of a for…in loop', `<script>const L = { close: 1 }; let el; for (const k in L) el.append(k)</script>`],
  ['keys of entries in a for…of loop', `<script>const L = { close: 1 }; let el; for (const [k] of Object.entries(L)) el.append(k)</script>`],
  ['a map made into an array', `<p>{Array.from(new Map([['loading', 1]])).join()}</p>`],
  ['an array made with a callback', `<p>{Array.from([1], () => 'loading').join()}</p>`],
  ['a string-named enum member shown by its value', `<script lang="ts">enum Range { 'Last 7 days' = 7 }</script><p>{Range[7]}</p>`],
  // More positions that show a value.
  ['a bound input value', `<script lang="ts">let q = $state('search')</script><input bind:value={q} />`],
  ['a bound text area value', `<script lang="ts">let q = $state('draft')</script><textarea bind:value={q}></textarea>`],
  ['bound text content', `<script lang="ts">let q = $state('note')</script><p contenteditable bind:textContent={q}></p>`],
  ['a class field shown through an instance', `<script lang="ts">class Status { label = 'loading' }\nconst s = new Status()</script><p>{s.label}</p>`],
  ['a class getter shown through an instance', `<script lang="ts">class S { get label() { return 'loading' } }</script><p>{new S().label}</p>`],
  ['a custom tagged template', `<script lang="ts">const tag = (s: TemplateStringsArray): string => s.join('')</script><p>{tag\`loading\`}</p>`],
  ['a node value', `<script lang="ts">let n: Text; n.nodeValue = 'loading'</script>`],
  ['the data of a text node', `<script lang="ts">let n: Text; n.data = 'loading'</script>`],
  ['an input value set in a script', `<script lang="ts">let input: HTMLInputElement; input.value = 'untitled'</script>`],
  ['outer text', `<script lang="ts">let el: HTMLElement; el.outerText = 'loading'</script>`],
  ['Reflect.set of a shown property', `<script lang="ts">let el: HTMLElement; Reflect.set(el, 'textContent', 'loading')</script>`],
  [
    'a shown property defined with a descriptor',
    `<script lang="ts">let el: HTMLElement; Object.defineProperty(el, 'textContent', { value: 'loading' })</script>`,
  ],
  ['a parameter default returned and shown', `<script lang="ts">function label(text = 'loading') { return text }</script><p>{label()}</p>`],
  ['a snippet parameter default', `{#snippet row(label = 'empty')}<p>{label}</p>{/snippet}{@render row()}`],
  ['a literal action argument', `<script lang="ts">function tip(node: HTMLElement, text: string) { node.title = text }</script><button use:tip={'copy'}></button>`],
  ['the text of a new option', `<script lang="ts">let sel: HTMLSelectElement; sel.add(new Option('dark'))</script>`],
  ['a CSS list marker', '<ul><li></li></ul><style>li { list-style-type: "Step "; }</style>'],
  ['a one-word aria description', '<button aria-description="settings"></button>'],
  ['a t from a messages module that is not the dictionary', `<script>import { t } from './smoke/messages'</script><p>{t('Close dialog')}</p>`],
  // Only the member a shown value reads, and only the part of a pair a loop item holds.
  ['a store field read by name', `<script lang="ts">class Store { label = $state('loading'); count = 0 }\nconst store = new Store()</script><p>{store.label}</p>`],
  ['a state field read by name', `<script lang="ts">let toast = $state({ text: 'saved', level: 1 })</script><p>{toast.text}</p>`],
  ['the value of an entries pair', `{#each Object.entries({ a: 'loading' }) as [, label]}<p>{label}</p>{/each}`],
  ['an input value set through bind:this', `<script lang="ts">let box; box.value = 'untitled'</script><input bind:this={box} />`],
  ['a value set on an element of unknown type', `export function fill(el) { el.value = 'untitled' }`, 'm'],
  ['a whole instance of a local class', `<script lang="ts">class Status { label = 'loading' }</script><p>{String(new Status())}</p>`],
  ['a constructor argument read through a member', `<script lang="ts">class Toast { constructor(public text: string) {} }\nconst n = new Toast('saved')</script><p>{n.text}</p>`],
  ['a member of a value that may be another object', `<script>const L = ok ? { a: 'loading' } : other</script><p>{L.a}</p>`],
]

/** Ways the text of an error reaches a shown position inside one file: each must report it. */
const ERROR_TEXT_FORMS: readonly Probe[] = [
  [
    'an error given to a named catch handler',
    `<script lang="ts">let m = $state(''); function showError(err: unknown) { m = String(err) }; load().catch(showError)</script><p>{m}</p>`,
  ],
  [
    'an error given to a local function',
    '<script lang="ts">let m = $state(\'\'); function setError(x: unknown) { m = `${x}` }; try { run() } catch (e) { setError(e) }</script><p>{m}</p>',
  ],
  [
    'a message destructured from a parameter typed as an error',
    `<script lang="ts">function describe(err: Error) { const { message } = err; return message }</script><p>{describe(failure)}</p>`,
  ],
  [
    'an error stored on a state object',
    `<script lang="ts">const state = $state({ error: null as unknown }); try { run() } catch (e) { state.error = e }</script><p>{String(state.error)}</p>`,
  ],
  [
    'the reason of an unhandled rejection',
    `<script lang="ts">let m = $state(''); addEventListener('unhandledrejection', (ev) => { m = String(ev.reason) })</script><p>{m}</p>`,
  ],
  [
    'the error of an error event turned into text',
    `<script lang="ts">let m = $state(''); addEventListener('error', (ev) => { m = ev.error.toString() })</script><p>{m}</p>`,
  ],
  [
    'the reason of a parameter typed as a rejected result',
    `<script lang="ts">function why(r: PromiseRejectedResult) { return String(r.reason) }</script><p>{why(result)}</p>`,
  ],
  [
    'an error handed on by a named handler',
    `<script lang="ts">let m = $state(''); function report(x: unknown) { m = String(x) }; function showError(err: unknown) { report(err) }; load().catch(showError)</script><p>{m}</p>`,
  ],
  ['a message read with Reflect.get', `{#await p}{:catch e}<p>{Reflect.get(e, 'message')}</p>{/await}`],
  ['an error written out as JSON', `{#await p}{:catch e}<p>{JSON.stringify(e, ['message'])}</p>{/await}`],
  ['an error turned into text by a borrowed method', `{#await p}{:catch e}<p>{Error.prototype.toString.call(e)}</p>{/await}`],
  ['the message of an error made with new', `<script lang="ts">const failure = new DOMException('x')</script><p>{failure.message}</p>`],
]

/** Forms of an earlier review that only some of the forms above restate in other words. */
const EARLIER_FORMS: readonly Probe[] = [
  ['a template literal', '<p>{`Loading`}</p>'],
  ['a script constant', `<script>const LABEL = 'Close'</script><p>{LABEL}</p>`],
  ['a constant imported from a module', `export const PROBE_LABEL = 'Close'`, 'm'],
  ['a call argument', `<p>{String('Loading')}</p>`],
  ['an @render argument', `{@render row('Name')}`],
  ['an array join', `<p>{['No', 'sessions'].join(' ')}</p>`],
  ['a title template', '<p title={`${n} sessions`}></p>'],
  ['a script textContent', `<script>let el; el.textContent = 'Loading'</script>`],
]

/** One probe per exemption rule: the rule is what keeps it clean. [rule, source, kind] */
const EXEMPTION_USES: readonly Probe[] = [
  ['code-token', `export const EVENT = 'keydown'`, 'm'],
  ['compound-identifier', `export const KIND = 'IpcError'`, 'm'],
  ['key-name', `export const ESCAPE_KEY = 'Escape'`, 'm'],
  ['key-chord', `export const PALETTE_KEY = 'Control+K'`, 'm'],
  ['media-query', `export const DARK_QUERY = '(prefers-color-scheme: dark)'`, 'm'],
  ['css-selector', `export const LINKS = 'a[href^="#"], a[href^="https:"]'`, 'm'],
  ['code-attributes:aria-controls', '<button aria-controls="menu list"></button>'],
  ['code-attributes:aria-describedby', '<input aria-describedby="hint error" />'],
  ['code-attributes:aria-labelledby', '<section aria-labelledby="title intro"></section>'],
  ['code-attributes:class', `<div class="pane main"></div><p class={ok ? 'is open' : 'Closed'}></p>`],
  ['code-attributes:d', '<svg viewBox="0 0 24 24"><path d="M3 12h18M3 6h18"></path></svg>'],
  ['code-attributes:data-testid', '<div data-testid="Session row"></div>'],
  ['code-attributes:id', '<div id="Main"></div>'],
  ['code-attributes:rel', '<a rel="noopener noreferrer" href="#/x"></a>'],
  ['code-attributes:style', '<p style="color: red"></p>'],
  ['code-attributes:transform', '<svg><g transform="translate(4 4) rotate(45)"></g></svg>'],
  ['value-hidden-input-types:checkbox', '<input type="checkbox" value="Yes" />'],
  ['value-hidden-input-types:radio', '<input type="radio" value="System" />'],
  ['name-argument-calls:closest', `el.closest('table tr')`, 'm'],
  ['name-argument-calls:endsWith', `if (s.endsWith(' not found')) {}`, 'm'],
  ['name-argument-calls:includes', `if (s.includes('not allowed')) {}`, 'm'],
  ['name-argument-calls:matches', `el.matches('li a')`, 'm'],
  ['name-argument-calls:querySelector', `document.querySelector('pre code')`, 'm'],
  ['name-argument-calls:querySelectorAll', `document.querySelectorAll('pre code')`, 'm'],
  ['name-argument-calls:startsWith', 'if (s.startsWith(`${name} not allowed. `)) {}', 'm'],
  ['error-constructors:DOMException', `throw new DOMException('The operation timed out', 'TimeoutError')`, 'm'],
  ['error-constructors:Error', `throw new Error('Not here')`, 'm'],
  ['error-constructors:RangeError', `throw new RangeError('Too far')`, 'm'],
  ['error-constructors:TypeError', `throw new TypeError('Not here')`, 'm'],
  ['locale-namespace:Intl', `export const ZONE = new Intl.DateTimeFormat('en-GB', { timeZone: 'Europe/Istanbul' })`, 'm'],
]

describe('literal text detection', () => {
  it.each([...SHOWN_FORMS, ...EARLIER_FORMS].map((probe) => [probe[0], probe] as const))('flags %s', (_name, probe) => {
    expect(find(probe)).not.toEqual([])
  })

  it.each([
    ['dictionary lookups', `<script>import { t } from './i18n/messages'</script><p>{t('route.days')}</p>`],
    [
      'a translator from the dictionary',
      `<script>import { createTranslator } from '../lib/i18n/messages'; const { t } = createTranslator(en, 'en')</script><p>{t('smoke.title')}</p>`,
    ],
    [
      'a lookup chosen by a condition',
      `<script>import { t } from './i18n/messages'</script><p>{t(ok ? 'route.days' : 'route.usage')}</p>`,
    ],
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
    ['the value of an option', '<select><option value="Dark">{t(KEY)}</option></select>'],
    ['a key shortcut attribute', '<div aria-keyshortcuts="Control+K"></div>'],
    ['the value of a checkbox', '<input type="checkbox" value="Yes" />'],
    ['a shown value that only identifiers reach', `<script>const ids = ['a-b', 'c']</script><p>{ids.length}</p>`],
    ['a promise of a command', `{#await invokeCommand('list_projects') then v}<p>{v}</p>{/await}`],
    [
      'an error shown through a dictionary key',
      `<script>import { t } from './i18n/messages'</script>{#await p}{:catch e}<p>{t(errorKey(e))}</p>{/await}`,
    ],
    ['a bound select value', `<script>let theme = $state('dark')</script><select bind:value={theme}><option value="dark">{t(KEY)}</option></select>`],
    ['a bound checkbox', `<script>let on = $state(false)</script><input type="checkbox" bind:checked={on} />`],
    ['the value of a new option', `<script>sel.add(new Option(t(KEY), 'dark'))</script>`],
    ['a non-text property set with Reflect.set', `<script>Reflect.set(el, 'id', 'main')</script>`],
    ['a static class field', `<script>class S { static kind = 'idle' }</script><p>{new S()}</p>`],
    ['a key of a map that only its value is read by', `<script>const M = new Map([['idle', 1]])</script><p>{M.get(k)}</p>`],
    ['a count of object keys', `<script>const n = Object.keys({ idle: 1 }).length</script><p>{n}</p>`],
    ['an error read but not shown', `<script>let failed = $state(false); p.catch((e) => { failed = e.message.length > 0 })</script><p>{failed}</p>`],
    ['a caught error logged to the console', `<script>try { run() } catch (e) { console.error(e) }</script>`],
    ['a rejection logged to the console', `<script>load().catch((err) => console.warn(err.message))</script>`],
    [
      'a field of a state object next to the one read',
      `<script>import { t } from './i18n/messages'; let toast = $state({ message: t('route.days'), level: 'info' })</script><p>{toast.message}</p>`,
    ],
    [
      'a value set on a plain object',
      `<script>const theme = $state({ value: 'system' }); function pick() { theme.value = 'dark' }</script><button onclick={pick}></button>`,
    ],
    [
      'a value set on a select element',
      `<script lang="ts">let sel: HTMLSelectElement; let other; function reset() { sel.value = 'system'; other.value = 'dark' }</script><select bind:this={other}></select>`,
    ],
    [
      'a store field next to the getter read',
      `<script lang="ts">class Store { status = $state('idle'); items = $state<string[]>([]); get count() { return this.items.length } }\nconst store = new Store()</script><p>{store.count}</p>`,
    ],
    ['a value of a colour input', `<script>let colour = $state('#1e90ff')</script><input type="color" bind:value={colour} />`],
    [
      'the key of an entries pair whose value alone is shown',
      `<script>import { t } from './i18n/messages'; const LIMITS = { sessions: 100, projects: 20 }</script>{#each Object.entries(LIMITS) as [id, max]}<label for={id}>{t(\`limits.\${id}\`)}</label><span>{max}</span>{/each}`,
    ],
    [
      'object keys mapped to dictionary keys',
      `<script>import { t } from './i18n/messages'; const THEMES = { light: 1, dark: 2 }</script>{#each Object.keys(THEMES).map((id) => t(\`theme.\${id}\`)) as label}<p>{label}</p>{/each}`,
    ],
    ['the values of entries mapped to them', `<script>const LIMITS = { sessions: 100 }</script><p>{Object.entries(LIMITS).map(([, max]) => max).join()}</p>`],
    ['a list of empty rows', `{#each Array.from({ length: 3 }) as row}<p>{row}</p>{/each}`],
    ['keys of a for…in loop that are not shown', `<script>const L = { close: 1 }; for (const k in L) register(k)</script>`],
    [
      'a message field that holds dictionary text',
      `<script>import { t } from './i18n/messages'; let toast = $state({ message: t('route.days') })</script><p>{toast.message}</p>`,
    ],
  ])('ignores %s', (_case, source) => {
    expect(findInComponent(source)).toEqual([])
  })

  it.each(ERROR_TEXT_FORMS.map((probe) => [probe[0], probe] as const))('reports %s as the text of an error', (_name, probe) => {
    expect(find(probe)).toContain(ERROR_TEXT)
  })

  it('reports a template literal by its text', () => {
    expect(findInComponent('<p>{`${n} items`}</p>')).toEqual(['${…} items'])
  })

  it('reports every part of a caught error that the file shows', () => {
    const source = `<script>let m = $state(''); try { a() } catch (e) { m = e.message }
      function a() { throw new TypeError('Not here') }
      function b() { throw new RangeError('Too far') }</script><p>{m}</p>`
    expect(findInComponent(source)).toEqual([ERROR_TEXT, 'Not here', 'Too far'])
  })

  it('reports the text of an error once, wherever it was thrown', () => {
    const source = `{#await load()}{:catch e}<p>{e.message}</p><p title={String(e)}></p>{/await}`
    expect(findInComponent(source)).toEqual([ERROR_TEXT])
  })
})

describe('literal text detection in modules', () => {
  it.each([
    ['an exported constant', `export const PROBE_LABEL = 'Close'`],
    ['a sentence in a lower-case constant', `const message = 'no sessions yet'`],
    ['an assignment to a shown property', `document.title = 'aipdx'`],
    ['a conditional label', `export const label = (ok: boolean) => (ok ? 'Ready' : 'Wait')`],
    ['a message of an error class that is not built in', `throw new ToastError('Saved successfully')`],
    ['a word that only looks like a key name', `export const HOME = 'Home'`],
    ['an exported enum', `export enum Label { Close = 'Close dialog' }`],
  ])('flags %s', (_case, source) => {
    expect(findInModule(source)).not.toEqual([])
  })

  it.each([
    ['imports and exports', `import { a } from './Some Module'\nexport * from './Other'`],
    ['type unions and interfaces', `type Theme = 'Light' | 'Dark'\ninterface X { readonly kind: 'Some kind' }`],
    ['identifiers and keys', `const PAGES = ['days', 'projects'] as const\nconst map = { 'Route Days': 'route.days' }`],
    ['comparisons and case labels', `if (e.key === 'Escape') {}\nswitch (n.type) { case 'TemplateLiteral': break }`],
    ['a template compared with a string', 'if (message === `Command ${name} not found`) {}'],
    ['a prefix matched with startsWith', 'if (message.startsWith(`${name} not allowed. `)) {}'],
    ['a keyboard modifier name', `const altGraph = e.getModifierState('AltGraph')`],
    [
      'error class names and messages',
      `class E extends Error { constructor() { super(); this.name = 'IpcError' } }\nthrow new TypeError('Not here')`,
    ],
    ['a directive', `'use strict'`],
    ['addresses and selectors', `const PATH = '#/session/'\nconst QUERY = '(prefers-color-scheme:dark)'`],
    ['a selector query', `document.querySelectorAll('pre code')`],
    ['a dynamic import', `const load = () => import('./routes/Some Page.svelte')`],
  ])('ignores %s', (_case, source) => {
    expect(findInModule(source)).toEqual([])
  })
})

describe('code constants a later change will plausibly write', () => {
  it.each([
    ['a key name', `export const ESCAPE_KEY = 'Escape'`],
    ['a media query', `export const DARK_QUERY = '(prefers-color-scheme: dark)'`],
    ['an event name', `addEventListener('DOMContentLoaded', () => {})`],
    ['a time zone option', `export const ZONE = new Intl.DateTimeFormat('en-GB', { timeZone: 'Europe/Istanbul' })`],
    ['a key chord', `export const PALETTE_KEY = 'Control+K'`],
    ['key names in a map', `export const KEYS = new Map([['ArrowDown', 1], ['Enter', 2]])`],
    ['a selector list', `export const LINKS = 'a[href^="#"], a[href^="https:"]'`],
  ])('ignores %s', (_case, source) => {
    expect(findInModule(source)).toEqual([])
  })

  // No rule covers these: a font name and plain tag names read as prose, and the app sends no
  // HTTP. Use the value in place (`querySelector`, CSS) or add a rule with its reason.
  it.each([
    ['a font name', `export const MONO_FONT = 'JetBrains Mono Variable'`, 'JetBrains Mono Variable'],
    ['tag names without a sigil', `export const CODE_SPANS = 'pre code'`, 'pre code'],
    ['an HTTP header name', `export const HEADER = 'Content-Type'`, 'Content-Type'],
  ])('flags %s that no rule recognises', (_case, source, text) => {
    expect(findInModule(source)).toEqual([text])
  })
})

describe('literal text detection in data files', () => {
  it('flags the keys and strings of a JSON file and the text of a text file', () => {
    expect(findInData('/src/x.json', '{"Loading sessions": ["No sessions yet", 1], "ok": {"Retry now": true}}')).toEqual([
      'Loading sessions',
      'No sessions yet',
      'Retry now',
    ])
    expect(findInData('/src/x.txt', 'Session list')).toEqual(['Session list'])
    expect(findInData('/src/x.json', '{"kind": "route.days", "list": ["a-b"]}')).toEqual([])
  })
})

describe('literal text detection in stylesheets', () => {
  it('flags generated content with letters only', () => {
    expect(findInStylesheet('a::after { content: " (opens a dialog)"; } b::before { content: "·"; }')).toEqual([
      '(opens a dialog)',
    ])
  })

  it.each([
    ['a list marker', 'li { list-style-type: "Step "; }', 'Step'],
    ['a list marker in the shorthand', 'li { list-style: inside "Step "; }', 'Step'],
    ['quotation marks', 'q { quotes: "Begin" "End"; }', 'Begin'],
    ['an overflow marker', 'p { text-overflow: " more"; }', 'more'],
    ['a counter style prefix', '@counter-style steps { system: numeric; symbols: "0" "1"; prefix: "Step "; }', 'Step'],
    ['a counter style suffix', '@counter-style steps { system: cyclic; symbols: "*"; suffix: " done"; }', 'done'],
    ['counter style symbols', '@counter-style marks { system: cyclic; symbols: "yes" "no"; }', 'yes'],
    ['counter style additive symbols', '@counter-style roman { system: additive; additive-symbols: 10 "ten", 1 "one"; }', 'ten'],
    ['a counter style negative sign', '@counter-style signed { system: numeric; symbols: "0" "1"; negative: "minus "; }', 'minus'],
    ['a counter style padding symbol', '@counter-style padded { system: numeric; symbols: "0" "1"; pad: 3 "zero"; }', 'zero'],
  ])('flags %s', (_case, source, text) => {
    expect(findInStylesheet(source)).toContain(text)
  })

  it('ignores strings without letters and keywords', () => {
    expect(findInStylesheet('q { quotes: "«" "»"; } p { text-overflow: ellipsis; } li { list-style: none; }')).toEqual([])
  })
})

describe('exemptions', () => {
  // Strings that read as interface text; no value class may cover any of them.
  const UI_TEXT = [
    'Close', 'Close dialog', 'Loading', 'Loading sessions', 'No sessions', 'Saved successfully', 'Page not found',
    'Search', 'Delete everything', 'Untitled', 'OK', 'AIPDX', 'Copy id', 'Session not found', '(opens a dialog)',
    'Yes/No', 'Open settings', 'History viewer', 'Home', 'Delete', 'Days', 'Ready', 'Shift+Click',
    'Control+Close', 'pre code', 'see .settings for more', 'Note: (see below)',
  ]

  it.each(VALUE_CLASSES.map((rule) => [rule.id, rule] as const))('%s covers its examples only', (_id, rule) => {
    expect(rule.reason.length).toBeGreaterThan(0)
    expect(rule.examples.filter((example) => !rule.matches(example))).toEqual([])
    expect(UI_TEXT.filter((text) => rule.matches(text))).toEqual([])
  })

  it('keeps the inventory a change has to name', () => {
    expect({
      valueClasses: VALUE_CLASSES.map(({ id }) => id),
      lists: Object.fromEntries(NAME_LISTS.map(({ id, names }) => [id, [...names].sort()])),
      files: FILE_EXEMPTIONS.map(({ path }) => path),
    }).toEqual({
      valueClasses: ['code-token', 'compound-identifier', 'key-name', 'key-chord', 'media-query', 'css-selector'],
      lists: {
        'code-attributes': [
          'aria-controls', 'aria-describedby', 'aria-labelledby', 'class', 'd', 'data-testid', 'id', 'rel', 'style',
          'transform',
        ],
        'value-hidden-input-types': ['checkbox', 'radio'],
        'name-argument-calls': [
          'closest', 'endsWith', 'includes', 'matches', 'querySelector', 'querySelectorAll', 'startsWith',
        ],
        'error-constructors': ['DOMException', 'Error', 'RangeError', 'TypeError'],
        'locale-namespace': ['Intl'],
      },
      files: [
        '/src/lib/i18n/messages.ts',
        '/src/lib/i18n/text-exemptions.ts',
        '/src/lib/smoke/samples.json',
        '/src/lib/smoke/worker-targets.json',
        '/src/lib/markdown/prepare-sample.txt',
      ],
    })
    expect([...NAME_LISTS, ...FILE_EXEMPTIONS].every(({ reason }) => reason.length > 0)).toBe(true)
  })

  it.each(EXEMPTION_USES.map((probe) => [probe[0], probe] as const))('%s is what keeps its probe clean', (rule, probe) => {
    const finder = scan(probe)
    expect(finder.found).toEqual([])
    expect([...finder.used]).toContain(rule)
  })

  it('counts a rule as used only when it keeps out a string that would be flagged', () => {
    expect([...scan(['a code token in a code attribute', '<div class="pane"></div>']).used]).toEqual([])
    expect([...scan(['words in a code attribute', '<div class="pane main"></div>']).used]).toEqual(['code-attributes:class'])
  })

  it('lists only rules that a source file or a probe needs', () => {
    const rules = [
      ...VALUE_CLASSES.map(({ id }) => id),
      ...NAME_LISTS.flatMap((list) => list.names.map((name) => ruleId(list, name))),
    ]
    const finders = [
      ...scanned(components).map(([, source]) => scanComponent(source)),
      ...scanned(modules).map(([, source]) => scanModule(source)),
      ...scanned(stylesheets).map(([, source]) => scanStylesheet(source)),
      ...EXEMPTION_USES.map(scan),
    ]
    const used = new Set(finders.flatMap((finder) => [...finder.used]))
    expect(rules.filter((rule) => !used.has(rule))).toEqual([])
  })

  it('lists only files that exist', () => {
    expect(FILE_EXEMPTIONS.map(({ path }) => path).filter((path) => !allFiles.includes(path))).toEqual([])
  })

  it('is read by no source file', () => {
    const readers = scanned({ ...components, ...modules }).filter(([path, source]) => readsExemptions(path, source))
    expect(readers.map(([path]) => path)).toEqual([])
  })

  it.each([
    ['imports it', `<script>import { VALUE_CLASSES } from './i18n/text-exemptions'</script>`],
    ['imports it with an extension and a query', `<script>import raw from './i18n/text-exemptions.js?raw'</script>`],
    ['imports it from another folder', `<script>import { VALUE_CLASSES } from '../lib/i18n/text-exemptions.ts'</script>`],
    ['imports it by an escaped name', `<script>import { VALUE_CLASSES } from './i18n/text-exemption\\u0073'</script>`],
    ['loads it with import()', `<script>const m = import('./i18n/text-exemptions')</script>`],
    ['re-exports it', `<script module>export { VALUE_CLASSES } from './i18n/text-exemptions'</script>`],
    ['globs it', `<script>const m = import.meta.glob('./i18n/text-*.ts', { eager: true })</script>`],
    ['globs it from a list', `<script>const m = import.meta.glob(['!./x.ts', '/src/**/*.{ts,js}'])</script>`],
    ['globs it with a character class', `<script>const m = import.meta.glob('./i18n/[t]ext-exemptions.ts')</script>`],
    ['globs its folder', `<script lang="ts" module>export const m = import.meta.glob('./i18n/*', { query: '?raw' })</script>`],
  ])('finds a file that %s', (_case, source) => {
    expect(readsExemptions('/src/lib/Probe.svelte', source)).toBe(true)
  })

  it.each([
    ['the dictionary', `<script>import { t } from './i18n/messages'</script>`],
    ['a string that names the file', `<script>const note = 'see text-exemptions'</script>`],
    ['a glob of other files', `<script>const m = import.meta.glob('./i18n/messages.*')</script>`],
    ['a glob of another folder', `<script>const m = import.meta.glob('./theme/*.ts')</script>`],
    ['a package with a scope', `<script>import x from '@fontsource-variable/jetbrains-mono'</script>`],
    ['a negated glob of it', `<script>const m = import.meta.glob(['./theme/*.ts', '!./i18n/text-exemptions.ts'])</script>`],
  ])('does not take %s for a reader', (_case, source) => {
    expect(readsExemptions('/src/lib/Probe.svelte', source)).toBe(false)
  })
})

describe('source files', () => {
  it('finds the files to check', () => {
    expect(Object.keys(components)).toContain('/src/App.svelte')
    expect(Object.keys(modules)).toEqual(expect.arrayContaining(['/src/main.ts', '/src/lib/ipc.ts']))
    expect(scanned(modules).map(([path]) => path)).not.toContain('/src/lib/i18n/messages.ts')
    expect(Object.keys(stylesheets)).toContain('/src/lib/theme/tokens.css')
    expect(Object.values(stylesheets).every((source) => source.length > 0)).toBe(true)
  })

  it('reads every file under src', () => {
    const read = new Set([components, modules, stylesheets, dataFiles].flatMap((files) => Object.keys(files)))
    expect(allFiles.filter((path) => !read.has(path) && !TEST_FILE.test(path))).toEqual([])
  })

  it.each(scanned(components))('%s has no literal UI text', (_path, source) => {
    expect(findInComponent(source)).toEqual([])
  })

  it.each(scanned(modules))('%s has no literal UI text', (_path, source) => {
    expect(findInModule(source)).toEqual([])
  })

  it.each(scanned(stylesheets))('%s has no literal UI text', (_path, source) => {
    expect(findInStylesheet(source)).toEqual([])
  })

  it.each(scanned(dataFiles))('%s has no literal UI text', (path, source) => {
    expect(findInData(path, source)).toEqual([])
  })
})
