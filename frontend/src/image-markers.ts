const marker = (position: number) => `[Image ${position}]`;

export function markerSpacing(left: string, right: string) {
 return { left: /[^\s([{]$/.test(left), right: /^[^\s.,!?;:)\]}]/.test(right) };
}

export function insertMarkers(value: string, start: number, end: number, positions: number[], clipboard = '') {
 const left = value.slice(0, start) + clipboard.replace(/\r\n?/g, '\n');
 const right = value.slice(end);
 const spacing = markerSpacing(left, right);
 const prefix = left + (spacing.left ? ' ' : '') + positions.map(marker).join(' ') + (spacing.right ? ' ' : '');
 return { text: prefix + right, caret: prefix.length };
}

export function recallPositions(existing: (string | undefined)[], incoming: string[]) {
 const ids = [...existing];
 return incoming.map(id => {
  const index = ids.indexOf(id);
  return index < 0 ? ids.push(id) : index + 1;
 });
}

// Index by the original attachment order. Zero removes a marker, missing entries are literal text.
export function remapMarkers(text: string, positions: number[], spacing?: ReturnType<typeof markerSpacing>) {
 let result = '', cursor = 0;
 for (const match of text.matchAll(/\[Image ([1-9]\d*)\]/g)) {
  const next = positions[Number(match[1]) - 1];
  if (next === undefined) continue;
  result += text.slice(cursor, match.index);
  cursor = match.index + match[0].length;
  if (next) result += marker(next);
  else if (spacing) {
   if (spacing.left && result.endsWith(' ')) result = result.slice(0, -1);
   if (spacing.right && text[cursor] === ' ') cursor++;
  }
  else if ((!result || /\s$/.test(result)) && text[cursor] === ' ') cursor++;
  else if (result.endsWith(' ') && (cursor === text.length || /[\s.,!?;:)]/.test(text[cursor]))) result = result.slice(0, -1);
 }
 return result + text.slice(cursor);
}
