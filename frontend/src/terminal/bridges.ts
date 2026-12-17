import {createContext} from 'react';
import type {TerminalInfo} from './inventory';

export const RunInTerminal=createContext<((snippet:string)=>void)|undefined>(undefined);
export type PasteRequest={id:number;snippet:string};

export function terminalPasteTarget(selected:TerminalInfo|undefined, terminals:readonly TerminalInfo[]):TerminalInfo|undefined{
 if(selected&&!selected.exit&&!selected.busy)return selected;
 return terminals.find(item=>!item.exit&&!item.busy);
}

export class TerminalPasteNeedsMode extends Error {
 constructor(){super('The shell must support bracketed paste for multiline or tab-indented snippets.');}
}

export function terminalPaste(snippet:string, bracketed:boolean):string {
 const text=snippet.replace(/\r\n?/g,'\n').replace(/\n$/,'');
 // Control characters can invoke line-editor or application shortcuts.
 if(!text || /[\x00-\x09\x0b-\x1f\x7f-\x9f\u2028\u2029]/.test(text.replace(/\t/g,' '))){
  throw new Error('This snippet contains unsupported terminal control characters.');
 }
 // Tabs can trigger completion and newlines can submit shell input.
 if(/[\n\t]/.test(text)){
  if(!bracketed)throw new TerminalPasteNeedsMode();
  return '\x1b[200~'+text+'\x1b[201~';
 }
 return text;
}

export function terminalDraft(draft:string,output:string,limit?:number):string|undefined{
 if(!output.trim())return;
 const separator=draft?'\n\n':'';
 if(limit===undefined)return draft+separator+output;
 const remaining=limit-draft.length-separator.length;
 if(remaining<=0)return;
 return draft+separator+output.slice(-remaining);
}
