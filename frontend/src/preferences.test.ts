import {test,expect} from 'bun:test';
import {readPreference,savePreference,resolveFont,resolveTheme,resolveSplit,resolveContentMode,resolveChatWidth,resolveTerminalPosition,TERMINAL_POSITIONS,resolveQuotaRunners,QUOTA_RUNNERS,resolveSidebarPinned } from './preferences';
// Protects optional browser preferences: untrusted storage cannot prevent editing.
// Oracle: original defaults/25–75 bounds and legacy panel fallback; fails on unsafe reads/writes or invalid output.
test('appearance values validate and optional storage failure stays usable',()=>{
 for(const bad of [null,undefined,{},'invalid','']){expect(resolveFont(bad)).toBe('system');expect(resolveTheme(bad)).toBe('dark');}
 for(const bad of [null,{},'', 'NaN','Infinity'])expect(resolveSplit(bad)).toBe(50);
 expect(resolveSplit('12')).toBe(25);expect(resolveSplit('88')).toBe(75);expect(resolveSplit('62.5')).toBe(62.5);
 for(const bad of [null,{},'', 'invalid','conversation'])expect(resolveContentMode(bad)).toBe('both');
 for(const mode of ['chat','workspace','both'] as const)expect(resolveContentMode(mode)).toBe(mode);
 for(const bad of [null,{},'', 'invalid'])expect(resolveContentMode(bad,'true')).toBe('chat');
 for(const mode of ['chat','workspace','both'] as const)expect(resolveContentMode(mode,'true')).toBe(mode);
 for(const legacy of [null,{},'false',true])expect(resolveContentMode('invalid',legacy)).toBe('both');
 const broken=()=>{throw new Error('Storage disabled');};
 expect(readPreference('font',broken)).toBe('');expect(()=>savePreference('font','inter',broken)).not.toThrow();
 const values=new Map([['unrelated','retained']]);const storage=()=>({getItem:(k:string)=>values.get(k)??null,setItem:(k:string,v:string)=>{values.set(k,v);}});
 savePreference('font','geist',storage);expect(readPreference('font',storage)).toBe('geist');expect(values.get('unrelated')).toBe('retained');
});

test('chat width defaults safely and persists independently',()=>{
 for(const value of [undefined,null,{},true,760,'','invalid'])expect(resolveChatWidth(value)).toBe('compact');
 expect(resolveChatWidth('full')).toBe('full');
 expect(resolveChatWidth('compact')).toBe('compact');
 const values=new Map<string,string>();const storage=()=>({getItem:(k:string)=>values.get(k)??null,setItem:(k:string,v:string)=>{values.set(k,v);}});
 savePreference('chat-width','compact',storage);expect(resolveChatWidth(readPreference('chat-width',storage))).toBe('compact');
 expect(readPreference('theme',storage)).toBe('');
 const broken=()=>{throw Error('Storage unavailable');};expect(resolveChatWidth(readPreference('chat-width',broken))).toBe('compact');
 expect(()=>savePreference('chat-width','compact',broken)).not.toThrow();
});

test('terminal position defaults safely to bottom and persists independently',()=>{
 expect(TERMINAL_POSITIONS).toEqual([
  {id:'bottom',label:'Bottom'},
  {id:'right',label:'Right'},
  {id:'left',label:'Left'},
 ]);
 for(const value of [undefined,null,{},true,1,'','top','center','invalid'])expect(resolveTerminalPosition(value)).toBe('bottom');
 expect(resolveTerminalPosition('bottom')).toBe('bottom');
 expect(resolveTerminalPosition('right')).toBe('right');
 expect(resolveTerminalPosition('left')).toBe('left');
 const values=new Map([['deck2.chat-width','compact']]);
 const storage=()=>({getItem:(k:string)=>values.get(k)??null,setItem:(k:string,v:string)=>{values.set(k,v);}});
 savePreference('terminal-position','right',storage);
 expect(values.get('deck2.terminal-position')).toBe('right');
 expect(resolveTerminalPosition(readPreference('terminal-position',storage))).toBe('right');
 savePreference('terminal-position','left',storage);
 expect(resolveTerminalPosition(readPreference('terminal-position',storage))).toBe('left');
 expect(values.get('deck2.chat-width')).toBe('compact');
 const broken=()=>{throw Error('Storage unavailable');};
 expect(resolveTerminalPosition(readPreference('terminal-position',broken))).toBe('bottom');
 expect(()=>savePreference('terminal-position','right',broken)).not.toThrow();
});

test('sidebar pin preference takes precedence over legacy saved layout',()=>{
 expect(resolveSidebarPinned('', 'true')).toBe(false);
 expect(resolveSidebarPinned('', 'false')).toBe(true);
 expect(resolveSidebarPinned('true', 'true')).toBe(true);
 expect(resolveSidebarPinned('false', 'false')).toBe(false);
});

test('the six legacy appearance values copy once and Deck 2 values win', () => {
    const keys = ['theme', 'font', 'pane-split', 'sidebar-collapsed', 'content-mode', 'workspace-collapsed'];
    const values = new Map(keys.map(key => [`deck.${key}`, `legacy-${key}`]));
    values.set('deck2.theme', 'dark');
    values.set('deck.draft', 'legacy draft');
    const storage = () => ({
        getItem: (key: string) => values.get(key) ?? null,
        setItem: (key: string, value: string) => { values.set(key, value); },
    });
    expect(readPreference('theme', storage)).toBe('dark');
    for (const key of keys.slice(1)) expect(values.get(`deck2.${key}`)).toBe(`legacy-${key}`);
    expect(values.has('deck2.draft')).toBe(false);
    values.delete('deck2.font');
    values.set('deck.font', 'source changed');
    expect(readPreference('font', storage)).toBe('');
    savePreference('font', 'inter', storage);
    expect(values.get('deck.font')).toBe('source changed');
});

// Protects subscription usage display filter persistence: invalid/corrupt data defaults to all three while empty array stays valid.
test('quota runners preference defaults safely, allows empty selection and persists as JSON array', () => {
    expect(QUOTA_RUNNERS).toEqual([
        { id: 'claude', label: 'Claude' },
        { id: 'codex', label: 'Codex' },
        { id: 'agy', label: 'Antigravity' },
    ]);
    for (const bad of [
        undefined, null, {}, true, 42, '', '   ', '{invalid', 'null', '{}', '"claude"',
        '["unknown"]', '["antigravity"]', '["claude","unknown"]', '[123]',
    ]) {
        expect(resolveQuotaRunners(bad)).toEqual(['claude', 'codex', 'agy']);
    }
    expect(resolveQuotaRunners('[]')).toEqual([]);
    expect(resolveQuotaRunners('["codex"]')).toEqual(['codex']);
    expect(resolveQuotaRunners('["agy","claude"]')).toEqual(['claude', 'agy']);
    expect(resolveQuotaRunners('["claude","claude","agy"]')).toEqual(['claude', 'agy']);
    expect(resolveQuotaRunners('["claude","codex","agy"]')).toEqual(['claude', 'codex', 'agy']);
    const values = new Map([['unrelated', 'retained']]);
    const storage = () => ({
        getItem: (key: string) => values.get(key) ?? null,
        setItem: (key: string, value: string) => { values.set(key, value); },
    });
    savePreference('quota-runners', JSON.stringify(['codex', 'agy']), storage);
    expect(values.get('deck2.quota-runners')).toBe('["codex","agy"]');
    expect(resolveQuotaRunners(readPreference('quota-runners', storage))).toEqual(['codex', 'agy']);
    savePreference('quota-runners', JSON.stringify([]), storage);
    expect(values.get('deck2.quota-runners')).toBe('[]');
    expect(resolveQuotaRunners(readPreference('quota-runners', storage))).toEqual([]);
    expect(values.get('unrelated')).toBe('retained');
    const broken = () => { throw new Error('Storage unavailable'); };
    expect(resolveQuotaRunners(readPreference('quota-runners', broken))).toEqual(['claude', 'codex', 'agy']);
    expect(() => savePreference('quota-runners', '[]', broken)).not.toThrow();
    const first = resolveQuotaRunners(undefined) as string[];
    first.pop();
    expect(resolveQuotaRunners(undefined)).toEqual(['claude', 'codex', 'agy']);
});
