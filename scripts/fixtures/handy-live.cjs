// Optional real-provider benchmark. Accept only a synthetic speech clip.
// Keep the browser, profile and launcher credentials inside the fixture.
const assert = require('node:assert/strict');
const fs = require('node:fs');

module.exports = async function live({base, url}, file, selected) {
  const {chromium} = require('playwright');
  assert(fs.statSync(file).size <= 1024 * 1024);
  const wav = fs.readFileSync(file);
  assert(wav.toString('ascii', 0, 4) === 'RIFF' && wav.toString('ascii', 8, 12) === 'WAVE');
  const browser = await chromium.launch({executablePath:process.env.DECK2_CHROMIUM,
    args:['--autoplay-policy=no-user-gesture-required']});
  try {
    const context = await browser.newContext({serviceWorkers:'block'});
    await context.addInitScript(sample => {
      Object.defineProperty(navigator.mediaDevices, 'getUserMedia', {value:async () => {
        const audio = new AudioContext();
        const output = audio.createMediaStreamDestination();
        const source = audio.createBufferSource();
        source.buffer = await audio.decodeAudioData(Uint8Array.from(atob(sample), c => c.charCodeAt(0)).buffer);
        source.connect(output);
        await audio.resume();
        source.start(audio.currentTime + 0.35);
        source.onended = () => { window.sampleFinished = true; };
        return output.stream;
      }});
    }, wav.toString('base64'));
    const page = await context.newPage();
    page.setDefaultTimeout(30000);
    await page.goto(url);
    const button = name => page.getByRole('button', {name, exact:true});
    await page.waitForFunction(() => document.querySelector('.sidebar .project-new')?.disabled === false);
    await button('New session in project').press('Enter');
    await page.getByLabel('Session name', {exact:true}).fill('Synthetic dictation');
    await button('Create session').click();
    await page.getByRole('dialog').waitFor({state:'hidden'});
    await page.getByRole('heading', {name:'Synthetic dictation', exact:true}).waitFor();
    const prompt = page.locator('#prompt');
    await prompt.fill('before after');
    await prompt.evaluate(e => e.setSelectionRange(6,6));
    let sent = 0, uploads = 0;
    const endpoint = base + '/api/dictation/transcriptions';
    page.on('request', request => {
      if (request.method() !== 'POST') return;
      if (request.url() === base + '/api/commands') sent++;
      if (request.url() === endpoint) uploads++;
    });
    const start = performance.now();
    await button('Start dictation').click();
    await page.getByTestId('dictation-preview').filter({hasText:/\S/}).waitFor();
    const firstPreviewMs = Math.round(performance.now() - start);
    assert(!await page.evaluate(() => window.sampleFinished), 'No preview before speech ended');
    assert(uploads > 0 && await prompt.inputValue() === 'before after');
    await page.waitForFunction(() => window.sampleFinished);
    const previewRequests = uploads;
    const response = page.waitForResponse(r => r.url() === endpoint && r.ok() &&
      (r.request().postDataBuffer()?.length ?? 0) >= wav.length, {timeout:100000});
    const stop = performance.now();
    await button('Stop dictation').click();
    const body = await (await response).json();
    assert(body.modelId === selected && body.text.trim());
    await page.waitForFunction(text => {
      const value = document.querySelector('#prompt').value;
      return value.startsWith('before') && value.endsWith(' after') && value.includes(text);
    }, body.text.trim());
    assert(sent === 0 && uploads > previewRequests);
    return {firstPreviewMs, previewRequests, stopToDraftMs:Math.round(performance.now() - stop),
      recordToDraftMs:Math.round(performance.now() - start), audioMs:body.audioMs, hostMs:body.elapsedMs};
  } finally {
    await browser.close();
  }
};
