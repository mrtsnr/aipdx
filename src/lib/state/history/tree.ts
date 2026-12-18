/**
 * The project tree of the history view, built from the rows of the project list. Pure: the rows
 * are read and never changed, their order is kept, and the same rows always give the same tree.
 * Names are compared as they are, with no locale and no trimming.
 */

import type { ProjectSummary } from '../../gen/ProjectSummary'
import type { RootRef } from '../../gen/RootRef'
import type { ShownText } from '../../gen/ShownText'

/** Which sessions the session list shows. */
export type ListScope =
  | { readonly kind: 'all' }
  | { readonly kind: 'root'; readonly rootId: number }
  | { readonly kind: 'project'; readonly projectId: number; readonly rootId: number | null }

/** The node of every session, always first. */
export interface AllNode {
  readonly kind: 'all'
  readonly key: typeof ALL_KEY
  readonly scope: ListScope
}

/** A project row: one project under one root. */
export interface ProjectNode {
  readonly kind: 'project'
  readonly key: string
  readonly row: ProjectSummary
  /**
   * The second-to-last part of the working directory when another project of the same group
   * has the same name; `null` otherwise, or when the directory has fewer than two parts.
   */
  readonly hint: ShownText | null
  readonly scope: ListScope
}

/** A transcript root and its project rows; there are root nodes only when the rows name two or more roots. */
export interface RootNode {
  readonly kind: 'root'
  readonly key: string
  readonly root: RootRef
  readonly scope: ListScope
  readonly children: readonly ProjectNode[]
}

/** The rows whose root is not known, beside the root nodes; it lists no sessions of its own. */
export interface UnknownRootNode {
  readonly kind: 'unknownRoot'
  readonly key: typeof UNKNOWN_ROOT_KEY
  readonly scope: null
  readonly children: readonly ProjectNode[]
}

export type TreeNode = AllNode | ProjectNode | RootNode | UnknownRootNode

export const ALL_KEY = 'all'
export const UNKNOWN_ROOT_KEY = 'r:-'

const ALL_NODE: AllNode = Object.freeze({ kind: 'all', key: ALL_KEY, scope: Object.freeze({ kind: 'all' }) })
const NO_ROOT = '-'
const PATH_SEPARATORS = /[/\\]/
// Root nodes appear only when the rows name at least this many roots.
const ROOTS_FOR_ROOT_NODES = 2
// A hint is the part this far from the end of the working directory: the one before the last.
const HINT_PART_FROM_END = 2

/**
 * The tree for `rows`, in their order: the node of every session, then either the project rows
 * (fewer than two roots) or a node per root in the order the roots first appear, followed by the
 * node of the rows without a root when there are any. A row whose key repeats an earlier row's,
 * which the backend never sends, is left out, so no two nodes share a key.
 */
export function buildTree(rows: readonly ProjectSummary[]): readonly TreeNode[] {
  const seen = new Set<string>()
  const kept = rows.filter((row) => {
    const key = projectKey(row)
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
  const roots = new Map<number, RootRef>()
  for (const row of kept) if (row.root !== null && !roots.has(row.root.id)) roots.set(row.root.id, row.root)
  if (roots.size < ROOTS_FOR_ROOT_NODES) return Object.freeze([ALL_NODE, ...projectNodes(kept)])
  const nodes: TreeNode[] = [ALL_NODE]
  for (const root of roots.values()) {
    const children = projectNodes(kept.filter((row) => row.root?.id === root.id))
    nodes.push(Object.freeze({ kind: 'root', key: `r:${root.id}`, root, scope: rootScope(root.id), children }))
  }
  const unknown = kept.filter((row) => row.root === null)
  if (unknown.length > 0) {
    nodes.push(Object.freeze({ kind: 'unknownRoot', key: UNKNOWN_ROOT_KEY, scope: null, children: projectNodes(unknown) }))
  }
  return Object.freeze(nodes)
}

/** The node with `key` at any depth of `nodes`; `null` when there is none. */
export function findNode(nodes: readonly TreeNode[], key: string): TreeNode | null {
  for (const node of nodes) {
    if (node.key === key) return node
    const child = 'children' in node ? node.children.find((project) => project.key === key) : undefined
    if (child !== undefined) return child
  }
  return null
}

function projectKey(row: ProjectSummary): string {
  return `p:${row.id}:${row.root?.id ?? NO_ROOT}`
}

function rootScope(rootId: number): ListScope {
  return Object.freeze({ kind: 'root', rootId })
}

// The project nodes of one group; names that occur more than once in it get a hint.
function projectNodes(rows: readonly ProjectSummary[]): readonly ProjectNode[] {
  const names = new Map<ShownText, number>()
  for (const row of rows) names.set(row.display_name, (names.get(row.display_name) ?? 0) + 1)
  const nodes = rows.map(
    (row): ProjectNode =>
      Object.freeze({
        kind: 'project',
        key: projectKey(row),
        row,
        hint: (names.get(row.display_name) ?? 0) > 1 ? parentPart(row.cwd) : null,
        scope: Object.freeze({ kind: 'project', projectId: row.id, rootId: row.root?.id ?? null }),
      }),
  )
  return Object.freeze(nodes)
}

// The part of a path before its last part; `/` and `\` separate parts and empty parts are skipped.
function parentPart(path: ShownText): ShownText | null {
  const parts = path.split(PATH_SEPARATORS).filter((part) => part !== '')
  return parts.length >= HINT_PART_FROM_END ? parts[parts.length - HINT_PART_FROM_END] : null
}
