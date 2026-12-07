import type {ITerminalOptions, ITheme, Terminal} from '@xterm/xterm';
import type {FitAddon} from '@xterm/addon-fit';

export type TerminalSize = {cols:number;rows:number};

const dark: ITheme = {
 background:'#141819',foreground:'#fff3e6',cursor:'#ffb08f',cursorAccent:'#141819',
 selectionBackground:'#66504a',selectionInactiveBackground:'#464044',
 black:'#262c30',red:'#f28482',green:'#88cda4',yellow:'#e8c17b',
 blue:'#8fb8f5',magenta:'#dba0d8',cyan:'#81cdd2',white:'#ddd4ca',
 brightBlack:'#8d969c',brightRed:'#ffaea8',brightGreen:'#b1ecc7',brightYellow:'#ffdb9e',
 brightBlue:'#b7d3ff',brightMagenta:'#f5c0f0',brightCyan:'#a9e5ec',brightWhite:'#fff8f0',
};
const light: ITheme = {
 background:'#fffaf4',foreground:'#292320',cursor:'#90422d',cursorAccent:'#fffaf4',
 selectionBackground:'#ded0e6',selectionInactiveBackground:'#e8dfe9',
 black:'#302a27',red:'#a72536',green:'#216340',yellow:'#845612',
 blue:'#235ba2',magenta:'#833b81',cyan:'#20666c',white:'#71645a',
 brightBlack:'#71645a',brightRed:'#bf3e49',brightGreen:'#287a50',brightYellow:'#916418',
 brightBlue:'#346bb3',brightMagenta:'#96468f',brightCyan:'#27787e',brightWhite:'#5a4c44',
};

export function terminalTheme(container: HTMLElement): ITheme {
 const root=container.ownerDocument.documentElement;
 return getComputedStyle(root).colorScheme==='light'?light:dark;
}

export const terminalOptions: ITerminalOptions = {
 cursorBlink:true,cursorInactiveStyle:'outline',scrollback:3500,convertEol:false,
 fontFamily:'ui-monospace, SFMono-Regular, Consolas, monospace',
 fontSize:13,lineHeight:1,letterSpacing:0,
};

export function openTerminal(term: Terminal, container: HTMLElement) {
 const document=container.ownerDocument;
 const nonce=document.querySelector<HTMLScriptElement>('script[type="module"][src="/app.js"]')?.nonce;
 if(!nonce){term.open(container);return;}

 // xterm 6 creates its renderer and scrollbar styles synchronously in open()
 // and reuses them for resizes and theme changes. Set the nonce before insertion.
 const ownCreateElement=Object.getOwnPropertyDescriptor(document,'createElement');
 const createElement=document.createElement;
 document.createElement=function(name:string, options?:ElementCreationOptions){
  const element=createElement.call(document,name,options);
  if(name==='style')element.nonce=nonce;
  return element;
 };
 try{term.open(container);}
 finally{
  if(ownCreateElement)Object.defineProperty(document,'createElement',ownCreateElement);
  else Reflect.deleteProperty(document,'createElement');
 }
}

export function fitTerminal(term:Terminal, fit:FitAddon): TerminalSize|undefined {
 const size=fit.proposeDimensions();
 if(!size||!Number.isFinite(size.cols)||!Number.isFinite(size.rows))return;
 // The host accepts at most 500 cells in either dimension.
 if(size.cols>500||size.rows>500)term.resize(Math.min(size.cols,500),Math.min(size.rows,500));
 else fit.fit();
 return {cols:term.cols,rows:term.rows};
}
