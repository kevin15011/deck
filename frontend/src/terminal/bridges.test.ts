import {expect,test} from 'bun:test';
import {terminalDraft,terminalPaste,terminalPasteTarget} from './bridges';
import type {TerminalInfo} from './inventory';

test('Run in terminal skips busy and exited terminals when choosing a paste target',()=>{
 const idle:TerminalInfo={id:'idle',cwd:'/project',projectId:'project',busy:false};
 const busy={...idle,id:'busy',busy:true};
 const exited={...idle,id:'exited',exit:{code:0,signal:null}};
 const otherIdle={...idle,id:'other-idle'};

 expect(terminalPasteTarget(otherIdle,[busy,idle,otherIdle])).toBe(otherIdle);
 expect(terminalPasteTarget(busy,[busy,exited,idle])).toBe(idle);
 expect(terminalPasteTarget(exited,[exited,busy,idle])).toBe(idle);
 expect(terminalPasteTarget(busy,[busy,exited])).toBeUndefined();
});

test('chat code reaches the terminal without a submit key or pasted control sequence',()=>{
 expect(terminalPaste('printf keep\n',false)).toBe('printf keep');
 expect(()=>terminalPaste('printf first\nprintf second',false)).toThrow();
 expect(terminalPaste('printf first\r\nprintf second\n',true)).toBe('\x1b[200~printf first\nprintf second\x1b[201~');
 expect(()=>terminalPaste('echo unsafe\x1b[201~\n',true)).toThrow();
 expect(()=>terminalPaste('echo unsafe\x03',true)).toThrow();
});

test('terminal output appends to a chat draft without replacing what was typed',()=>{
 const selection='🦀'.repeat(65536);
 expect(terminalDraft('draft',selection)==='draft\n\n'+selection).toBe(true);
 expect(terminalDraft('my draft','  output\n')).toBe('my draft\n\n  output\n');
 expect(terminalDraft('draft','old\nnew',10)).toBe('draft\n\nnew');
 expect(terminalDraft('draft','output',6)).toBeUndefined();
 expect(terminalDraft('draft',' ')).toBeUndefined();
});
