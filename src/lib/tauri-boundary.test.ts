import { parse } from 'svelte/compiler'
import { describe, expect, it, vi } from 'vitest'

/*
 * Only the IPC module may reach the Tauri runtime, so every call to the backend passes the one
 * wrapper that drops backend error text.
 *
 * Every file under `src/` except tests (`*.test.ts`, which mock the Tauri packages) and type
 * declarations is checked. Components (`.svelte`) and modules (`.ts`, `.js`, `.mjs`, `.cjs`,
 * `.mts`, `.cts`, `.svelte.ts` among them) are parsed; styles and data files (`.css`, `.json`,
 * `.txt`) cannot import; any other file type fails. Outside the IPC module a file may not:
 *  - import, export from, `import()` or `require` anything but a relative path or a package of
 *    the app (APP_PACKAGES, a closed list; never `@tauri-apps/*`). Type-only imports count too:
 *    the IPC module exports the types the UI needs. A path alias is not a package and fails;
 *  - call `import()` with a specifier that is not a literal, or call `require` at all;
 *  - hold a string, template text, markup text, attribute value or name with `__TAURI` or
 *    `tauri-apps` in it;
 *  - touch `ipc` on a global object or as an undeclared global, or name an address on the IPC
 *    custom protocol;
 *  - index a global object (`window`, `globalThis`, `self`) with a key that is not a literal.
 * The IPC module itself may import the Tauri packages only, and exports a fixed list of names.
 * At run time, against stand-ins for the Tauri packages, no Tauri function or object is reachable
 * from its exports through own properties (enumerable or not, at any depth, class prototypes
 * among them), nor returned or thrown by an exported function called with no arguments. Allowed
 * hits elsewhere are listed by file, rule and count.
 *
 * No dependency outside `@tauri-apps/` may have Tauri in its name, and APP_PACKAGES lists only
 * packages the app depends on.
 *
 * Out of reach: a global object reached through an alias (`const w = window; w[key]`) or passed
 * to another function; a name or address assembled at run time (`['i', 'pc:'].join('')`,
 * `eval`), which the page policy refuses; addresses in stylesheets; code that is not in `src/`.
 */
const BOUNDARY_MODULE = '/src/lib/ipc.ts'

/** The IPC module's exports: values, then types. A new export updates this list on purpose. */
const BOUNDARY_VALUES = [
  'BACKEND_ERROR_KINDS',
  'COMMAND_NOT_FOUND_KIND',
  'ERROR_CODES',
  'ERROR_COMPONENTS',
  'IpcError',
  'NOT_ALLOWED_KIND',
  'UNKNOWN_ERROR_KIND',
  'UNKNOWN_REPORT_FIELD',
  'backendErrorKind',
  'getSession',
  'indexStatus',
  'invokeCommand',
  'listProjects',
  'listSessions',
  'onIndexProgress',
  'onWindowThemeChanged',
  'reportError',
  'reportedErrors',
  'smokeInfo',
  'windowTheme',
]
const BOUNDARY_TYPES = ['CommandName', 'ErrorCode', 'ErrorComponent', 'ErrorReport', 'StoredErrorReport', 'WindowTheme']

type Rule = 'package' | 'computed-import' | 'require' | 'tauri-name' | 'ipc-global' | 'ipc-address' | 'computed-global'

interface AllowedHit {
  readonly path: string
  readonly rule: Rule
  readonly count: number
  readonly reason: string
}

/** Hits outside the IPC module that are allowed: exactly this many, in exactly this file. */
const ALLOWED_HITS: readonly AllowedHit[] = [
  {
    path: '/src/lib/smoke/attempts.ts',
    rule: 'computed-import',
    count: 1,
    reason: 'The smoke page tries a remote import() that the page policy must refuse.',
  },
  {
    path: '/src/lib/smoke/page-probes.ts',
    rule: 'ipc-address',
    count: 2,
    reason: 'The smoke page counts IPC requests by their address; it sends none of its own.',
  },
]

const TAURI_PACKAGE_PREFIX = '@tauri-apps/'
/** Packages the app may import, besides relative paths. A new one is added here on purpose. */
const APP_PACKAGES: readonly string[] = [
  '@fontsource-variable/jetbrains-mono',
  '@mdit/plugin-alert',
  '@mdit/plugin-tasklist',
  '@shikijs/transformers',
  'dompurify',
  'markdown-it',
  'shiki',
  'svelte',
  'virtua',
]
/** A package name that may wrap the Tauri runtime. */
const TAURI_LIKE = /tauri/iu
const PACKAGE_MANIFEST = '/package.json'
const RELATIVE_SPECIFIER = /^\.{1,2}\//u
const TAURI_NAME = /__TAURI|tauri-apps/iu
// The URL parser drops leading spaces and control characters, so `' ipc://…'` is an IPC address too.
const IPC_ADDRESS = /^[\s\0-\x1f]*ipc:|\/\/ipc\.localhost/iu
const IPC_GLOBAL = 'ipc'
const REQUIRE = 'require'
const GLOBAL_OBJECTS: ReadonlySet<string> = new Set(['window', 'globalThis', 'self'])
const COMMENT_NODES: ReadonlySet<string> = new Set(['Block', 'Comment', 'Line'])
const BINDING_PARENTS: ReadonlySet<string> = new Set([
  'ClassDeclaration',
  'FunctionDeclaration',
  'ImportDefaultSpecifier',
  'ImportNamespaceSpecifier',
  'ImportSpecifier',
  'VariableDeclarator',
])
const SPECIFIER_NODES: ReadonlySet<string> = new Set([
  'ExportSpecifier',
  'ImportDefaultSpecifier',
  'ImportNamespaceSpecifier',
  'ImportSpecifier',
])
/** Nodes that only wrap an expression, for types or grouping. */
const EXPRESSION_WRAPPERS: ReadonlySet<string> = new Set([
  'ParenthesizedExpression',
  'TSAsExpression',
  'TSNonNullExpression',
  'TSSatisfiesExpression',
  'TSTypeAssertion',
])
const SCRIPT_END = '</script'
const ALIAS = /\balias\b|"paths"/u
const MODULE_FILE = /\.(?:ts|mts|cts|js|mjs|cjs)$/u
const COMPONENT_FILE = /\.svelte$/u
const DATA_FILE = /\.(?:css|json|txt)$/u
const SKIPPED_FILE = /\.test\.ts$|\.d\.ts$/u

interface Node {
  readonly type?: unknown
  readonly [key: string]: unknown
}

interface Hit {
  readonly rule: Rule
  readonly at: string
}

const isNode = (value: unknown): value is Node => typeof value === 'object' && value !== null
const isType = (value: unknown, type: string): value is Node => isNode(value) && value.type === type
const isString = (value: unknown): value is Node => isType(value, 'Literal') && typeof value.value === 'string'
/** A package outside the Tauri scope whose name says it may wrap the Tauri runtime. */
const isTauriLikePackage = (name: string): boolean => !name.startsWith(TAURI_PACKAGE_PREFIX) && TAURI_LIKE.test(name)

/** Visits every node with the key it hangs from and its parent; comments are skipped. */
function walk(value: unknown, visit: (node: Node, key: string, parent: Node | undefined) => void): void {
  const seen = new WeakSet<object>()
  const step = (child: unknown, key: string, parent: Node | undefined): void => {
    if (Array.isArray(child)) return child.forEach((item) => step(item, key, parent))
    if (!isNode(child) || seen.has(child) || COMMENT_NODES.has(String(child.type))) return
    seen.add(child)
    visit(child, key, parent)
    for (const [name, grandchild] of Object.entries(child)) if (name !== 'metadata') step(grandchild, name, child)
  }
  step(value, '', undefined)
}

function parseSource(path: string, source: string): Node {
  if (COMPONENT_FILE.test(path)) return parse(source, { modern: true }) as unknown as Node
  if (source.includes(SCRIPT_END)) throw new Error(`${path} contains a closing script tag and cannot be parsed`)
  return parse(`<script lang="ts" module>${source}</script>`, { modern: true }) as unknown as Node
}

/** Every module specifier of a file, `null` for a specifier that is not a literal. */
function specifiers(root: Node): Array<string | null> {
  const found: Array<string | null> = []
  walk(root, (node) => {
    const withSource =
      node.type === 'ImportDeclaration' || node.type === 'ExportAllDeclaration' || node.type === 'ExportNamedDeclaration'
    if (withSource && isString(node.source)) found.push(String(node.source.value))
    if (node.type === 'ImportExpression') found.push(literalText(node.source))
    if (isRequire(node)) found.push(literalText((node.arguments as unknown[])[0]))
  })
  return found
}

/** Rule hits in one parsed file; `boundary` lifts the rules on Tauri package names. */
function hits(root: Node, boundary: boolean): Hit[] {
  const found: Hit[] = []
  const add = (rule: Rule, at: string): void => {
    found.push({ rule, at })
  }
  for (const specifier of specifiers(root)) checkSpecifier(specifier, boundary, add)
  const declared = declaredNames(root)
  walk(root, (node, key, parent) => {
    if (isRequire(node)) add('require', REQUIRE)
    for (const text of names(node)) {
      if (!boundary && TAURI_NAME.test(text)) add('tauri-name', text)
      if (IPC_ADDRESS.test(text)) add('ipc-address', text)
    }
    checkGlobal(node, key, parent, declared, add)
  })
  return found
}

function checkSpecifier(specifier: string | null, boundary: boolean, add: (rule: Rule, at: string) => void): void {
  if (specifier === null) return add('computed-import', '')
  if (RELATIVE_SPECIFIER.test(specifier)) return
  if (boundary && specifier.startsWith(TAURI_PACKAGE_PREFIX)) return
  const known = APP_PACKAGES.some((name) => specifier === name || specifier.startsWith(`${name}/`))
  if (!known) add('package', specifier)
}

function checkGlobal(
  node: Node,
  key: string,
  parent: Node | undefined,
  declared: ReadonlySet<string>,
  add: (rule: Rule, at: string) => void,
): void {
  const object = node.type === 'MemberExpression' ? unwrap(node.object) : undefined
  if (isType(object, 'Identifier') && GLOBAL_OBJECTS.has(String(object.name))) {
    const property = memberName(node)
    if (property === null) add('computed-global', String(object.name))
    else if (property === IPC_GLOBAL) add('ipc-global', property)
  }
  const isReference = node.type === 'Identifier' && !isPropertyName(key, parent)
  if (isReference && node.name === IPC_GLOBAL && !declared.has(IPC_GLOBAL)) add('ipc-global', IPC_GLOBAL)
}

/** Strings, template text, markup text (attribute values among it) and names a node carries. */
function names(node: Node): string[] {
  if (node.type === 'Literal' && typeof node.value === 'string') return [node.value]
  if (node.type === 'Text') return [String(node.data)]
  if (node.type === 'TemplateElement') return [String((node.value as { readonly cooked: unknown }).cooked ?? '')]
  if (node.type === 'Identifier' || node.type === 'PrivateIdentifier') return [String(node.name)]
  return []
}

function declaredNames(root: Node): Set<string> {
  const declared = new Set<string>()
  walk(root, (node, key) => {
    if (node.type === 'Identifier' && key === 'params') declared.add(String(node.name))
    if (!BINDING_PARENTS.has(String(node.type))) return
    for (const bound of [node.id, node.local]) if (isType(bound, 'Identifier')) declared.add(String(bound.name))
  })
  return declared
}

// A property name, or a name in an import or export list, is not a reference to a global.
function isPropertyName(key: string, parent: Node | undefined): boolean {
  if (parent === undefined || SPECIFIER_NODES.has(String(parent.type))) return parent !== undefined
  if (parent.computed === true) return false
  return (parent.type === 'MemberExpression' && key === 'property') || (parent.type === 'Property' && key === 'key')
}

/** The name a member expression reads, or `null` when it is computed from something not a literal. */
function memberName(node: Node): string | null {
  if (node.computed !== true) return isType(node.property, 'Identifier') ? String(node.property.name) : ''
  return literalText(node.property)
}

function literalText(value: unknown): string | null {
  if (isString(value)) return String(value.value)
  if (isType(value, 'TemplateLiteral') && (value.expressions as unknown[]).length === 0) {
    return (value.quasis as Array<{ readonly value: { readonly cooked: string } }>)[0].value.cooked
  }
  return null
}

/** The expression inside type casts, non-null assertions and parentheses. */
function unwrap(value: unknown): unknown {
  return isNode(value) && EXPRESSION_WRAPPERS.has(String(value.type)) ? unwrap(value.expression) : value
}

function isRequire(node: Node): boolean {
  return node.type === 'CallExpression' && isType(node.callee, 'Identifier') && node.callee.name === REQUIRE
}

/** Rule hits of one file that no allowed hit covers. */
function unexpectedHits(path: string, source: string): Hit[] {
  const found = hits(parseSource(path, source), path === BOUNDARY_MODULE)
  return found.filter(({ rule }) => {
    const allowed = ALLOWED_HITS.find((hit) => hit.path === path && hit.rule === rule)
    return allowed === undefined || found.filter((other) => other.rule === rule).length !== allowed.count
  })
}

/** Names a module exports, by kind; re-exports from another module come back as `from`. */
function exportedNames(root: Node): { values: string[]; types: string[]; from: string[] } {
  const exported = { values: [] as string[], types: [] as string[], from: [] as string[] }
  walk(root, (node) => {
    if (node.type === 'ExportAllDeclaration' || (node.type === 'ExportNamedDeclaration' && node.source !== null && node.source !== undefined)) {
      return void exported.from.push(String((node.source as Node).value))
    }
    if (node.type !== 'ExportNamedDeclaration') return
    const declaration = node.declaration as Node | null
    if (declaration === null) {
      for (const specifier of node.specifiers as Node[]) exported.values.push(String((specifier.exported as Node).name))
      return
    }
    const isTypeOnly = String(declaration.type).startsWith('TSType') || declaration.type === 'TSInterfaceDeclaration'
    const target = isTypeOnly ? exported.types : exported.values
    if (declaration.type === 'VariableDeclaration') {
      for (const declarator of declaration.declarations as Node[]) target.push(String((declarator.id as Node).name))
    } else {
      target.push(String((declaration.id as Node).name))
    }
  })
  return exported
}

/** Every value reachable from `value` through own properties, enumerable or not, at any depth. */
function reachableValues(value: unknown, seen = new Set<unknown>()): unknown[] {
  if (seen.has(value)) return []
  seen.add(value)
  if (!isNode(value) && typeof value !== 'function') return [value]
  const children = Reflect.ownKeys(value as object).flatMap((key) => {
    const descriptor = Object.getOwnPropertyDescriptor(value, key)
    return [descriptor?.value, descriptor?.get, descriptor?.set]
  })
  return [value, ...children.flatMap((child) => reachableValues(child, seen))]
}

/** Every value an export holds, and every value it returns or throws when called with no arguments. */
async function handedOut(exports: Record<string, unknown>): Promise<unknown[]> {
  return reachableValues([...Object.values(exports), ...(await callResults(exports))])
}

/** What each exported function returns, once settled, or throws when called with no arguments. */
async function callResults(exports: Record<string, unknown>): Promise<unknown[]> {
  const results: unknown[] = []
  for (const value of Object.values(exports)) {
    if (typeof value !== 'function') continue
    try {
      results.push(await (value as () => unknown)())
    } catch (error) {
      results.push(error)
    }
  }
  return results
}

// Glob options have to be written out: Vite reads them before the module runs.
const allFiles = Object.keys(import.meta.glob('/src/**/*'))
const sources = import.meta.glob<string>(
  ['/src/**/*.{ts,mts,cts,js,mjs,cjs,svelte}', '!/src/**/*.test.ts', '!/src/**/*.d.ts'],
  { query: '?raw', import: 'default', eager: true },
)
const configs = import.meta.glob<string>(['/vite.config.ts', '/svelte.config.js', '/tsconfig*.json', '/package.json'], {
  query: '?raw',
  import: 'default',
  eager: true,
})
const manifest = JSON.parse(configs[PACKAGE_MANIFEST]) as {
  readonly dependencies: Record<string, string>
  readonly devDependencies: Record<string, string>
}

// Hoisted: the IPC module surface test loads the module against these stand-ins.
const invokeSentinel = vi.hoisted(() => vi.fn())
const windowSentinel = vi.hoisted(() => ({ theme: vi.fn(), onThemeChanged: vi.fn() }))
const unlistenSentinel = vi.hoisted(() => vi.fn())
const listenSentinel = vi.hoisted(() => vi.fn(async () => unlistenSentinel))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeSentinel }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => windowSentinel }))
vi.mock('@tauri-apps/api/event', () => ({ listen: listenSentinel }))

describe('Tauri boundary', () => {
  it('finds the modules to check', () => {
    expect(Object.keys(sources)).toEqual(expect.arrayContaining([BOUNDARY_MODULE, '/src/main.ts', '/src/App.svelte']))
  })

  it('knows the type of every file under src', () => {
    const known = (path: string): boolean =>
      SKIPPED_FILE.test(path) || DATA_FILE.test(path) || Object.hasOwn(sources, path)
    expect(allFiles.filter((path) => !known(path))).toEqual([])
    expect(Object.keys(sources).filter((path) => !MODULE_FILE.test(path) && !COMPONENT_FILE.test(path))).toEqual([])
  })

  it('lets only the IPC module import the Tauri packages', () => {
    const importing = Object.entries(sources)
      .filter(([path, source]) => specifiers(parseSource(path, source)).some((s) => s?.startsWith(TAURI_PACKAGE_PREFIX)))
      .map(([path]) => path)
    expect(importing).toEqual([BOUNDARY_MODULE])
  })

  it.each(Object.entries(sources))('%s stays behind the boundary', (path, source) => {
    expect(unexpectedHits(path, source)).toEqual([])
  })

  it('allows each listed hit only where it still occurs', () => {
    for (const { path, rule, count, reason } of ALLOWED_HITS) {
      expect(reason.length).toBeGreaterThan(0)
      const found = hits(parseSource(path, sources[path]), false).filter((hit) => hit.rule === rule)
      expect(found).toHaveLength(count)
    }
  })

  it.each([
    ['a Vite alias', `export default defineConfig({ resolve: { alias: { $lib: '/src/lib' } } })`],
    ['TypeScript paths', '{ "compilerOptions": { "paths": { "$lib/*": ["./src/lib/*"] } } }'],
  ])('reads %s as a path alias', (_case, text) => {
    expect(ALIAS.test(text)).toBe(true)
  })

  it('lists only packages the app depends on', () => {
    const declared = [...Object.keys(manifest.dependencies), ...Object.keys(manifest.devDependencies)]
    expect(APP_PACKAGES.filter((name) => !declared.includes(name))).toEqual([])
    expect(APP_PACKAGES.filter((name) => TAURI_LIKE.test(name))).toEqual([])
  })

  it('depends on no Tauri package outside the Tauri scope', () => {
    expect(Object.keys(manifest.dependencies).filter(isTauriLikePackage)).toEqual([])
  })

  it.each([
    ['a community plugin', 'tauri-plugin-store-api', true],
    ['a scoped wrapper', '@someone/Tauri-bridge', true],
    ['a Tauri package', '@tauri-apps/api', false],
    ['an app package', 'dompurify', false],
  ])('tells whether %s (%s) is a Tauri package outside the scope', (_case, name, expected) => {
    expect(isTauriLikePackage(name)).toBe(expected)
  })

  it('declares no path alias that could rename a package', () => {
    expect(Object.keys(configs)).toEqual(expect.arrayContaining(['/vite.config.ts', '/tsconfig.app.json']))
    const aliasing = Object.entries(configs).filter(([path, text]) => path !== PACKAGE_MANIFEST && ALIAS.test(text))
    expect(aliasing.map(([path]) => path)).toEqual([])
  })
})

describe('boundary rules', () => {
  const check = (source: string, path = '/src/lib/probe.ts'): Rule[] =>
    unexpectedHits(path, source).map(({ rule }) => rule)

  it.each([
    ['a static import', `import { invoke } from '@tauri-apps/api/core'`, 'package'],
    ['a type-only import', `import type { InvokeArgs } from '@tauri-apps/api/core'`, 'package'],
    ['a re-export', `export * from '@tauri-apps/api/core'`, 'package'],
    ['a dynamic import', `const load = () => import('@tauri-apps/api/core')`, 'package'],
    ['a path into node_modules', `const load = () => import('/node_modules/@tauri-apps/api/core.js')`, 'package'],
    ['a path alias', `import { invoke } from '$tauri/core'`, 'package'],
    ['a specifier in a constant', `const SPEC = '@tauri-apps/api/core'`, 'tauri-name'],
    ['a specifier built at run time', `const load = () => import(['@tauri', 'apps'].join('-'))`, 'computed-import'],
    ['a require call', `const core = require('./ipc')`, 'require'],
    ['a global by name', `const t = window.__TAURI__`, 'tauri-name'],
    ['a global by a split name', `const t = globalThis['__TAURI_' + 'INTERNALS__']`, 'tauri-name'],
    ['a global by a key built at run time', `const t = globalThis[['a', 'b'].join('')]`, 'computed-global'],
    ['the IPC global on window', `const ipc2 = window.ipc`, 'ipc-global'],
    ['the IPC global by key', `const ipc2 = self['ipc']`, 'ipc-global'],
    ['the IPC global behind a cast', `const ipc2 = (window as unknown as { ipc: unknown }).ipc`, 'ipc-global'],
    ['a global behind a cast by a computed key', `const t = (globalThis as never)[key]`, 'computed-global'],
    ['an undeclared IPC global', `ipc.postMessage('x')`, 'ipc-global'],
    ['an IPC address', `fetch('ipc://localhost/index_status')`, 'ipc-address'],
    ['an IPC address after a space', `fetch(' ipc://localhost/index_status')`, 'ipc-address'],
    ['an IPC address over HTTP', 'fetch(`http://ipc.localhost/${command}`)', 'ipc-address'],
  ])('flags %s', (_case, source, rule) => {
    expect(check(source)).toContain(rule)
  })

  it.each([
    ['relative imports', `import { invokeCommand } from './ipc'\nimport Page from '../routes/Smoke.svelte'`],
    ['app packages', `import DOMPurify from 'dompurify'\nimport { mount } from 'svelte'\nimport x from 'shiki/core'`],
    ['a declared name that is ipc', `import { ipc } from './x'\nipc.run()`],
    ['an ipc property of another object', `const transport = { ipc: 1 }\ntransport.ipc = 2`],
    ['a literal key on a global object', `const w = window['devicePixelRatio']`],
    ['a comment that names the package', `// the UI never imports @tauri-apps/api here\nexport const x = 1`],
  ])('ignores %s', (_case, source) => {
    expect(check(source)).toEqual([])
  })

  it.each([
    ['an IPC address in an attribute', '<img src="ipc://localhost/get_session" alt="" />', 'ipc-address'],
    ['an IPC address in an attribute with a value', '<a href="http://ipc.localhost/{name}">x</a>', 'ipc-address'],
    [
      'a Tauri global in a head script',
      "<svelte:head><script>window.__TAURI_INTERNALS__.invoke('get_session')</script></svelte:head>",
      'tauri-name',
    ],
    ['a Tauri name in markup text', '<p>__TAURI_INTERNALS__</p>', 'tauri-name'],
  ])('flags %s in markup', (_case, source, rule) => {
    expect(check(source, '/src/lib/Probe.svelte')).toContain(rule)
  })

  it('takes a package the app does not list for a package hit', () => {
    expect(check(`import { Store } from 'tauri-plugin-store-api'`)).toEqual(['package'])
    expect(check(`import x from 'left-pad'`)).toEqual(['package'])
  })

  it('lets the IPC module import the Tauri packages but nothing else outside the app', () => {
    expect(check(`import { invoke } from '@tauri-apps/api/core'`, BOUNDARY_MODULE)).toEqual([])
    expect(check(`import x from '$alias/x'`, BOUNDARY_MODULE)).toEqual(['package'])
  })
})

describe('IPC module surface', () => {
  it('exports exactly the listed names and nothing from another module', () => {
    const exported = exportedNames(parseSource(BOUNDARY_MODULE, sources[BOUNDARY_MODULE]))
    expect(exported.from).toEqual([])
    expect(exported.values.sort()).toEqual([...BOUNDARY_VALUES].sort())
    expect(exported.types.sort()).toEqual([...BOUNDARY_TYPES].sort())
  })

  it('hands out no Tauri function or object at run time', async () => {
    const ipc: Record<string, unknown> = await import('./ipc')
    expect(Object.keys(ipc).sort()).toEqual([...BOUNDARY_VALUES].sort())
    const tauri = new Set<unknown>([
      invokeSentinel,
      windowSentinel,
      windowSentinel.theme,
      windowSentinel.onThemeChanged,
      listenSentinel,
      unlistenSentinel,
    ])
    expect((await handedOut(ipc)).filter((value) => tauri.has(value))).toEqual([])
    expect(listenSentinel).toHaveBeenCalled()
  })

  it('finds a Tauri value hung deep, on a prototype, as a getter or handed out by a call', async () => {
    class Holder {}
    Object.defineProperty(Holder.prototype, 'hidden', { value: invokeSentinel })
    const deep = { transport: { inner: { invokeSentinel } } }
    const lazy = Object.defineProperty({}, 'transport', { get: invokeSentinel })
    expect(reachableValues(Holder)).toContain(invokeSentinel)
    expect(reachableValues(deep)).toContain(invokeSentinel)
    expect(reachableValues(lazy)).toContain(invokeSentinel)
    expect(await handedOut({ give: () => invokeSentinel })).toContain(invokeSentinel)
    expect(await callResults({ give: () => invokeSentinel, rejects: async () => Promise.reject(windowSentinel) })).toEqual([
      invokeSentinel,
      windowSentinel,
    ])
  })
})
