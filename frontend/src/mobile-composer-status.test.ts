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
