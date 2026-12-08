import { parse } from 'svelte/compiler'
import { describe, expect, it } from 'vitest'

// Every component of the app, as source text.
const components = import.meta.glob<string>('/src/**/*.svelte', {
  query: '?raw',
  import: 'default',
  eager: true,
})

// Attributes whose value is shown to or read out to the user.
const VISIBLE_ATTRIBUTES = new Set([
  'alt',
  'aria-description',
  'aria-label',
  'aria-placeholder',
  'aria-roledescription',
  'aria-valuetext',
  'label',
  'placeholder',
  'title',
])

const LETTER = /\p{L}/u

interface Node {
  readonly type?: unknown
  readonly [key: string]: unknown
}

const isNode = (value: unknown): value is Node => typeof value === 'object' && value !== null

/** Literal text in the markup of a component: text nodes, visible attributes, string-only tags. */
function findLiteralText(source: string): string[] {
  const found: string[] = []
  const seen = new WeakSet<object>()

  const visit = (value: unknown): void => {
    if (Array.isArray(value)) return value.forEach(visit)
    if (!isNode(value) || seen.has(value)) return
    seen.add(value)
    switch (value.type) {
      case 'Text':
        if (typeof value.data === 'string' && LETTER.test(value.data)) found.push(value.data.trim())
        return
      case 'ExpressionTag':
        if (isNode(value.expression) && isLiteralText(value.expression)) found.push(String(value.expression.raw))
        return
      case 'Attribute':
        if (typeof value.name === 'string' && VISIBLE_ATTRIBUTES.has(value.name.toLowerCase())) visit(value.value)
        return
      default:
        Object.entries(value).forEach(([key, child]) => key !== 'metadata' && visit(child))
    }
  }

  visit(parse(source, { modern: true }).fragment)
  return found
}

function isLiteralText(expression: Node): boolean {
  if (expression.type === 'Literal') return typeof expression.value === 'string' && LETTER.test(expression.value)
  return expression.type === 'TemplateLiteral'
}

describe('literal text detection', () => {
  it.each([
    ['a text node', '<p>Loading sessions</p>'],
    ['a visible attribute', '<input placeholder="Search" />'],
    ['an aria label', '<button aria-label="Close">x</button>'],
    ['a string expression', `<p>{'Loading'}</p>`],
    ['a template literal', '<p>{`Loading`}</p>'],
    ['text inside a block', '{#if ok}<span>Done</span>{/if}'],
    ['text inside a snippet', '{#snippet row()}<td>Name</td>{/snippet}'],
    ['a document title', '<svelte:head><title>AIPDX</title></svelte:head>'],
  ])('flags %s', (_case, source) => {
    expect(findLiteralText(source)).not.toEqual([])
  })

  it.each([
    ['dictionary lookups', `<script>import { t } from './m'</script><p>{t('route.days')}</p>`],
    ['attributes that are not shown', '<div class="pane" id="main" data-state="open"></div>'],
    ['punctuation and numbers', '<span>· — 42 / →</span>'],
    ['scripts and styles', '<script>const label = "Days"</script><style>p::after { content: "x"; }</style>'],
  ])('ignores %s', (_case, source) => {
    expect(findLiteralText(source)).toEqual([])
  })
})

describe('components', () => {
  it('finds the components to check', () => {
    expect(Object.keys(components)).toContain('/src/App.svelte')
  })

  it.each(Object.entries(components))('%s has no literal UI text', (_path, source) => {
    expect(findLiteralText(source)).toEqual([])
  })
})
