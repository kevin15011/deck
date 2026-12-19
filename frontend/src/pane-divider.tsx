import React,{useRef} from 'react';

export const defaultTerminalHeight=38;
export const defaultTerminalWidth=34;

export type PaneDividerVariant='terminal-bottom'|'terminal-left'|'conversation';

/** Direct manipulation is immediate: no tween may lag behind a pointer or key. */
export function PaneDivider({value,onChange,hidden,horizontal=false,variant}:{value:number;onChange:(value:number)=>void;hidden:boolean;horizontal?:boolean;variant?:PaneDividerVariant}){
 const drag=useRef<{id:number;origin:number;length:number}|undefined>(undefined);
 const kind=variant??(horizontal?'terminal-bottom':'conversation');
 const isHorizontal=kind==='terminal-bottom';
 const isTerminal=kind!=='conversation';
 const isLeftTerminal=kind==='terminal-left';
 const decrease=isHorizontal?'ArrowDown':'ArrowLeft',increase=isHorizontal?'ArrowUp':'ArrowRight';
 const min=isHorizontal?30:isLeftTerminal?20:25,max=isHorizontal?55:isLeftTerminal?60:75;
 const resetValue=isHorizontal?defaultTerminalHeight:isLeftTerminal?defaultTerminalWidth:50;
 const clamp=(next:number)=>Math.max(min,Math.min(max,next));
 const className='pane-divider'+(isTerminal?' terminal-divider':'')+(isLeftTerminal?' terminal-divider-left':'');
 const label=isHorizontal?'Terminal height':isLeftTerminal?'Terminal width':'Conversation width';
 const controls=isTerminal?'session-terminal-dock':'panel-conversation panel-activity';
 return <div className={className} role="separator" aria-label={label}
  aria-orientation={isHorizontal?'horizontal':'vertical'} aria-controls={controls}
  aria-valuemin={min} aria-valuemax={max} aria-valuenow={value} aria-valuetext={`${Math.round(value)}% ${isTerminal?'terminal':'conversation'}`} tabIndex={0} hidden={hidden}
  onKeyDown={e=>{if(![decrease,increase,'Home','End'].includes(e.key))return;e.preventDefault();onChange(e.key==='Home'?min:e.key==='End'?max:clamp(value+(e.key===decrease?-1:1)*2));}}
  onDoubleClick={()=>onChange(resetValue)}
  onPointerDown={e=>{if(e.button!==0)return;e.preventDefault();e.currentTarget.focus();const box=e.currentTarget.parentElement!.getBoundingClientRect();drag.current={id:e.pointerId,origin:isHorizontal?box.bottom:box.left,length:isHorizontal?box.height:box.width};e.currentTarget.setPointerCapture(e.pointerId);}}
  onPointerMove={e=>{const d=drag.current;if(d&&d.id===e.pointerId&&d.length>0)onChange(clamp((isHorizontal?d.origin-e.clientY:e.clientX-d.origin)/d.length*100));}}
  onPointerUp={e=>{if(drag.current?.id===e.pointerId){drag.current=undefined;e.currentTarget.releasePointerCapture(e.pointerId);}}}
  onPointerCancel={()=>{drag.current=undefined;}} onLostPointerCapture={()=>{drag.current=undefined;}}/>;
}
