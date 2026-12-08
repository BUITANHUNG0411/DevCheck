import { expect, test } from '@playwright/test';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { terminalApi, type Session } from '../src/terminal-api';

test.beforeEach(() => {
  // Tauri's mock transport uses window. These unit tests run in Playwright's Node worker.
  Object.defineProperty(globalThis, 'window', { configurable: true, value: {} });
});

test.afterEach(() => {
  clearMocks();
  Reflect.deleteProperty(globalThis, 'window');
});

test('terminal read rejects truncated frames, invalid flags and unsafe offsets', async () => {
  const invalidFlag = new Uint8Array(9);
  invalidFlag[8] = 2;
  const unsafeOffset = new DataView(new ArrayBuffer(9));
  unsafeOffset.setBigUint64(0, 2n ** 53n, true);

  for (const frame of [
    new ArrayBuffer(8),
    invalidFlag.buffer,
    unsafeOffset.buffer,
    [8, 7, 6, 5, 4, 3, 2, 1, 0], // 0x0102030405060708 cannot round-trip as a JS number.
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 256],
  ]) {
    mockIPC((command, args) => {
      expect(command).toBe('terminal_read');
      expect(args).toEqual({ id: 'test-session', offset: 0 });
      return frame;
    });
    await expect(terminalApi.read('test-session', 0)).rejects.toThrow(/invalid output frame/);
  }
});

test('terminal read accepts Tauri postMessage byte arrays', async () => {
  mockIPC(() => [8, 7, 6, 5, 4, 3, 18, 0, 1, 0, 255, 195]);
  await expect(terminalApi.read('test-session', 0)).resolves.toEqual({
    offset: 0x0012030405060708,
    finished: true,
    bytes: new Uint8Array([0, 255, 195]),
  });
});

test('terminal rename propagates the commit failure returned by IPC', async () => {
  const failure = 'Save terminal metadata: injected commit failure';
  mockIPC((command, args) => {
    expect(command).toBe('terminal_rename');
    expect(args).toEqual({ id: 'test-session', name: 'new name' });
    throw failure;
  });
  await expect(terminalApi.rename('test-session', 'new name')).rejects.toBe(failure);
});

test('terminal history passes the last record as the next page cursor', async () => {
  const session = (id: string): Session => ({
    id, name: id, state: 'exited',
    launch: { executable: '/bin/sh', args: [], cwd: '/tmp', kind: 'shell', projectId: null, agentId: null },
    pid: null, processGroup: null, createdAt: 0, lastActivity: 0, exitCode: 0, exitSignal: null, error: null,
  });
  const first = Array.from({ length: 50 }, (_, index) => session(String(index)));
  const second = [session('50')];
  const calls: unknown[] = [];
  mockIPC((command, args) => {
    expect(command).toBe('terminal_history');
    calls.push(args);
    return calls.length === 1 ? first : second;
  });
  const page = await terminalApi.historyPage();
  expect(page).toEqual(first);
  expect(await terminalApi.historyPage(page.at(-1))).toEqual(second);
  expect(calls).toEqual([{ after: null }, { after: first[49] }]);
});
