import {useCallback, useLayoutEffect, useState, type Dispatch, type SetStateAction} from 'react';
import {readPreference, savePreference} from './preferences';

// Use the same host/project/session owner as the draft. Changing the key
// must restore the value before children render or run terminal effects.
export function useLayoutPreference<T>(
 scope: string, name: string, parse: (stored: string) => T,
 serialize: (value: T) => string = String,
): [T, Dispatch<SetStateAction<T>>] {
 const key = scope && scope + '.layout.' + name;
 const read = () => ({key, value: parse(key ? readPreference(key) : ''), changed: false});
 const [entry, setEntry] = useState(read);
 if (entry.key !== key) setEntry(read());

 const setValue = useCallback<Dispatch<SetStateAction<T>>>(next => {
  setEntry(current => {
   // Ignore delayed callbacks from a terminal that is no longer mounted.
   if (current.key !== key) return current;
   const value = typeof next === 'function' ? (next as (old: T) => T)(current.value) : next;
   return Object.is(current.value, value) ? current : {key, value, changed: true};
  });
 }, [key]);

 useLayoutEffect(() => {
  if (key && entry.key === key && entry.changed) savePreference(key, serialize(entry.value));
 }, [key, entry, serialize]);
 return [entry.value, setValue];
}

export function storedFlag(value: string) { return value === 'true'; }
