import { expect, test } from 'bun:test';
import { composerStatusTone } from './quota';
import type { QuotaState, QuotaView, QuotaWindow } from './quota-types';

const view: QuotaView = { refreshAfter: 0, refreshing: false };
function snapshot(windows: QuotaWindow[], sharedClaudeGptWindows: QuotaWindow[] = []): QuotaState {
 return { runners: {
  claude: view,
  codex: view,
  agy: { ...view, snapshot: { runnerId: 'agy', updatedAt: 1, windows, sharedClaudeGptWindows } },
 } };
}

test('warns above 80% context use, with no warning at 80% or when unknown', () => {
 const quota = snapshot([]);
 expect(composerStatusTone(81, quota)).toBe('warning');
 expect(composerStatusTone(80, quota)).toBeUndefined();
 expect(composerStatusTone(null, quota)).toBeUndefined();
});

test('follows the existing quota warning threshold, including Antigravity shared windows', () => {
 const healthy = [{ id: 'five-hour', usedPercent: 89.9 }] as const;
 expect(composerStatusTone(null, snapshot([...healthy]))).toBeUndefined();
 expect(composerStatusTone(null, snapshot([...healthy], [{ id: 'seven-day', usedPercent: 90 }]))).toBe('warning');
 expect(composerStatusTone(null, snapshot([{ id: 'five-hour', usedPercent: 95 }]))).toBe('warning');
});

test('filters warnings by visible runners while preserving context warnings when none are selected', () => {
 const now = 10_000;
 const quota: QuotaState = {
  runners: {
   claude: { ...view, snapshot: { runnerId: 'claude', updatedAt: 1, windows: [{ id: 'five-hour', usedPercent: 100, resetsAt: now + 60_000 }] } },
   codex: { ...view, snapshot: { runnerId: 'codex', updatedAt: 1, windows: [{ id: 'seven-day', usedPercent: 20, resetsAt: now + 60_000 }] } },
   agy: view,
  },
 };
 expect(composerStatusTone(null, quota, [], now)).toBeUndefined();
 expect(composerStatusTone(null, quota, ['codex'], now)).toBeUndefined();
 expect(composerStatusTone(null, quota, ['claude'], now)).toBe('warning');
 expect(composerStatusTone(81, quota, [], now)).toBe('warning');
 expect(composerStatusTone(80, quota, [], now)).toBeUndefined();
});

test('ignores expired and invalid windows while keeping fresh zero and tiny remaining warnings', () => {
 const now = 10_000;
 const expiredZero = snapshot(
  [{ id: 'five-hour', usedPercent: 100, resetsAt: now }],
  [{ id: 'seven-day', usedPercent: 100, resetsAt: now - 1 }],
 );
 expect(composerStatusTone(null, expiredZero, ['agy'], now)).toBeUndefined();

 const freshZero = snapshot([{ id: 'five-hour', usedPercent: 100, resetsAt: now + 1 }]);
 expect(composerStatusTone(null, freshZero, ['agy'], now)).toBe('warning');

 const tinyRemaining = snapshot([{ id: 'five-hour', usedPercent: 99.95, resetsAt: now + 1 }]);
 expect(composerStatusTone(null, tinyRemaining, ['agy'], now)).toBe('warning');

 const invalidPercent = snapshot([{ id: 'five-hour', usedPercent: Number.NaN, resetsAt: now + 60_000 }]);
 expect(composerStatusTone(null, invalidPercent, ['agy'], now)).toBeUndefined();
});
