import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { ProjectListRequest } from './gen/ProjectListRequest'
import type { SessionListRequest } from './gen/SessionListRequest'
import type { SessionRequest } from './gen/SessionRequest'
import type { SmokeInfo } from './gen/SmokeInfo'

// Hoisted so every fresh copy of the module under test sees the same mocks.
const invokeMock = vi.hoisted(() => vi.fn())
const currentWindow = vi.hoisted(() => ({ theme: vi.fn(), onThemeChanged: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => currentWindow }))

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
