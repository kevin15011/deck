import type {EditTarget, SaveReply} from './api';

type Buffer = {target:EditTarget; original:string; text:string};
export type ReviewEdit = Buffer & (
 {phase:'clean'|'dirty'|'saving'} |
 {phase:'conflict'; currentDigest:string}
);

export function startEdit(target:EditTarget, text:string):ReviewEdit {
 return {phase:'clean',target,original:text,text};
}

export function changeEdit(edit:ReviewEdit, text:string):ReviewEdit {
 if (edit.phase === 'saving') return edit;
 if (edit.phase === 'conflict') return {...edit,text};
 return {...edit,text,phase:text === edit.original ? 'clean' : 'dirty'};
}

export function startSave(edit:ReviewEdit):ReviewEdit|undefined {
 return edit.phase === 'dirty' ? {...edit,phase:'saving'} : undefined;
}

export function finishSave(edit:ReviewEdit, reply:SaveReply):ReviewEdit|undefined {
 return reply.kind === 'conflict'
  ? {...edit,phase:'conflict',currentDigest:reply.digest}
  : undefined;
}
