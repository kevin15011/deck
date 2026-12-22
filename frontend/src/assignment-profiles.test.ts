import {expect, test} from 'bun:test';
import {readProfiles, addProfile, matchingProfile} from './assignment-profiles';

test('named snapshots survive serialization and switching without mutation', () => {
 const everyday = {lead:{runnerId:'codex',modelId:'a'},quality:{runnerId:'claude',modelId:'b',thinking:'high'}};
 const deep = {...everyday,lead:{runnerId:'codex',modelId:'c'}};
 const profiles = addProfile(addProfile([], ' Everyday ', everyday), 'Deep review', deep);
 everyday.lead.modelId = 'changed';
 const restored = readProfiles(JSON.stringify(profiles));
 expect(restored.map(p=>p.name)).toEqual(['Everyday','Deep review']);
 expect(restored[0].members.lead.modelId).toBe('a');
 expect(matchingProfile(restored, restored[1].members)?.name).toBe('Deep review');
 expect(matchingProfile(restored, restored[0].members)?.name).toBe('Everyday');
 expect(()=>addProfile(restored,'Everyday',deep)).toThrow();
 expect(()=>addProfile(restored,'  ',deep)).toThrow();
 expect(matchingProfile(restored, deep)).toBe(restored[1]);
 expect(matchingProfile(restored, {...deep,quality:{runnerId:'claude',modelId:'other'}})).toBeUndefined();
});

test('corrupt stored profiles are rejected',()=>{
 expect(readProfiles('broken')).toEqual([]);
 expect(readProfiles('{"name":"x"}')).toEqual([]);
 expect(readProfiles('[{"name":"x","members":{"lead":null}}]')).toEqual([]);
});
