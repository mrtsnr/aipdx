import { describe, expect, it } from 'vitest'
import type { ProjectSummary } from '../../gen/ProjectSummary'
import type { RootRef } from '../../gen/RootRef'
import { ALL_KEY, UNKNOWN_ROOT_KEY, buildTree, findNode, type ProjectNode, type TreeNode } from './tree'

const ROOT_A: RootRef = { id: 1, display_path: '/synthetic/home/.claude' }
const ROOT_B: RootRef = { id: 2, display_path: '/synthetic/home/.config/claude' }
const ROOT_C: RootRef = { id: 7, display_path: '/synthetic/other' }

function row(id: number, root: RootRef | null, extra: Partial<ProjectSummary> = {}): ProjectSummary {
  return {
    id,
    cwd: `/synthetic/work/p${id}`,
    display_name: `p${id}`,
    root,
    session_count: id,
    last_ts: 1_700_000_000_000 - id,
    source_gone_count: 0,
    ...extra,
  }
}

/** The tree as kinds and keys, children nested, so a whole tree compares in one line. */
function shape(nodes: readonly TreeNode[]): unknown[] {
  return nodes.map((node) => ('children' in node ? [node.key, shape(node.children)] : node.key))
}

function projects(nodes: readonly TreeNode[]): ProjectNode[] {
  return nodes.flatMap((node) => ('children' in node ? [...node.children] : node.kind === 'project' ? [node] : []))
}

function deepFreeze<T>(value: T): T {
  if (typeof value === 'object' && value !== null) {
    for (const inner of Object.values(value)) deepFreeze(inner)
    Object.freeze(value)
  }
  return value
}

describe('buildTree', () => {
  it('gives only the node of every session for no rows', () => {
    expect(buildTree([])).toEqual([{ kind: 'all', key: ALL_KEY, scope: { kind: 'all' } }])
  })

  it('lists the projects of a single root right after the node of every session, with no root node', () => {
    const tree = buildTree([row(3, ROOT_A), row(1, ROOT_A), row(2, ROOT_A)])
    expect(shape(tree)).toEqual([ALL_KEY, 'p:3:1', 'p:1:1', 'p:2:1'])
    expect(tree.some((node) => node.kind === 'root')).toBe(false)
  })

  it('gives a node per root when the rows name two roots, each holding only its own rows in their order', () => {
    const tree = buildTree([row(5, ROOT_B), row(4, ROOT_A), row(3, ROOT_B), row(2, ROOT_A), row(1, ROOT_B)])
    expect(shape(tree)).toEqual([ALL_KEY, ['r:2', ['p:5:2', 'p:3:2', 'p:1:2']], ['r:1', ['p:4:1', 'p:2:1']]])
  })

  it('orders the root nodes by where each root first appears', () => {
    const tree = buildTree([row(1, ROOT_C), row(2, ROOT_A), row(3, ROOT_B), row(4, ROOT_C)])
    expect(shape(tree).slice(1).map((node) => (node as unknown[])[0])).toEqual(['r:7', 'r:1', 'r:2'])
  })

  it('puts rows without a root in their own node after the roots when there are two roots', () => {
    const tree = buildTree([row(1, null), row(2, ROOT_A), row(3, null), row(4, ROOT_B)])
    expect(shape(tree)).toEqual([ALL_KEY, ['r:1', ['p:2:1']], ['r:2', ['p:4:2']], [UNKNOWN_ROOT_KEY, ['p:1:-', 'p:3:-']]])
    expect(findNode(tree, UNKNOWN_ROOT_KEY)).toMatchObject({ kind: 'unknownRoot', scope: null })
  })

  it('keeps rows without a root in the flat list when there is one root', () => {
    expect(shape(buildTree([row(1, null), row(2, ROOT_A), row(3, null)]))).toEqual([ALL_KEY, 'p:1:-', 'p:2:1', 'p:3:-'])
  })

  it('keeps rows without a root when no row has a root', () => {
    expect(shape(buildTree([row(1, null), row(2, null)]))).toEqual([ALL_KEY, 'p:1:-', 'p:2:-'])
  })

  it('gives the rows of one project under two roots two nodes with different keys', () => {
    const tree = buildTree([row(9, ROOT_A), row(9, ROOT_B), row(9, null)])
    expect(shape(tree)).toEqual([ALL_KEY, ['r:1', ['p:9:1']], ['r:2', ['p:9:2']], [UNKNOWN_ROOT_KEY, ['p:9:-']]])
    expect(projects(tree).map((node) => node.scope)).toEqual([
      { kind: 'project', projectId: 9, rootId: 1 },
      { kind: 'project', projectId: 9, rootId: 2 },
      { kind: 'project', projectId: 9, rootId: null },
    ])
  })

  it('leaves out a row whose key repeats an earlier one, so keys stay unique', () => {
    const tree = buildTree([row(1, ROOT_A, { session_count: 4 }), row(1, ROOT_A, { session_count: 99 }), row(2, null), row(2, null)])
    expect(shape(tree)).toEqual([ALL_KEY, 'p:1:1', 'p:2:-'])
    expect(projects(tree)[0].row.session_count).toBe(4)
  })

  it('gives each node the scope of the sessions it lists', () => {
    const tree = buildTree([row(4, ROOT_A), row(5, ROOT_B), row(6, null)])
    expect(findNode(tree, ALL_KEY)?.scope).toEqual({ kind: 'all' })
    expect(findNode(tree, 'r:2')?.scope).toEqual({ kind: 'root', rootId: 2 })
    expect(findNode(tree, 'p:4:1')?.scope).toEqual({ kind: 'project', projectId: 4, rootId: 1 })
    expect(findNode(tree, 'p:6:-')?.scope).toEqual({ kind: 'project', projectId: 6, rootId: null })
  })

  it('carries the root of a root node and the row of a project node as given', () => {
    const rows = [row(4, ROOT_A), row(5, ROOT_B)]
    const tree = buildTree(rows)
    expect(findNode(tree, 'r:1')).toMatchObject({ kind: 'root', root: ROOT_A })
    expect((findNode(tree, 'p:5:2') as ProjectNode).row).toBe(rows[1])
  })

  it('keeps two projects with the same name apart and gives both the part before the last of their directory', () => {
    const tree = buildTree([
      row(1, ROOT_A, { display_name: 'app', cwd: '/synthetic/work/app' }),
      row(2, ROOT_A, { display_name: 'app', cwd: '/synthetic/play/app' }),
      row(3, ROOT_A, { display_name: 'notes', cwd: '/synthetic/work/notes' }),
    ])
    expect(projects(tree).map((node) => [node.key, node.row.display_name, node.hint])).toEqual([
      ['p:1:1', 'app', 'work'],
      ['p:2:1', 'app', 'play'],
      ['p:3:1', 'notes', null],
    ])
  })

  it('compares names within a group only', () => {
    const tree = buildTree([
      row(1, ROOT_A, { display_name: 'app', cwd: '/synthetic/work/app' }),
      row(2, ROOT_B, { display_name: 'app', cwd: '/synthetic/play/app' }),
    ])
    expect(projects(tree).map((node) => node.hint)).toEqual([null, null])
  })

  it.each([
    ['backslashes and a drive', 'C:\\Users\\synthetic\\app', 'synthetic'],
    ['doubled and trailing separators', '//synthetic//work//app//', 'work'],
    ['a single part', '/app', null],
    ['no part at all', '/', null],
    ['an empty directory', '', null],
  ])('takes the hint from a directory with %s', (_, cwd, hint) => {
    const tree = buildTree([row(1, ROOT_A, { display_name: 'app', cwd }), row(2, ROOT_A, { display_name: 'app' })])
    expect(projects(tree)[0].hint).toBe(hint)
  })

  it('compares names exactly: case, spaces and empty names count as written', () => {
    const names = ['App', 'app', ' app', 'app ', '', '']
    const tree = buildTree(names.map((display_name, index) => row(index + 1, ROOT_A, { display_name })))
    expect(projects(tree).map((node) => node.hint === null)).toEqual([true, true, true, true, false, false])
  })

  it('passes long, empty and padded names and paths through unchanged', () => {
    const long = 'x'.repeat(5000)
    const rows = [
      row(1, { id: 1, display_path: `  ${long}  ` }, { display_name: `  ${long}  `, cwd: ` /a/${long} ` }),
      row(2, { id: 2, display_path: '' }, { display_name: '', cwd: '' }),
    ]
    const tree = buildTree(rows)
    expect(findNode(tree, 'r:1')).toMatchObject({ root: { display_path: `  ${long}  ` } })
    expect(findNode(tree, 'r:2')).toMatchObject({ root: { display_path: '' } })
    expect(projects(tree).map((node) => node.row)).toEqual(rows)
  })

  it('keeps rows without a time where the backend put them', () => {
    const rows = [row(1, ROOT_A, { last_ts: 5 }), row(2, ROOT_A, { last_ts: null }), row(3, ROOT_A, { last_ts: 9 })]
    expect(shape(buildTree(rows))).toEqual([ALL_KEY, 'p:1:1', 'p:2:1', 'p:3:1'])
  })

  it('does not reorder rows by name, count or time', () => {
    const rows = [
      row(1, ROOT_A, { display_name: 'zeta', session_count: 1, last_ts: 1 }),
      row(2, ROOT_A, { display_name: 'alpha', session_count: 9, last_ts: 9 }),
      row(3, ROOT_A, { display_name: 'Beta', session_count: 5, last_ts: null }),
    ]
    expect(projects(buildTree(rows)).map((node) => node.row.display_name)).toEqual(['zeta', 'alpha', 'Beta'])
  })

  it('leaves its input as it was and gives the same tree for the same rows', () => {
    const rows = deepFreeze([row(3, ROOT_B), row(1, null), row(2, ROOT_A, { display_name: 'p3', cwd: '/x/y/p3' })])
    const copy = structuredClone(rows)
    const first = buildTree(rows)
    expect(rows).toEqual(copy)
    expect(buildTree(copy)).toEqual(first)
  })

  it('hands out frozen nodes', () => {
    const tree = buildTree([row(1, ROOT_A), row(2, ROOT_B)])
    expect(Object.isFrozen(tree)).toBe(true)
    for (const node of tree) {
      expect(Object.isFrozen(node)).toBe(true)
      expect(Object.isFrozen(node.scope ?? {})).toBe(true)
      if ('children' in node) expect([node.children, ...node.children].every(Object.isFrozen)).toBe(true)
    }
  })

  it('builds 5,000 rows under two roots with every key unique', () => {
    const rows = Array.from({ length: 5000 }, (_, index) => row(index >> 1, index % 2 === 0 ? ROOT_A : ROOT_B))
    const tree = buildTree(rows)
    const keys = [...tree.map((node) => node.key), ...projects(tree).map((node) => node.key)]
    expect(new Set(keys).size).toBe(keys.length)
    expect(projects(tree)).toHaveLength(5000)
  })
})

describe('findNode', () => {
  const tree = buildTree([row(1, ROOT_A), row(2, ROOT_B), row(3, null)])

  it.each([ALL_KEY, 'r:1', 'r:2', UNKNOWN_ROOT_KEY, 'p:1:1', 'p:2:2', 'p:3:-'])('finds the node %s', (key) => {
    expect(findNode(tree, key)?.key).toBe(key)
  })

  it.each(['p:1:2', 'r:3', '', 'constructor', '__proto__'])('gives null for the key %j', (key) => {
    expect(findNode(tree, key)).toBeNull()
  })
})
