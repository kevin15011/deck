import {expect, test} from 'bun:test';
import {restoreAssignments} from './last-assignments';

const runners = [
  {runnerId: 'claude', available: true, models: [{modelId: 'opus', thinkingLevels: ['high', 'max']}]},
  {runnerId: 'codex', available: true, models: [{modelId: 'gpt-6.2-sol', thinkingLevels: ['low', 'medium']}]},
  {runnerId: 'opencode', available: false, models: [{modelId: 'x', thinkingLevels: []}]},
];

// Protects "remember the last assignment" for new sessions.
// Oracle: only assignments the current inventory still offers are restored;
// retired roles or models, unavailable runners and stale reasoning levels are dropped.
test('restores the last assignments that are still offered', () => {
  const saved = JSON.stringify({
    lead: {runnerId: 'claude', modelId: 'opus', thinking: 'high'},
    'apply-deep': {runnerId: 'codex', modelId: 'gpt-6.2-sol', thinking: 'xhigh'},
    investigate: {runnerId: 'codex', modelId: 'gpt-5-retired'},
    quality: {runnerId: 'opencode', modelId: 'x'},
    setup: {runnerId: 'codex', modelId: 'gpt-6.2-sol'},
  });
  expect(restoreAssignments(saved, runners)).toEqual({
    lead: {runnerId: 'claude', modelId: 'opus', thinking: 'high'},
    'apply-deep': {runnerId: 'codex', modelId: 'gpt-6.2-sol'},
  });
  expect(restoreAssignments(JSON.stringify({
    lead: {runnerId: 'opencode', modelId: 'x'},
    investigate: {runnerId: 'codex', modelId: 'gpt-6.2-sol'},
  }), runners)).toEqual({investigate: {runnerId: 'codex', modelId: 'gpt-6.2-sol'}});
  expect(restoreAssignments('', runners)).toEqual({});
});
