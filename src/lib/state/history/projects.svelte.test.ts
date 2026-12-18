import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { ProjectListRequest } from '../../gen/ProjectListRequest'
import type { ProjectSummary } from '../../gen/ProjectSummary'
import { BACKEND_ERROR_KINDS, IpcError } from '../../ipc'
import { ProjectTreeStore } from './projects.svelte'
import type { LoadState } from './source'
import { ALL_KEY, UNKNOWN_ROOT_KEY } from './tree'

// The IPC module as the store sees it: the real error type and kinds, mocked calls.
const ipc = vi.hoisted(() => ({ listProjects: vi.fn(), listSessions: vi.fn(), getSession: vi.fn() }))
vi.mock('../../ipc', async (importOriginal) => ({ ...(await importOriginal<typeof import('../../ipc')>()), ...ipc }))

const ROOT_A = { id: 1, display_path: '/synthetic/root-a' }
const ROOT_B = { id: 2, display_path: '/synthetic/root-b' }

interface Deferred<T> {
  readonly promise: Promise<T>
  resolve(value: T): void
  reject(error: unknown): void
}

function deferred<T>(): Deferred<T> {
  let resolve: (value: T) => void = () => {}
  let reject: (error: unknown) => void = () => {}
  const promise = new Promise<T>((done, fail) => {
    resolve = done
    reject = fail
  })
  return { promise, resolve, reject }
}

/** Lets every pending promise reaction run; no timers involved. */
async function flush(): Promise<void> {
  for (let turn = 0; turn < 10; turn += 1) await Promise.resolve()
}

function row(id: number, root = ROOT_A): ProjectSummary {
  return { id, cwd: `/synthetic/p${id}`, display_name: `p${id}`, root, session_count: 1, last_ts: null, source_gone_count: 0 }
}

/** Every call waits for an answer the test gives. */
let calls: Array<{ request: ProjectListRequest; answer: Deferred<ProjectSummary[]> }>

beforeEach(() => {
  calls = []
  ipc.listProjects.mockImplementation((request: ProjectListRequest) => {
    const answer = deferred<ProjectSummary[]>()
    calls.push({ request, answer })
    return answer.promise
  })
})

async function loaded(rows: ProjectSummary[]): Promise<ProjectTreeStore> {
  const store = new ProjectTreeStore()
  store.reload()
  calls[0].answer.resolve(rows)
  await flush()
  return store
}

describe('ProjectTreeStore loading', () => {
  it('asks for nothing until reload, then for the projects of every root', () => {
    const store = new ProjectTreeStore()
    expect(store.load).toEqual({ kind: 'idle' })
    expect(ipc.listProjects).not.toHaveBeenCalled()
    store.reload()
    expect(calls.map((call) => call.request)).toEqual([{ root_id: null }])
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it('keeps the rows as the backend sent them and builds the tree from them', async () => {
    const rows = [row(2, ROOT_B), row(1, ROOT_A)]
    const store = await loaded(rows)
    expect(store.rows).toBe(rows)
    expect(store.load).toEqual({ kind: 'ready' })
    expect(store.nodes.map((node) => node.key)).toEqual([ALL_KEY, 'r:2', 'r:1'])
  })

  it('reads from a source given to it in place of the IPC module', async () => {
    const source = { listProjects: vi.fn(async () => [row(1)]), listSessions: vi.fn(), getSession: vi.fn() }
    const store = new ProjectTreeStore(source)
    store.reload()
    await flush()
    expect(store.rows).toEqual([row(1)])
    expect(ipc.listProjects).not.toHaveBeenCalled()
  })

  it('keeps the rows while a new load is on its way and replaces them when it comes', async () => {
    const store = await loaded([row(1), row(2)])
    store.reload()
    expect(store.rows).toEqual([row(1), row(2)])
    calls[1].answer.resolve([row(3)])
    await flush()
    expect(store.rows).toEqual([row(3)])
  })

  it('drops the answer to an earlier load, even when it comes last', async () => {
    const store = new ProjectTreeStore()
    store.reload()
    store.reload()
    calls[1].answer.resolve([row(2)])
    await flush()
    calls[0].answer.resolve([row(1)])
    await flush()
    expect(store.rows).toEqual([row(2)])
    expect(store.load).toEqual({ kind: 'ready' })
  })

  it('drops a failure of an earlier load', async () => {
    const store = new ProjectTreeStore()
    store.reload()
    store.reload()
    calls[0].answer.reject(new IpcError('list_projects', 'index.busy'))
    await flush()
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it.each(BACKEND_ERROR_KINDS.filter((kind) => kind !== 'index.unavailable'))(
    'keeps the kind %s of a failed load and the rows it had',
    async (kind) => {
      const store = await loaded([row(1)])
      store.reload()
      calls[1].answer.reject(new IpcError('list_projects', kind))
      await flush()
      expect(store.load).toEqual({ kind: 'error', error: kind })
      expect(store.rows).toEqual([row(1)])
    },
  )

  it.each([
    ['an Error whose message is a kind', new Error('index.corrupt')],
    ['a plain object with a kind', { kind: 'index.corrupt' }],
    ['a string', 'index.corrupt'],
  ])('gives unknown for a load that fails with %s', async (_, error) => {
    const store = new ProjectTreeStore()
    store.reload()
    calls[0].answer.reject(error)
    await flush()
    expect(store.load).toEqual({ kind: 'error', error: 'unknown' })
  })

  it('stays loading while the index is still opening, and loads on the next call', async () => {
    const store = new ProjectTreeStore()
    store.reload()
    calls[0].answer.reject(new IpcError('list_projects', 'index.unavailable'))
    await flush()
    expect(store.load).toEqual({ kind: 'loading' })
    store.reload()
    calls[1].answer.resolve([row(4)])
    await flush()
    expect(store.load).toEqual({ kind: 'ready' })
    expect(store.rows).toEqual([row(4)])
  })

  it('loads again after a failure', async () => {
    const store = new ProjectTreeStore()
    store.reload()
    calls[0].answer.reject(new IpcError('list_projects', 'index.busy'))
    await flush()
    store.reload()
    calls[1].answer.resolve([row(1)])
    await flush()
    expect(store.load).toEqual({ kind: 'ready' })
  })
})

describe('ProjectTreeStore refresh', () => {
  it('loads again when nothing is on its way', async () => {
    const store = await loaded([row(1)])
    expect(store.refresh()).toBe(true)
    expect(calls).toHaveLength(2)
  })

  it('does nothing while a load is on its way, and asks again while the index is still opening', async () => {
    const store = new ProjectTreeStore()
    store.reload()
    expect(store.refresh()).toBe(false)
    calls[0].answer.reject(new IpcError('list_projects', 'index.unavailable'))
    await flush()
    expect(store.refresh()).toBe(true)
    for (let turn = 0; turn < REFRESH_CALLS; turn += 1) expect(store.refresh()).toBe(false)
    expect(calls).toHaveLength(2)
    calls[1].answer.resolve([row(1)])
    await flush()
    expect(store.load).toEqual({ kind: 'ready' })
  })

  it('loads again after a failure and from the first state', async () => {
    const store = new ProjectTreeStore()
    expect(store.refresh()).toBe(true)
    calls[0].answer.reject(new IpcError('list_projects', 'index.busy'))
    await flush()
    expect(store.refresh()).toBe(true)
    expect(calls).toHaveLength(2)
  })
})

describe('ProjectTreeStore select', () => {
  it('chooses the node of every session at first', () => {
    expect(new ProjectTreeStore().selectedKey).toBe(ALL_KEY)
  })

  it.each([
    [ALL_KEY, { kind: 'all' }],
    ['r:2', { kind: 'root', rootId: 2 }],
    ['p:3:1', { kind: 'project', projectId: 3, rootId: 1 }],
    ['p:5:-', { kind: 'project', projectId: 5, rootId: null }],
  ])('gives the scope of %s and chooses it', async (key, scope) => {
    const store = await loaded([row(3, ROOT_A), row(4, ROOT_B), { ...row(5), root: null }])
    expect(store.select(key)).toEqual(scope)
    expect(store.selectedKey).toBe(key)
  })

  it.each([UNKNOWN_ROOT_KEY, 'p:9:1', ''])('gives null for %j and keeps the choice', async (key) => {
    const store = await loaded([row(3, ROOT_A), row(4, ROOT_B), { ...row(5), root: null }])
    store.select('p:3:1')
    expect(store.select(key)).toBeNull()
    expect(store.selectedKey).toBe('p:3:1')
  })

  it('keeps the choice when a load no longer has its node', async () => {
    const store = await loaded([row(3)])
    store.select('p:3:1')
    store.reload()
    calls[1].answer.resolve([row(4)])
    await flush()
    expect(store.selectedKey).toBe('p:3:1')
  })
})

describe('ProjectTreeStore against a model', () => {
  it('agrees over random runs of loads, refreshes, choices, answers and failures', async () => {
    const random = xorshift(MODEL_SEED)
    for (let run = 0; run < MODEL_RUNS; run += 1) {
      calls = []
      const store = new ProjectTreeStore()
      const model = new TreeModel()
      const steps = MODEL_MIN_STEPS + Math.floor(random() * MODEL_EXTRA_STEPS)
      for (let step = 0; step < steps; step += 1) {
        await randomStep(random, store, model)
        const where = `run ${run} step ${step}`
        expect(calls.length, where).toBe(model.requests)
        expect(store.rows.map((shown) => shown.id), where).toEqual(model.rows)
        expect(store.load, where).toEqual(model.load)
        expect(store.selectedKey, where).toBe(model.selected)
      }
    }
  })
})

// How often a test refreshes while a load is on its way.
const REFRESH_CALLS = 1000
const MODEL_SEED = 0x51c3_9a07
const MODEL_RUNS = 2000
const MODEL_MIN_STEPS = 3
const MODEL_EXTRA_STEPS = 12
const MODEL_KINDS = ['index.busy', 'index.unavailable', 'query.invalid_argument'] as const

function xorshift(seed: number): () => number {
  let state = seed
  return () => {
    state ^= state << 13
    state ^= state >>> 17
    state ^= state << 5
    return (state >>> 0) / 2 ** 32
  }
}

/**
 * The design's rules, kept apart from the store: only the answer to the latest call counts; a
 * refresh is a call unless a call is on its way; the index still opening leaves the state loading
 * with no call on its way; a choice holds when the latest rows give a node that lists sessions
 * under its key.
 */
class TreeModel {
  requests = 0
  latest = -1
  rows: number[] = []
  load: LoadState = { kind: 'idle' }
  selected = ALL_KEY
  waiting = false

  call(): void {
    this.latest = this.requests
    this.requests += 1
    this.waiting = false
    this.load = { kind: 'loading' }
  }

  answer(index: number, ids: number[]): void {
    if (index !== this.latest) return
    this.rows = ids
    this.load = { kind: 'ready' }
  }

  fail(index: number, kind: (typeof MODEL_KINDS)[number]): void {
    if (index !== this.latest) return
    this.waiting = kind === 'index.unavailable'
    this.load = this.waiting ? { kind: 'loading' } : { kind: 'error', error: kind }
  }

  choose(id: number): void {
    if (this.rows.includes(id)) this.selected = `p:${id}:1`
  }
}

const settled = new WeakSet<object>()

function isLoading(load: LoadState): boolean {
  return load.kind === 'loading'
}

async function randomStep(random: () => number, store: ProjectTreeStore, model: TreeModel): Promise<void> {
  const roll = random()
  const pick = (count: number): number => Math.floor(random() * count)
  if (roll < 0.2) {
    store.reload()
    model.call()
  } else if (roll < 0.35) {
    const expected = !isLoading(model.load) || model.waiting
    expect(store.refresh()).toBe(expected)
    if (expected) model.call()
  } else if (roll < 0.45) {
    const id = pick(4)
    store.select(`p:${id}:1`)
    model.choose(id)
  } else {
    const open = calls.flatMap((call, index) => (settled.has(call) ? [] : [index]))
    if (open.length === 0) return
    const index = open[pick(open.length)]
    settled.add(calls[index])
    if (roll < 0.8) {
      const ids = [...new Set(Array.from({ length: pick(4) }, () => pick(4)))]
      calls[index].answer.resolve(ids.map((id) => row(id)))
      model.answer(index, ids)
    } else {
      const kind = MODEL_KINDS[pick(MODEL_KINDS.length)]
      calls[index].answer.reject(new IpcError('list_projects', kind))
      model.fail(index, kind)
    }
    await flush()
  }
}
