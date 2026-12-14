export const messageByteLimit = 256 * 1024;
const encoder = new TextEncoder();

export function messageBytes(text: string) {
 return encoder.encode(text).byteLength;
}
