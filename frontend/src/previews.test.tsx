import {expect, test} from 'bun:test';
import {previewDraft} from './previews';

function draft(port: string, path?: string) {
 const form = new FormData();
 form.set('port', port);
 if (path !== undefined) form.set('path', path);
 return form;
}

test('exposure draft validates local ports and keeps the launch path and rewrite choice', () => {
 const form = draft('5173', ' /docs?mode=mobile ');
 form.set('label', ' Web app ');
 form.set('rewriteHost', 'on');
 expect(previewDraft(form, 'project-a')).toEqual({
  projectId: 'project-a', targetPort: 5173, label: 'Web app', path: '/docs?mode=mobile', rewriteHost: true,
 });
 expect(previewDraft(draft('65535'), 'project-b').rewriteHost).toBe(false);
 expect(previewDraft(draft('1024'), 'project-b').path).toBeUndefined();
 for (const port of ['', '1000', '1e4', '3000.5', '65536']) {
  expect(() => previewDraft(draft(port), 'project-a')).toThrow();
 }
 for (const path of ['docs', '//other.site/', '/\\other.site', '/x#anchor', '/two words']) {
  expect(() => previewDraft(draft('5173', path), 'project-a')).toThrow();
 }
});
