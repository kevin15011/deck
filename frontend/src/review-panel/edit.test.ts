import {expect,test} from 'bun:test';
import {changeEdit,finishSave,startEdit,startSave} from './edit';

const target = {path:'src/file.ts',baseDigest:'loaded'};
const conflict = {kind:'conflict',digest:'current'} as const;

test('Review tracks dirty, saving and saved content and allows reverting to clean', () => {
 const clean = startEdit(target,'original\r\n');
 expect(clean.phase).toBe('clean');
 const dirty = changeEdit(clean,'draft\r\n');
 expect(dirty.phase).toBe('dirty');
 expect(changeEdit(dirty,clean.text).phase).toBe('clean');
 const saving = startSave(dirty);
 expect(saving?.phase).toBe('saving');
 expect(startSave(saving!)).toBeUndefined();
 expect(changeEdit(saving!,'other')).toBe(saving!);
 expect(finishSave(saving!,{kind:'saved',digest:'new'})).toBeUndefined();
});

test('A save conflict preserves the draft and the original digest', () => {
 const saving = startSave(changeEdit(startEdit(target,'before'),'draft'))!;
 const failed = finishSave(saving,conflict)!;
 expect(failed).toMatchObject({phase:'conflict',text:'draft',target,currentDigest:'current'});
 expect(startSave(failed)).toBeUndefined();
 expect(changeEdit(failed,'continued')).toMatchObject({phase:'conflict',text:'continued',target});
});
