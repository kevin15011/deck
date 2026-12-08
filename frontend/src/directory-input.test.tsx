import {afterAll, beforeAll, expect, test} from 'bun:test';
import {chromium, type Browser} from 'playwright';

let browser: Browser;
let script: string;

beforeAll(async () => {
 const fixture = await Bun.build({
  entrypoints: ['./directory-input-fixture.tsx'],
  files: {'./directory-input-fixture.tsx': `
   import React, {useState} from 'react';
   import {createRoot} from 'react-dom/client';
   import {DirectoryInput} from './frontend/src/directory-input';
   function Fixture() {
    const [value, setValue] = useState('');
    return <DirectoryInput value={value} onChange={setValue}/>;
   }
   createRoot(document.getElementById('root')).render(<Fixture/>);
  `},
  target: 'browser',
 });
 script = await fixture.outputs[0].text();
 browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
});

afterAll(async () => { await browser?.close(); });

test.each(['Control+Space', 'Alt+Space'])('%s opens folder suggestions and keeps keyboard selection working', async shortcut => {
 const page = await browser.newPage();
 try {
  await page.route('http://deck.test/**', async route => {
   switch (new URL(route.request().url()).pathname) {
    case '/fixture.js':
     return route.fulfill({body: script, contentType: 'text/javascript'});
    case '/api/directories':
     return route.fulfill({json: {directories: [{name: 'work', path: '/home/test/work'}], truncated: false}});
    default:
     return route.fulfill({body: '<div id="root"></div><script type="module" src="/fixture.js"></script>',
      contentType: 'text/html'});
   }
  });
  await page.goto('http://deck.test/');
  const input = page.getByRole('combobox', {name: 'Project directory'});
  await input.press(shortcut);
  await page.getByRole('option', {name: 'work'}).waitFor({timeout: 1000});
  await input.press('ArrowDown');
  await input.press('Enter');
  expect(await input.inputValue()).toBe('/home/test/work/');
  await input.press('Escape');
  expect(await page.getByRole('listbox').count()).toBe(0);
 } finally {
  await page.close();
 }
});
