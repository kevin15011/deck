import type {MemberAssignment} from './api';
import {memberIds} from './last-assignments';

export const profilesKey = 'session.assignment-profiles';
export type AssignmentProfile = {name: string; members: Record<string, MemberAssignment>};

export function readProfiles(raw: string): AssignmentProfile[] {
 try {
  const parsed: unknown = JSON.parse(raw);
  if (!Array.isArray(parsed)) return [];
  return parsed.filter((p): p is AssignmentProfile => {
   if (!p || typeof p.name !== 'string' || !p.name.trim() || !p.members || typeof p.members !== 'object' || Array.isArray(p.members)) return false;
   return Object.entries(p.members).every(([role, v]) => {
    const a = v as MemberAssignment | null;
    return memberIds.includes(role) && !!a && typeof a.runnerId === 'string' && typeof a.modelId === 'string' &&
     (a.thinking === undefined || typeof a.thinking === 'string');
   });
  });
 } catch { return []; }
}

export function addProfile(profiles: AssignmentProfile[], name: string, members: AssignmentProfile['members']): AssignmentProfile[] {
 name = name.trim();
 if (!name) throw Error('Enter a profile name.');
 if (profiles.some(p => p.name.toLowerCase() === name.toLowerCase())) throw Error('A profile with this name already exists. Choose another name.');
 const existing = matchingProfile(profiles, members);
 if (existing) throw Error(`These assignments are already saved as “${existing.name}”. Select that profile instead.`);
 return [...profiles, {name, members: structuredClone(members)}];
}

export function matchingProfile(profiles: AssignmentProfile[], members: AssignmentProfile['members']): AssignmentProfile | undefined {
 return profiles.find(p => memberIds.every(role => {
  const a = p.members[role], b = members[role];
  return (a?.runnerId ?? '') === (b?.runnerId ?? '') && (a?.modelId ?? '') === (b?.modelId ?? '') && (a?.thinking ?? '') === (b?.thinking ?? '');
 }));
}
