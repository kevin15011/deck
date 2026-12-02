import {expect, test} from 'bun:test';
import {chromium} from 'playwright';

test('Lead screenshots open the keyboard zoom preview and Markdown images stay as text', async () => {
 const fixture = await Bun.build({
  entrypoints: ['./lead-reply-fixture.tsx'],
  files: {'./lead-reply-fixture.tsx': `
   import {createRoot} from 'react-dom/client';
   import {useRef, useState} from 'react';
   import {ImagePreview} from './frontend/src/images';
   import {LeadReplyText} from './frontend/src/lead-replies';
   const imageId = 'b74d52a0-9914-422c-84ed-21de0493625e';
   function Reply() {
    const root = useRef(null);
    const [preview, setPreview] = useState();
    return <main ref={root}>
     <LeadReplyText
      text={location.search ? '' : 'Screenshot attached. ![External image](https://example.invalid/image.png)'}
      running={false} live={false} revealOnMount={false} onGrowth={() => {}} fallback="No native answer was recorded."
      visible={false} root={root} onDisplayed={async () => {}}
      screenshots={{session:'test/session', images:[{imageId,caption:'Settings <preview>',mime:'image/png',width:1,height:1}],onPreview:setPreview}}
     />
     <ImagePreview image={preview} onClose={() => setPreview(undefined)}/>
    </main>;
   }
   createRoot(document.getElementById('root')).render(<Reply/>);
  `},
  target: 'browser',
 });
 const script = await fixture.outputs[0].text();
 const imagePath = '/api/sessions/test%2Fsession/images/b74d52a0-9914-422c-84ed-21de0493625e';
 const server = Bun.serve({hostname:'127.0.0.1', port:0, fetch(request) {
  switch (new URL(request.url).pathname) {
   case '/fixture.js': return new Response(script,{headers:{'Content-Type':'text/javascript'}});
   case imagePath: return new Response(Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOwXZgBAAJlAUcFrSSjAAAAAElFTkSuQmCC'), c=>c.charCodeAt(0)),{headers:{'Content-Type':'image/png'}});
   default: return new Response('<div id="root"></div><script type="module" src="/fixture.js"></script>',{headers:{'Content-Type':'text/html'}});
  }
 }});
 let browser: Awaited<ReturnType<typeof chromium.launch>> | undefined;
 try {
  browser = await chromium.launch({executablePath:process.env.DECK2_CHROMIUM});
  const page = await browser.newPage({reducedMotion:'reduce'});
  page.setDefaultTimeout(2500);
  await page.goto(server.url.href);
  await page.getByText('[Image: External image]',{exact:true}).waitFor({timeout:1500});
  const thumbnail = page.getByRole('button',{name:'View screenshot 1: Settings <preview>'});
  await thumbnail.waitFor({timeout:1500});
  expect(await page.locator('img').count()).toBe(1);
  expect(await thumbnail.locator('img').getAttribute('src')).toBe(imagePath);
  await thumbnail.focus();
  await page.keyboard.press('Enter');
  const dialog = page.getByRole('dialog',{name:'Image preview'});
  await dialog.waitFor({timeout:1500});
  expect(await dialog.getByRole('img').getAttribute('src')).toBe(imagePath);
  await dialog.getByRole('button',{name:'Zoom in'}).click();
  expect(await dialog.getByText('150%',{exact:true}).isVisible()).toBe(true);
  await page.keyboard.press('Escape');
  expect(await dialog.isVisible()).toBe(false);
  expect(await thumbnail.evaluate(node=>node===document.activeElement)).toBe(true);

  await page.goto(new URL('?images-only',server.url).href);
  await thumbnail.waitFor({timeout:1500});
  expect(await page.getByText('Settings <preview>',{exact:true}).isVisible()).toBe(true);
  expect(await page.getByText('No native answer was recorded.').count()).toBe(0);
 } finally {
  await browser?.close();
  await server.stop(true);
 }
}, 15_000);
