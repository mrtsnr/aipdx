import { beforeEach, describe, expect, expectTypeOf, it, vi } from 'vitest'
import type { IndexPhase } from './gen/IndexPhase'
import type { IndexProgress } from './gen/IndexProgress'
import type { ProjectListRequest } from './gen/ProjectListRequest'
import type { SessionListRequest } from './gen/SessionListRequest'
import type { SessionRequest } from './gen/SessionRequest'
import type { SmokeInfo } from './gen/SmokeInfo'

// Hoisted so every fresh copy of the module under test sees the same mocks.
const invokeMock = vi.hoisted(() => vi.fn())
const currentWindow = vi.hoisted(() => ({ theme: vi.fn(), onThemeChanged: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => currentWindow }))
const listenMock = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/event', () => ({ listen: listenMock }))

const SECRET = 'transcript text that must not travel'

// Fresh module per test so the in-memory report list starts empty.
const loadIpc = async () => {
  vi.resetModules()
  return import('./ipc')
}

/** Every value reachable from `root` through own properties, enumerable or not, symbols included. */
function reachableValues(root: unknown): unknown[] {
  const found: unknown[] = []
  const pending: unknown[] = [root]
  const seen = new Set<unknown>()
  while (pending.length > 0) {
    const value = pending.pop()
    if ((typeof value !== 'object' && typeof value !== 'function') || value === null || seen.has(value)) continue
    seen.add(value)
    for (const key of Reflect.ownKeys(value)) {
      const descriptor = Reflect.getOwnPropertyDescriptor(value, key)
      const child: unknown = descriptor !== undefined && 'value' in descriptor ? descriptor.value : undefined
      found.push(child)
      pending.push(child)
    }
  }
  return found
}


describe('invokeCommand', () => {
  beforeEach(() => {
    invokeMock.mockReset()
  })

  it('passes the command and arguments through and returns the result', async () => {
    const { invokeCommand } = await loadIpc()
    invokeMock.mockResolvedValueOnce({ ok: 1 })
    await expect(invokeCommand('list_projects', { root: 'a' })).resolves.toEqual({ ok: 1 })
    expect(invokeMock).toHaveBeenCalledWith('list_projects', { root: 'a' })
  })

  it('keeps the kind of a backend error and drops its message', async () => {
    const { invokeCommand, IpcError } = await loadIpc()
    invokeMock.mockRejectedValueOnce({ kind: 'not_found', message: SECRET })
    const error = await invokeCommand('get_session').catch((e: unknown) => e)
    expect(error).toBeInstanceOf(IpcError)
    expect(error).toMatchObject({ command: 'get_session', kind: 'not_found' })
    expect(JSON.stringify(error)).not.toContain(SECRET)
    expect(String(error)).not.toContain(SECRET)
  })

  it.each([
    ['a backend error object', { kind: 'not_found', message: SECRET, detail: { path: SECRET } }],
    ['an Error with a cause', Object.assign(new Error(SECRET, { cause: new Error(SECRET) }), { kind: 'io' })],
    ['a refusal with details', `get_session not allowed. ${SECRET}`],
    ['a refusal on a window', `get_session not allowed on window "${SECRET}", webview "main", URL: local`],
    ['an explicit deny', `get_session explicitly denied on origin ${SECRET}\n\nreferenced by: capability: main`],
    ['a missing command followed by text', `Command get_session not found ${SECRET}`],
  ])('carries nothing of %s', async (_case, rejection) => {
    const { invokeCommand, IpcError } = await loadIpc()
    invokeMock.mockRejectedValueOnce(rejection)
    const error = await invokeCommand('get_session').catch((e: unknown) => e)
    expect(Object.getPrototypeOf(error)).toBe(IpcError.prototype)
    expect((error as Error).cause).toBeUndefined()
    const ownNames = Object.getOwnPropertyNames(error).filter((name) => name !== 'stack')
    expect(ownNames.sort()).toEqual(['command', 'kind', 'message', 'name'])
    expect(Object.getOwnPropertySymbols(error)).toEqual([])
    const reachable = reachableValues(error)
    expect(reachable).not.toContain(rejection)
    expect(reachable.filter((value) => typeof value === 'string' && value.includes(SECRET))).toEqual([])
    expect(String((error as Error).stack)).not.toContain(SECRET)
    expect((error as Error).toString()).not.toContain(SECRET)
  })

  it.each([
    ['a plain string', SECRET],
    ['an Error', new Error(SECRET)],
    ['null', null],
    ['a kind that is free text', { kind: SECRET }],
    ['a kind that is not a string', { kind: 42 }],
    ['an inherited kind', Object.create({ kind: 'not_found' })],
    [
      'a kind getter that throws',
      {
        get kind(): string {
          throw new Error(SECRET)
        },
      },
    ],
    [
      'a proxy that throws',
      new Proxy(
        {},
        {
          getOwnPropertyDescriptor: () => {
            throw new Error(SECRET)
          },
          get: () => {
            throw new Error(SECRET)
          },
        },
      ),
    ],
  ])('maps a rejection with %s to the unknown kind', async (_case, rejection) => {
    const { invokeCommand, UNKNOWN_ERROR_KIND } = await loadIpc()
    invokeMock.mockRejectedValueOnce(rejection)
    const error = await invokeCommand('index_status').catch((e: unknown) => e)
    expect(error).toMatchObject({ kind: UNKNOWN_ERROR_KIND })
    expect(String(error)).not.toContain(SECRET)
  })
})

describe('runtime rejections', () => {
  const COMMAND = 'get_session'

  beforeEach(() => {
    invokeMock.mockReset()
  })

  const kindOf = async (rejection: unknown): Promise<unknown> => {
    const { invokeCommand } = await loadIpc()
    invokeMock.mockRejectedValueOnce(rejection)
    const error = await invokeCommand(COMMAND).catch((e: unknown) => e)
    return (error as { readonly kind: unknown }).kind
  }

  it('tells a command the build does not register', async () => {
    const { COMMAND_NOT_FOUND_KIND } = await loadIpc()
    await expect(kindOf(`Command ${COMMAND} not found`)).resolves.toBe(COMMAND_NOT_FOUND_KIND)
  })

  it.each([
    ['a release build', `Command ${COMMAND} not allowed by ACL`],
    ['a missing permission', `${COMMAND} not allowed. Permissions associated with this command: allow-get-session`],
    ['a command unknown to the access rules', `${COMMAND} not allowed. Command not found`],
    ['another window', `${COMMAND} not allowed on window "other", webview "other", URL: local\n\nallowed on: []`],
    ['another origin', `${COMMAND} not allowed on origin [https://example.invalid]. Please create a capability`],
    ['an explicit deny', `${COMMAND} explicitly denied on origin local\n\nreferenced by: capability: main, permission: deny-get-session`],
  ])('tells a command the access rules refuse in %s', async (_case, rejection) => {
    const { NOT_ALLOWED_KIND } = await loadIpc()
    await expect(kindOf(rejection)).resolves.toBe(NOT_ALLOWED_KIND)
  })

  it.each([
    ['names another command', 'Command smoke_info not found'],
    ['is refused for another command', 'smoke_info not allowed. Command not found'],
    ['has text after the form', `Command ${COMMAND} not found.`],
    ['has text before the form', `Error: Command ${COMMAND} not found`],
    ['is in another case', `command ${COMMAND} not found`],
    ['has no separator after the refusal', `${COMMAND} not allowedx`],
    ['is denied for another command', 'smoke_info explicitly denied on origin local'],
    ['has no separator after the deny', `${COMMAND} explicitly deniedx`],
    ['is a handler message', SECRET],
    ['is an empty string', ''],
    ['is a String object', new String(`Command ${COMMAND} not found`)],
    ['is the message of an Error', new Error(`Command ${COMMAND} not found`)],
    ['is the message field of an object', { message: `Command ${COMMAND} not found` }],
    ['is a backend kind that claims a missing command', { kind: 'ipc.command_not_found' }],
    ['is a backend kind that claims a refusal', { kind: 'ipc.not_allowed' }],
  ])('keeps the unknown kind for a rejection that %s', async (_case, rejection) => {
    const { UNKNOWN_ERROR_KIND } = await loadIpc()
    await expect(kindOf(rejection)).resolves.toBe(UNKNOWN_ERROR_KIND)
  })

  it('keeps no part of a runtime message', async () => {
    const { invokeCommand, IpcError } = await loadIpc()
    invokeMock.mockRejectedValueOnce(`Command ${COMMAND} not found`)
    const error = await invokeCommand(COMMAND).catch((e: unknown) => e)
    expect(Object.getPrototypeOf(error)).toBe(IpcError.prototype)
    expect((error as Error).cause).toBeUndefined()
    expect(reachableValues(error).filter((value) => typeof value === 'string' && value.includes('Command'))).toEqual([])
  })
})

describe('reportError', () => {
  const CODE = 'theme.window_unavailable'
  const COMPONENT = 'theme'

  it('stores only the code and the component', async () => {
    const { reportError, reportedErrors } = await loadIpc()
    const report = { code: CODE, component: COMPONENT, message: SECRET, stack: SECRET } as const
    reportError(report)
    expect(reportedErrors()).toEqual([{ code: CODE, component: COMPONENT }])
    expect(Object.keys(reportedErrors()[0])).toEqual(['code', 'component'])
  })

  it('accepts every listed code and component', async () => {
    const { reportError, reportedErrors, ERROR_CODES, ERROR_COMPONENTS } = await loadIpc()
    for (const code of ERROR_CODES) for (const component of ERROR_COMPONENTS) reportError({ code, component })
    expect(reportedErrors()).toHaveLength(ERROR_CODES.length * ERROR_COMPONENTS.length)
    expect(reportedErrors().map(({ code }) => code)).toEqual(expect.arrayContaining([...ERROR_CODES]))
  })

  it.each([
    ['free text', SECRET],
    ['a token', `ghp_${'A1b2C3d4E5'.repeat(3)}xYz123`],
    ['a fine-grained token', `github_pat_${'11ABCDEFG0'.repeat(4)}`],
    ['an absolute path', '/home/user/.claude/projects/x.jsonl'],
    ['a Windows path', 'C:\\Users\\user\\notes.txt'],
    ['a file name', 'customer-list.csv'],
    ['a key file name', 'id_rsa'],
    ['a single word', 'password'],
    ['a session id', '0b6f2c1e-4d3a-4f7b-9c2d-1a2b3c4d5e6f'],
    ['a long identifier', 'a'.repeat(65)],
    ['a listed code with a suffix', `${CODE}_x`],
    ['a listed code in another case', CODE.toUpperCase()],
    ['a listed code with a trailing space', `${CODE} `],
    ['a number', 42],
    ['a String object', new String(CODE)],
    ['an object with a matching toString', { toString: () => CODE }],
  ])('stores %s as unknown in either field', async (_case, value) => {
    const { reportError, reportedErrors, UNKNOWN_REPORT_FIELD } = await loadIpc()
    const loose = reportError as (report: unknown) => void
    loose({ code: value, component: COMPONENT })
    loose({ code: CODE, component: value })
    expect(reportedErrors()).toEqual([
      { code: UNKNOWN_REPORT_FIELD, component: COMPONENT },
      { code: CODE, component: UNKNOWN_REPORT_FIELD },
    ])
  })

  it.each([
    ['null', null],
    ['undefined', undefined],
    ['a string', SECRET],
    ['an Error', new Error(SECRET)],
    [
      'an object whose getter throws',
      {
        get code(): string {
          throw new Error(SECRET)
        },
      },
    ],
    [
      'a proxy that throws',
      new Proxy(
        {},
        {
          get: () => {
            throw new Error(SECRET)
          },
        },
      ),
    ],
  ])('records %s as an unknown report without throwing', async (_case, value) => {
    const { reportError, reportedErrors, UNKNOWN_REPORT_FIELD } = await loadIpc()
    const loose = reportError as (report: unknown) => void
    expect(() => loose(value)).not.toThrow()
    expect(reportedErrors()).toEqual([{ code: UNKNOWN_REPORT_FIELD, component: UNKNOWN_REPORT_FIELD }])
  })

  it('reads each field once', async () => {
    const { reportError, reportedErrors } = await loadIpc()
    const values = [CODE, SECRET]
    const report = {
      get code() {
        return values.shift()
      },
      component: COMPONENT,
    }
    ;(reportError as (report: unknown) => void)(report)
    expect(reportedErrors()).toEqual([{ code: CODE, component: COMPONENT }])
    expect(values).toEqual([SECRET])
  })

  it('keeps the newest hundred reports', async () => {
    const { reportError, reportedErrors, UNKNOWN_REPORT_FIELD } = await loadIpc()
    const loose = reportError as (report: unknown) => void
    for (let i = 0; i < 105; i += 1) loose({ code: i < 5 ? 'old' : CODE, component: COMPONENT })
    const stored = reportedErrors()
    expect(stored).toHaveLength(100)
    expect(stored.map(({ code }) => code)).not.toContain(UNKNOWN_REPORT_FIELD)
  })

  it('writes nothing to the console', async () => {
    const { reportError } = await loadIpc()
    const methods = ['log', 'info', 'warn', 'error', 'debug'] as const
    const spies = methods.map((method) => vi.spyOn(console, method))
    reportError({ code: CODE, component: COMPONENT })
    ;(reportError as (report: unknown) => void)(null)
    spies.forEach((spy) => expect(spy).not.toHaveBeenCalled())
  })

  it('hands out a copy of the list and frozen records', async () => {
    const { reportError, reportedErrors } = await loadIpc()
    reportError({ code: CODE, component: COMPONENT })
    const copy = reportedErrors() as Array<unknown>
    copy.push({ code: 'c', component: 'd' })
    expect(reportedErrors()).toHaveLength(1)
    const record = reportedErrors()[0] as { code: string }
    expect(() => {
      record.code = SECRET
    }).toThrow(TypeError)
    expect(reportedErrors()).toEqual([{ code: CODE, component: COMPONENT }])
  })
})

describe('window theme', () => {
  it('reads the theme of the current window', async () => {
    const { windowTheme } = await loadIpc()
    currentWindow.theme.mockResolvedValueOnce('dark')
    await expect(windowTheme()).resolves.toBe('dark')
  })

  it('passes the payload of each theme change to the handler and returns the unlisten function', async () => {
    const { onWindowThemeChanged } = await loadIpc()
    const unlisten = vi.fn()
    currentWindow.onThemeChanged.mockResolvedValueOnce(unlisten)
    const handler = vi.fn()
    await expect(onWindowThemeChanged(handler)).resolves.toBe(unlisten)
    const [[listener]] = currentWindow.onThemeChanged.mock.calls as [[(event: { payload: string }) => void]]
    listener({ payload: 'light' })
    expect(handler).toHaveBeenCalledWith('light')
  })

  it('rejects instead of throwing when there is no app window', async () => {
    const { windowTheme, onWindowThemeChanged } = await loadIpc()
    currentWindow.theme.mockImplementationOnce(() => {
      throw new TypeError('no window')
    })
    currentWindow.onThemeChanged.mockImplementationOnce(() => {
      throw new TypeError('no window')
    })
    await expect(windowTheme()).rejects.toThrow(TypeError)
    await expect(onWindowThemeChanged(() => {})).rejects.toThrow(TypeError)
  })
})

describe('smokeInfo', () => {
  beforeEach(() => {
    invokeMock.mockReset()
  })

  it('calls the smoke command and returns its report', async () => {
    const { smokeInfo } = await loadIpc()
    const report: SmokeInfo = {
      webkit_version: '2.52.6',
      identifier: 'com.example.app.dev',
      data_dir: '/data/com.example.app.dev',
    }
    invokeMock.mockResolvedValueOnce(report)
    const info = await smokeInfo()
    expect(invokeMock).toHaveBeenCalledWith('smoke_info', undefined)
    expect([info.webkit_version, info.identifier, info.data_dir]).toEqual([
      '2.52.6',
      'com.example.app.dev',
      '/data/com.example.app.dev',
    ])
  })

  it('rejects with an IPC error where the build does not register the command', async () => {
    const { smokeInfo, IpcError, COMMAND_NOT_FOUND_KIND } = await loadIpc()
    invokeMock.mockRejectedValueOnce('Command smoke_info not found')
    const error = await smokeInfo().catch((e: unknown) => e)
    expect(error).toBeInstanceOf(IpcError)
    expect(error).toMatchObject({ command: 'smoke_info', kind: COMMAND_NOT_FOUND_KIND })
  })
})

describe('index and history commands', () => {
  type Ipc = Awaited<ReturnType<typeof loadIpc>>
  const projectRequest: ProjectListRequest = { root_id: null }
  const sessionListRequest: SessionListRequest = { project_id: 3, root_id: null, cursor: null, limit: 50 }
  const sessionRequest: SessionRequest = {
    id: '0b6f2c1e-4d3a-4f7b-9c2d-1a2b3c4d5e6f',
    agent_id: null,
    cursor: 'opaque',
    limit: 200,
  }

  beforeEach(() => {
    invokeMock.mockReset()
  })

  it('asks for the index status with no arguments and returns the status as given', async () => {
    const { indexStatus } = await loadIpc()
    const status = { phase: 'ready' }
    invokeMock.mockResolvedValueOnce(status)
    await expect(indexStatus()).resolves.toBe(status)
    expect(invokeMock.mock.calls).toEqual([['index_status', undefined]])
  })

  it.each([
    ['list_projects', (ipc: Ipc) => ipc.listProjects(projectRequest), projectRequest],
    ['list_sessions', (ipc: Ipc) => ipc.listSessions(sessionListRequest), sessionListRequest],
    ['get_session', (ipc: Ipc) => ipc.getSession(sessionRequest), sessionRequest],
  ])('calls %s with the request under its argument name and returns the result as given', async (command, call, request) => {
    const ipc = await loadIpc()
    const result = { items: [], next_cursor: null }
    invokeMock.mockResolvedValueOnce(result)
    await expect(call(ipc)).resolves.toBe(result)
    expect(invokeMock.mock.calls).toEqual([[command, { request }]])
    const [[, args]] = invokeMock.mock.calls as [[string, { readonly request: unknown }]]
    expect(Object.keys(args)).toEqual(['request'])
    expect(args.request).toBe(request)
  })

  it.each([
    ['index_status', (ipc: Ipc) => ipc.indexStatus()],
    ['list_projects', (ipc: Ipc) => ipc.listProjects(projectRequest)],
    ['list_sessions', (ipc: Ipc) => ipc.listSessions(sessionListRequest)],
    ['get_session', (ipc: Ipc) => ipc.getSession(sessionRequest)],
  ])('rejects %s with only the kind of the backend error', async (command, call) => {
    const ipc = await loadIpc()
    invokeMock.mockRejectedValueOnce({ kind: 'query.not_found', message: SECRET })
    const error = await call(ipc).catch((e: unknown) => e)
    expect(Object.getPrototypeOf(error)).toBe(ipc.IpcError.prototype)
    expect(error).toMatchObject({ command, kind: 'query.not_found' })
    expect(reachableValues(error).filter((value) => typeof value === 'string' && value.includes(SECRET))).toEqual([])
    expect(ipc.backendErrorKind(error)).toBe('query.not_found')
  })
})

describe('backendErrorKind', () => {
  it('lists each backend kind once', async () => {
    const { BACKEND_ERROR_KINDS } = await loadIpc()
    expect(new Set(BACKEND_ERROR_KINDS).size).toBe(BACKEND_ERROR_KINDS.length)
  })

  it('gives the kind of an IPC error for every backend kind', async () => {
    const { BACKEND_ERROR_KINDS, IpcError, backendErrorKind } = await loadIpc()
    for (const kind of BACKEND_ERROR_KINDS) expect(backendErrorKind(new IpcError('get_session', kind))).toBe(kind)
  })

  it.each([
    ['the unknown kind', 'unknown'],
    ['the missing command kind', 'ipc.command_not_found'],
    ['the refused command kind', 'ipc.not_allowed'],
    ['a kind no backend has', 'index.gone'],
    ['a backend kind in another case', 'INDEX.MISSING'],
    ['a backend kind with a trailing space', 'index.missing '],
    ['a prefix of a backend kind', 'index'],
  ])('gives null for an IPC error with %s', async (_case, kind) => {
    const { IpcError, backendErrorKind } = await loadIpc()
    expect(backendErrorKind(new IpcError('get_session', kind))).toBeNull()
  })

  it.each([
    ['an object with a backend kind', { kind: 'index.missing' }],
    ['an Error with a backend kind', Object.assign(new Error('x'), { kind: 'index.missing' })],
    ['a backend kind as a string', 'index.missing'],
    ['null', null],
    ['undefined', undefined],
  ])('gives null for %s', async (_case, value) => {
    const { backendErrorKind } = await loadIpc()
    expect(backendErrorKind(value)).toBeNull()
  })

  it('gives null for an IPC error made without its fields', async () => {
    const { IpcError, backendErrorKind } = await loadIpc()
    expect(backendErrorKind(Object.create(IpcError.prototype))).toBeNull()
  })

  it('reads the kind of a forged IPC error once and gives the listed kind, never later text', async () => {
    const { IpcError, backendErrorKind } = await loadIpc()
    let reads = 0
    const forged = Object.defineProperty(Object.create(IpcError.prototype) as object, 'kind', {
      get: () => {
        reads += 1
        return reads === 1 ? 'internal' : SECRET
      },
    })
    expect(backendErrorKind(forged)).toBe('internal')
    expect(reads).toBe(1)
  })

  it('reads the kind of a proxied IPC error once and gives the listed kind, never later text', async () => {
    const { IpcError, backendErrorKind } = await loadIpc()
    let reads = 0
    const proxy = new Proxy(new IpcError('get_session', 'internal'), {
      get: (target, key, receiver) => {
        if (key !== 'kind') return Reflect.get(target, key, receiver) as unknown
        reads += 1
        return reads === 1 ? 'internal' : SECRET
      },
    })
    expect(backendErrorKind(proxy)).toBe('internal')
    expect(reads).toBe(1)
  })

  it.each([
    [
      'a kind getter that throws',
      (IpcError: object) =>
        Object.defineProperty(Object.create(IpcError) as object, 'kind', {
          get: () => {
            throw new Error(SECRET)
          },
        }),
    ],
    [
      'a proxy whose prototype read throws',
      () =>
        new Proxy(
          {},
          {
            getPrototypeOf: () => {
              throw new Error(SECRET)
            },
          },
        ),
    ],
    [
      'a proxy whose kind read throws',
      (IpcError: object) =>
        new Proxy(Object.create(IpcError) as object, {
          get: () => {
            throw new Error(SECRET)
          },
        }),
    ],
  ])('gives null for %s without throwing', async (_case, make) => {
    const { IpcError, backendErrorKind } = await loadIpc()
    const value = make(IpcError.prototype)
    expect(() => backendErrorKind(value)).not.toThrow()
    expect(backendErrorKind(value)).toBeNull()
  })

  it.each([
    ['a String object', new String('internal')],
    ['an object that prints as a kind', { toString: () => 'internal' }],
    ['a number', 0],
    ['a symbol', Symbol('internal')],
    ['null', null],
  ])('gives null for an IPC error whose kind is %s', async (_case, kind) => {
    const { IpcError, backendErrorKind } = await loadIpc()
    const forged = Object.defineProperty(Object.create(IpcError.prototype) as object, 'kind', { value: kind })
    expect(backendErrorKind(forged)).toBeNull()
  })

  it.each([
    ['a missing command', 'Command get_session not found'],
    ['a refused command', 'get_session not allowed. Command not found'],
    ['a backend error that claims a runtime kind', { kind: 'ipc.not_allowed' }],
    ['a backend error with an unknown kind', { kind: 'index.gone' }],
  ])('gives null for a command rejected with %s', async (_case, rejection) => {
    const { getSession, backendErrorKind } = await loadIpc()
    invokeMock.mockReset()
    invokeMock.mockRejectedValueOnce(rejection)
    const error = await getSession({ id: 'x', agent_id: null, cursor: null, limit: 1 }).catch((e: unknown) => e)
    expect(backendErrorKind(error)).toBeNull()
  })
})

describe('onIndexProgress', () => {
  const EVENT = 'index://progress'
  const REJECTED = { code: 'index.progress_rejected', component: 'index' }
  const HANDLER_FAILED = { code: 'index.progress_handler_failed', component: 'index' }
  const STOP_FAILED = { code: 'index.progress_stop_failed', component: 'index' }
  const valid = (): IndexProgress => ({
    phase: 'indexing',
    files_done: 3,
    files_total: 10,
    bytes_done: 4096,
    bytes_total: 65536,
    bad_lines: 0,
  })
  const FIELDS = Object.keys(valid())
  const COUNTS = FIELDS.filter((field) => field !== 'phase')

  beforeEach(() => {
    listenMock.mockReset()
  })

  /** Lets every pending promise job run, rejections and their handlers included. */
  const settle = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0))

  /**
   * Subscribes against a stand-in for `listen`; `send` plays the backend sending an event. Like
   * Tauri's own, the stop function the stand-in resolves to is async.
   */
  const subscribe = async () => {
    const ipc = await loadIpc()
    const unlisten = vi.fn(async (): Promise<void> => undefined)
    listenMock.mockResolvedValueOnce(unlisten)
    const handler = vi.fn()
    const stop = await ipc.onIndexProgress(handler)
    const [[name, listener]] = listenMock.mock.calls as [[string, (event: unknown) => void]]
    const sendEvent = (event: unknown): void => listener(event)
    const send = (payload: unknown): void => sendEvent({ event: EVENT, id: 1, payload })
    return { ipc, unlisten, handler, stop, name, send, sendEvent }
  }

  it('expects exactly the field types the payload check copies', () => {
    // Checked by the type check, not at run time: a field of another type needs a new payload check.
    expectTypeOf<IndexProgress>().toEqualTypeOf<{
      phase: IndexPhase
      files_done: number
      files_total: number
      bytes_done: number
      bytes_total: number
      bad_lines: number
    }>()
  })

  it('listens to the progress event and passes a valid payload on as a frozen copy', async () => {
    const { handler, name, send } = await subscribe()
    const payload = valid()
    send(payload)
    expect(name).toBe(EVENT)
    expect(handler).toHaveBeenCalledTimes(1)
    const [[progress]] = handler.mock.calls as [[IndexProgress]]
    expect(progress).toEqual(payload)
    expect(progress).not.toBe(payload)
    expect(Object.isFrozen(progress)).toBe(true)
  })

  it.each(['starting', 'scanning', 'indexing', 'ready', 'failed'])('passes on the phase %s', async (phase) => {
    const { handler, send, ipc } = await subscribe()
    send({ ...valid(), phase })
    expect(handler).toHaveBeenCalledWith({ ...valid(), phase })
    expect(ipc.reportedErrors()).toEqual([])
  })

  it('passes on a negative zero count as zero', async () => {
    const { handler, send } = await subscribe()
    send({ ...valid(), bad_lines: -0 })
    const [[progress]] = handler.mock.calls as [[IndexProgress]]
    expect(Object.is(progress.bad_lines, 0)).toBe(true)
  })

  it('passes on counts from zero to the largest safe integer, and from JSON', async () => {
    const { handler, send } = await subscribe()
    const zero = { ...valid(), files_done: 0, files_total: 0, bytes_done: 0, bytes_total: 0, bad_lines: 0 }
    const largest = { ...valid(), bytes_done: Number.MAX_SAFE_INTEGER, bytes_total: Number.MAX_SAFE_INTEGER }
    send(zero)
    send(largest)
    send(JSON.parse(JSON.stringify(valid())))
    expect(handler.mock.calls).toEqual([[zero], [largest], [valid()]])
  })

  const withField = (field: string, value: unknown): unknown => ({ ...valid(), [field]: value })
  const withoutField = (field: string): unknown => {
    const payload: Record<string, unknown> = { ...valid() }
    delete payload[field]
    return payload
  }
  const nullPrototype = Object.assign(Object.create(null) as object, valid())
  const otherPrototype = Object.assign(Object.create({ injected: SECRET }) as object, valid())
  class Progress {
    phase = 'ready'
    files_done = 0
    files_total = 0
    bytes_done = 0
    bytes_total = 0
    bad_lines = 0
  }

  it.each<[string, unknown]>([
    ['a phase outside the list', withField('phase', 'done')],
    ['a phase in another case', withField('phase', 'READY')],
    ['a phase with a trailing space', withField('phase', 'ready ')],
    ['an empty phase', withField('phase', '')],
    ['a phase that is free text', withField('phase', SECRET)],
    ['a phase that is a number', withField('phase', 0)],
    ['a phase that is null', withField('phase', null)],
    ['a phase that is a String object', withField('phase', new String('ready'))],
    ...COUNTS.flatMap((field): Array<[string, unknown]> => [
      [`NaN in ${field}`, withField(field, Number.NaN)],
      [`Infinity in ${field}`, withField(field, Number.POSITIVE_INFINITY)],
      [`a negative count in ${field}`, withField(field, -1)],
      [`a fraction in ${field}`, withField(field, 1.5)],
      [`a count as a string in ${field}`, withField(field, '3')],
      [`null in ${field}`, withField(field, null)],
    ]),
    ['minus Infinity', withField('bytes_done', Number.NEGATIVE_INFINITY)],
    ['a count past the largest safe integer', withField('bytes_total', 2 ** 53)],
    ['a big integer count', withField('files_done', 1n)],
    ['a count as a Number object', withField('files_done', new Number(1))],
    ['a count that is a boolean', withField('bad_lines', true)],
    ...FIELDS.map((field): [string, unknown] => [`no ${field}`, withoutField(field)]),
    ['a field set to undefined', withField('bad_lines', undefined)],
    ['an extra field', withField('extra', 1)],
    ['an extra field with text', withField('message', SECRET)],
    ['an extra field that is not enumerable', Object.defineProperty(valid(), 'hidden', { value: SECRET })],
    ['an extra symbol key', Object.assign(valid(), { [Symbol('text')]: SECRET })],
    ['a __proto__ key from JSON', JSON.parse(`{"__proto__": "${SECRET}", ${JSON.stringify(valid()).slice(1)}`)],
    ['null', null],
    ['undefined', undefined],
    ['an array', [valid()]],
    ['an array with the fields', Object.assign([], valid())],
    ['a string', SECRET],
    ['a JSON string of a valid payload', JSON.stringify(valid())],
    ['a number', 42],
    ['a boolean', true],
    ['a function', () => valid()],
    ['an object without a prototype', nullPrototype],
    ['an object with another prototype', otherPrototype],
    ['an instance of a class', new Progress()],
    ['a date', new Date(0)],
  ])('drops a payload with %s and reports it', async (_case, payload) => {
    const { handler, send, ipc } = await subscribe()
    expect(() => send(payload)).not.toThrow()
    expect(handler).not.toHaveBeenCalled()
    expect(ipc.reportedErrors()).toEqual([REJECTED])
    expect(JSON.stringify(ipc.reportedErrors())).not.toContain(SECRET)
  })

  it('reads a getter at most once and drops its payload', async () => {
    const { handler, send, ipc } = await subscribe()
    let reads = 0
    const payload = Object.defineProperty(valid(), 'files_done', {
      enumerable: true,
      get: () => {
        reads += 1
        return reads === 1 ? 1 : SECRET
      },
    })
    send(payload)
    expect(reads).toBeLessThanOrEqual(1)
    expect(handler).not.toHaveBeenCalled()
    expect(ipc.reportedErrors()).toEqual([REJECTED])
  })

  it.each([
    [
      'a getter that throws',
      Object.defineProperty(valid(), 'phase', {
        enumerable: true,
        get: () => {
          throw new Error(SECRET)
        },
      }),
    ],
    [
      'a proxy that throws in every trap',
      new Proxy(valid(), {
        getPrototypeOf: () => {
          throw new Error(SECRET)
        },
        ownKeys: () => {
          throw new Error(SECRET)
        },
        getOwnPropertyDescriptor: () => {
          throw new Error(SECRET)
        },
        get: () => {
          throw new Error(SECRET)
        },
      }),
    ],
    [
      'a proxy that throws when a field is read',
      new Proxy(valid(), {
        getOwnPropertyDescriptor: () => {
          throw new Error(SECRET)
        },
        get: () => {
          throw new Error(SECRET)
        },
      }),
    ],
  ])('drops a payload with %s without throwing', async (_case, payload) => {
    const { handler, send, ipc } = await subscribe()
    expect(() => send(payload)).not.toThrow()
    expect(handler).not.toHaveBeenCalled()
    expect(ipc.reportedErrors()).toEqual([REJECTED])
  })

  it('reads each field of a payload once', async () => {
    const { handler, send } = await subscribe()
    const reads = new Map<PropertyKey, number>()
    const count = (key: PropertyKey): void => {
      reads.set(key, (reads.get(key) ?? 0) + 1)
    }
    const payload = new Proxy(valid(), {
      getOwnPropertyDescriptor: (target, key) => {
        count(key)
        return Reflect.getOwnPropertyDescriptor(target, key)
      },
      get: (target, key, receiver) => {
        count(key)
        return Reflect.get(target, key, receiver)
      },
    })
    send(payload)
    expect(handler).toHaveBeenCalledWith(valid())
    expect(Object.fromEntries(reads)).toEqual(Object.fromEntries(FIELDS.map((field) => [field, 1])))
  })

  it.each([
    ['an event that is null', null],
    ['an event without a payload', { event: EVENT, id: 1 }],
    [
      'an event whose payload getter throws',
      {
        get payload(): unknown {
          throw new Error(SECRET)
        },
      },
    ],
  ])('drops %s and reports it', async (_case, event) => {
    const { handler, sendEvent, ipc } = await subscribe()
    expect(() => sendEvent(event)).not.toThrow()
    expect(handler).not.toHaveBeenCalled()
    expect(ipc.reportedErrors()).toEqual([REJECTED])
  })

  it('keeps the subscription after a dropped payload', async () => {
    const { handler, send, unlisten } = await subscribe()
    send(null)
    send(valid())
    expect(handler).toHaveBeenCalledTimes(1)
    expect(unlisten).not.toHaveBeenCalled()
  })

  it('reports an error the handler throws and keeps the subscription', async () => {
    const { handler, send, unlisten, ipc } = await subscribe()
    handler.mockImplementationOnce(() => {
      throw new Error(SECRET)
    })
    expect(() => send(valid())).not.toThrow()
    send(valid())
    expect(handler).toHaveBeenCalledTimes(2)
    expect(unlisten).not.toHaveBeenCalled()
    expect(ipc.reportedErrors()).toEqual([HANDLER_FAILED])
  })

  it.each<[string, () => unknown]>([
    [
      'an async handler that rejects',
      async () => {
        throw new Error(SECRET)
      },
    ],
    [
      'a thenable that is not a promise and rejects',
      () => ({ then: (_ok: unknown, fail: (reason: unknown) => void) => fail(SECRET) }),
    ],
    [
      'a function with a then method that rejects',
      () => Object.assign(() => undefined, { then: (_ok: unknown, fail: (reason: unknown) => void) => fail(SECRET) }),
    ],
    [
      'a value whose then getter throws',
      () => ({
        get then(): unknown {
          throw new Error(SECRET)
        },
      }),
    ],
    [
      'a value whose then method throws',
      () => ({
        then: () => {
          throw new Error(SECRET)
        },
      }),
    ],
  ])('reports %s and keeps the subscription', async (_case, implementation) => {
    const { handler, send, unlisten, ipc } = await subscribe()
    handler.mockImplementationOnce(implementation)
    expect(() => send(valid())).not.toThrow()
    send(valid())
    await settle()
    expect(handler).toHaveBeenCalledTimes(2)
    expect(unlisten).not.toHaveBeenCalled()
    expect(ipc.reportedErrors()).toEqual([HANDLER_FAILED])
    expect(JSON.stringify(ipc.reportedErrors())).not.toContain(SECRET)
  })

  it.each<[string, () => unknown]>([
    ['an async handler that resolves', async () => undefined],
    ['a thenable that resolves', () => ({ then: (ok: (value: unknown) => void) => ok(SECRET) })],
    ['a value that is not a thenable', () => ({ then: SECRET })],
  ])('reports nothing for %s', async (_case, implementation) => {
    const { handler, send, ipc } = await subscribe()
    handler.mockImplementation(implementation)
    send(valid())
    await settle()
    expect(handler).toHaveBeenCalledTimes(1)
    expect(ipc.reportedErrors()).toEqual([])
  })

  it('hands out its own stop function, which ends the runtime subscription once', async () => {
    const { stop, unlisten, send, handler } = await subscribe()
    expect(stop).not.toBe(unlisten)
    stop()
    stop()
    expect(unlisten).toHaveBeenCalledTimes(1)
    send(valid())
    expect(handler).not.toHaveBeenCalled()
  })

  it('stops quietly when the runtime ends the subscription', async () => {
    const { stop, unlisten, ipc } = await subscribe()
    expect(stop()).toBeUndefined()
    await settle()
    expect(unlisten).toHaveBeenCalledTimes(1)
    expect(ipc.reportedErrors()).toEqual([])
  })

  it.each([
    ['rejects', () => Promise.reject(new Error(SECRET, { cause: SECRET }))],
    ['rejects with a runtime message', () => Promise.reject(`event.unlisten not allowed. ${SECRET}`)],
    [
      'throws',
      () => {
        throw new Error(SECRET)
      },
    ],
  ])('reports once, without its message, when the runtime stop %s', async (_case, failure) => {
    const { stop, unlisten, send, handler, ipc } = await subscribe()
    unlisten.mockImplementation(failure as () => Promise<void>)
    expect(() => stop()).not.toThrow()
    expect(stop()).toBeUndefined()
    await settle()
    expect(unlisten).toHaveBeenCalledTimes(1)
    expect(ipc.reportedErrors()).toEqual([STOP_FAILED])
    expect(JSON.stringify(ipc.reportedErrors())).not.toContain(SECRET)
    send(valid())
    expect(handler).not.toHaveBeenCalled()
  })

  it.each([
    ['rejects', () => Promise.reject(new Error(SECRET, { cause: SECRET }))],
    ['rejects with a runtime message', () => Promise.reject(`event.listen not allowed. ${SECRET}`)],
    [
      'throws',
      () => {
        throw new TypeError(SECRET)
      },
    ],
  ])('rejects outside the app window, where listen %s, without its message', async (_case, failure) => {
    const { onIndexProgress } = await loadIpc()
    listenMock.mockImplementationOnce(failure)
    const error = await onIndexProgress(() => {}).then(
      () => undefined,
      (e: unknown) => e,
    )
    expect(error).toBeInstanceOf(Error)
    expect((error as Error).cause).toBeUndefined()
    expect(reachableValues(error).filter((value) => typeof value === 'string' && value.includes(SECRET))).toEqual([])
    expect(String((error as Error).stack)).not.toContain(SECRET)
  })
})
