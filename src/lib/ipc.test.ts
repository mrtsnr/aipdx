import { beforeEach, describe, expect, it, vi } from 'vitest'

// Hoisted so every fresh copy of the module under test sees the same mock.
const invokeMock = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))

const SECRET = 'transcript text that must not travel'

// Fresh module per test so the in-memory report list starts empty.
const loadIpc = async () => {
  vi.resetModules()
  return import('./ipc')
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
    ['a plain string', SECRET],
    ['an Error', new Error(SECRET)],
    ['null', null],
    ['a kind that is free text', { kind: SECRET }],
    ['a kind that is not a string', { kind: 42 }],
    ['an inherited kind', Object.create({ kind: 'not_found' })],
  ])('maps a rejection with %s to the unknown kind', async (_case, rejection) => {
    const { invokeCommand, UNKNOWN_ERROR_KIND } = await loadIpc()
    invokeMock.mockRejectedValueOnce(rejection)
    const error = await invokeCommand('index_status').catch((e: unknown) => e)
    expect(error).toMatchObject({ kind: UNKNOWN_ERROR_KIND })
    expect(String(error)).not.toContain(SECRET)
  })
})

describe('reportError', () => {
  it('stores only the code and the component', async () => {
    const { reportError, reportedErrors } = await loadIpc()
    const report = { code: 'render.failed', component: 'markdown', message: SECRET, stack: SECRET }
    reportError(report)
    expect(reportedErrors()).toEqual([{ code: 'render.failed', component: 'markdown' }])
    expect(Object.keys(reportedErrors()[0])).toEqual(['code', 'component'])
  })

  it('replaces fields that are not identifiers', async () => {
    const { reportError, reportedErrors, INVALID_REPORT_FIELD } = await loadIpc()
    reportError({ code: SECRET, component: 'a'.repeat(65) })
    expect(reportedErrors()).toEqual([{ code: INVALID_REPORT_FIELD, component: INVALID_REPORT_FIELD }])
  })

  it('keeps the newest hundred reports', async () => {
    const { reportError, reportedErrors } = await loadIpc()
    for (let i = 0; i < 105; i += 1) reportError({ code: `code.${i}`, component: 'test' })
    const stored = reportedErrors()
    expect(stored).toHaveLength(100)
    expect(stored[0].code).toBe('code.5')
    expect(stored.at(-1)?.code).toBe('code.104')
  })

  it('writes nothing to the console', async () => {
    const { reportError } = await loadIpc()
    const methods = ['log', 'info', 'warn', 'error', 'debug'] as const
    const spies = methods.map((method) => vi.spyOn(console, method))
    reportError({ code: 'render.failed', component: 'markdown' })
    spies.forEach((spy) => expect(spy).not.toHaveBeenCalled())
  })

  it('hands out a copy, not the stored list', async () => {
    const { reportError, reportedErrors } = await loadIpc()
    reportError({ code: 'a', component: 'b' })
    const copy = reportedErrors() as Array<unknown>
    copy.push({ code: 'c', component: 'd' })
    expect(reportedErrors()).toHaveLength(1)
  })
})
