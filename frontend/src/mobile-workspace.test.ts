import { expect, test } from 'bun:test';
import { mobileDestinations, mobileInspectorTab } from './app-mobile';

test('workspace destinations keep each live count attached to its owning panel', () => {
 const tabs = mobileDestinations({ terminals: 2, previews: 5, files: undefined, team: 0 });
 expect(tabs.map(({ view, count }) => [view, count])).toEqual([
  ['chat', undefined], ['terminals', 2], ['previews', 5], ['files', '—'], ['team', 0],
 ]);
 expect(mobileDestinations({ terminals: 0, previews: 0, files: 0, team: 0 })[3].count).toBe(0);
});

test('only Files, Team, and Activity open session inspector panels', () => {
 const views = ['chat', 'terminals', 'previews', 'files', 'team', 'activity'] as const;
 expect(views.map(mobileInspectorTab)).toEqual([undefined, undefined, undefined, 'review', 'subagents', 'activity']);
});
