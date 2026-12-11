import {expect,test} from 'bun:test';
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {ProviderRetry} from './provider-retry';

test('reasoning-only Codex activity suppresses the silence notice after 30 seconds',()=>{
 const started=Date.now()-31_000;
 const render=(firstActivityMs?:number)=>renderToStaticMarkup(
  <ProviderRetry context={undefined} awaitingCodexOutput acknowledgedMs={started} firstActivityMs={firstActivityMs}/>
 );
 expect(render()).toContain('role="status"');
 expect(render(started+100)).toBe('');
});
