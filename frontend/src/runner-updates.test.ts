import {expect, test} from 'bun:test';
import {updatePresentation} from './runner-updates';

test('only actionable installations offer an update', () => {
 expect(updatePresentation({method: 'npm', state: 'available'}).action).toBe(true);
 expect(updatePresentation({method: 'native', state: 'unknown'}).action).toBe(true);
 for (const state of ['current', 'checking', 'unknown', 'waiting', 'updating', 'failed'] as const) {
  expect(updatePresentation({method: 'npm', state}).action).toBe(false);
 }
 for (const method of ['catalog', 'terminal', 'qualification', 'chatgpt', 'unknown'] as const) {
  expect(updatePresentation({method, state: 'available'}).action).toBe(false);
 }
});

test('active and failed qualification reservations prevent duplicate update actions', () => {
 for (const state of ['waiting', 'updating', 'failed'] as const) {
  expect(updatePresentation({method: 'native', state, blocked: true})).toEqual({status: state, action: false});
 }
 expect(updatePresentation({method: 'native', state: 'failed', blocked: false}).action).toBe(true);
 expect(updatePresentation({method: 'npm', state: 'failed', has_update: true}).action).toBe(true);
});

test('the status distinguishes comparison, progress and externally managed installations', () => {
 for (const state of ['available', 'current', 'checking', 'updating', 'waiting', 'failed', 'unknown'] as const) {
  expect(updatePresentation({method: 'npm', state}).status).toBe(state);
 }
 for (const method of ['chatgpt', 'qualification', 'catalog'] as const) {
  expect(updatePresentation({method, state: 'unknown'}).status).toBe(method);
 }
});
