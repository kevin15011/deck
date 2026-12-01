import {afterEach, beforeEach, expect, spyOn, test} from 'bun:test';
import {redeemPairingCode, remoteStatusPollDelay} from './remote-access';

let fetchMock: ReturnType<typeof spyOn<typeof globalThis, 'fetch'>>;
beforeEach(() => {fetchMock = spyOn(globalThis, 'fetch');});
afterEach(() => fetchMock.mockRestore());

test('redeems all eight digits as a string, preserving a leading zero', async () => {
 fetchMock.mockResolvedValueOnce(Response.json({ok: true}));
 const signal = new AbortController().signal;
 await redeemPairingCode('0123 4567', signal);
 expect(fetchMock.mock.calls[0]).toEqual(['/pair', {
  method: 'POST', signal, headers: {'Content-Type': 'application/json'},
  body: '{"code":"01234567"}',
 }]);
});

test('rejects malformed codes before contacting the host', async () => {
 for (const code of ['1234567', '123456789', '0123 567', '0123456a']) {
  await expect(redeemPairingCode(code)).rejects.toThrow('8-digit');
 }
 expect(fetchMock).not.toHaveBeenCalled();
});

test('a rejected pairing reports the host error and leaves the code available for retry', async () => {
 fetchMock.mockResolvedValueOnce(Response.json({code: 'pairing-invalid', message: 'Pairing is invalid or expired'}, {status: 401}));
 await expect(redeemPairingCode('01234567')).rejects.toThrow(/Generate new code.*computer/);
 fetchMock.mockResolvedValueOnce(Response.json({ok: true}));
 await redeemPairingCode('00000001');
 expect(fetchMock.mock.calls[1]?.[1]?.body).toBe('{"code":"00000001"}');
});

test('polls enabled non-ready phases with increasing, bounded delays', () => {
 for (const phase of ['starting', 'unreachable', 'drifted', 'portConflict', 'probeUnknown',
  'cleanupPending', 'verifying', 'waiting', 'futurePhase']) {
  const first = remoteStatusPollDelay(true, phase, 0)!;
  const next = remoteStatusPollDelay(true, phase, 1)!;
  const capped = remoteStatusPollDelay(true, phase, 10)!;
  expect(first).toBeGreaterThan(0);
  expect(next).toBeGreaterThan(first);
  expect(capped).toBeLessThanOrEqual(15_000);
  expect(remoteStatusPollDelay(true, phase, 20)).toBe(capped);
 }
 expect(remoteStatusPollDelay(true, 'ready', 0)).toBeUndefined();
 expect(remoteStatusPollDelay(false, 'starting', 0)).toBeUndefined();
});
