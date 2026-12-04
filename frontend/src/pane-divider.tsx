import React,{useRef} from 'react';

export const defaultTerminalHeight=38;

/** Direct manipulation is immediate: no tween may lag behind a pointer or key. */
export function PaneDivider({value,onChange,hidden,horizontal=false}:{value:number;onChange:(value:number)=>void;hidden:boolean;horizontal?:boolean}){
 const drag=useRef<{id:number;origin:number;length:number}|undefined>(undefined);
 const decrease=horizontal?'ArrowDown':'ArrowLeft',increase=horizontal?'ArrowUp':'ArrowRight';
 const min=horizontal?30:25,max=horizontal?55:75;
 const clamp=(next:number)=>Math.max(min,Math.min(max,next));
 return <div className={'pane-divider'+(horizontal?' terminal-divider':'')} role="separator" aria-label={horizontal?'Terminal height':'Conversation width'}
  aria-orientation={horizontal?'horizontal':'vertical'} aria-controls={horizontal?'session-terminal-dock':'panel-conversation panel-activity'}
  aria-valuemin={min} aria-valuemax={max} aria-valuenow={value} aria-valuetext={`${Math.round(value)}% ${horizontal?'terminal':'conversation'}`} tabIndex={0} hidden={hidden}
  onKeyDown={e=>{if(![decrease,increase,'Home','End'].includes(e.key))return;e.preventDefault();onChange(e.key==='Home'?min:e.key==='End'?max:clamp(value+(e.key===decrease?-1:1)*2));}}
  onDoubleClick={()=>onChange(horizontal?defaultTerminalHeight:50)}
  onPointerDown={e=>{if(e.button!==0)return;e.preventDefault();e.currentTarget.focus();const box=e.currentTarget.parentElement!.getBoundingClientRect();drag.current={id:e.pointerId,origin:horizontal?box.bottom:box.left,length:horizontal?box.height:box.width};e.currentTarget.setPointerCapture(e.pointerId);}}
  onPointerMove={e=>{const d=drag.current;if(d&&d.id===e.pointerId&&d.length>0)onChange(clamp((horizontal?d.origin-e.clientY:e.clientX-d.origin)/d.length*100));}}
  onPointerUp={e=>{if(drag.current?.id===e.pointerId){drag.current=undefined;e.currentTarget.releasePointerCapture(e.pointerId);}}}
  onPointerCancel={()=>{drag.current=undefined;}} onLostPointerCapture={()=>{drag.current=undefined;}}/>;
}
