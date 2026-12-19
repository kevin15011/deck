import {describe,expect,test} from 'bun:test';
import {macDeckShortcut} from './install-shortcut';

function extractPlistUrl(content:string):string|null{
 const match=content.match(/<dict>\s*<key>URL<\/key>\s*<string>([^<]*)<\/string>\s*<\/dict>/);
 return match?match[1]:null;
}

describe('macDeckShortcut',()=>{
 // Protects secret stripping: never embed paths, queries, codes, launch capabilities, or fragments.
 test('strips path, query, launch capability, code, and fragment down to normalized origin plus slash',()=>{
  const result=macDeckShortcut('https://deck.example.com:8443/sessions/abc?code=secret-code&launch=cap-token#frag-secret');
  expect(result).not.toBeNull();
  expect(result!.filename).toBe('Deck.webloc');
  expect(result!.mime).toBe('application/x-plist');
  expect(result!.content).toContain('<?xml version="1.0" encoding="UTF-8"?>');
  expect(result!.content).toContain('<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">');
  expect(result!.content).toContain('<plist version="1.0">');
  expect(result!.content.match(/<key>/g)?.length).toBe(1);
  expect(result!.content.match(/<string>/g)?.length).toBe(1);
  const url=extractPlistUrl(result!.content);
  expect(url).toBe('https://deck.example.com:8443/');
  expect(url).not.toContain('?');
  expect(url).not.toContain('#');
  for(const leaked of ['sessions','abc','code','secret-code','launch','cap-token','frag-secret']){
   expect(result!.content).not.toContain(leaked);
  }
 });

 // Protects origin normalization across schemes, casing, default ports, bare origins, and loopback hosts.
 test('normalizes safe http and https origins and always appends a single trailing slash',()=>{
  const cases:[string,string][]=[
   ['https://deck.example.com','https://deck.example.com/'],
   ['HTTPS://DECK.EXAMPLE.COM:443/private?token=1','https://deck.example.com/'],
   ['HTTP://LOCALHOST:80/app#state','http://localhost/'],
   ['http://127.0.0.1:4040/session/1?a=b','http://127.0.0.1:4040/'],
   ['http://[::1]:8080/ui?code=xyz','http://[::1]:8080/'],
   ['https://deck.example.com/@user/profile?email=a@b.example#tag@1','https://deck.example.com/'],
  ];
  for(const [input,expected] of cases){
   const result=macDeckShortcut(input);
   expect(result).not.toBeNull();
   expect(extractPlistUrl(result!.content)).toBe(expected);
  }
 });

 // Protects against embedding or accepting credentials in shortcut targets.
 test('rejects URLs with credentials or empty userinfo delimiters',()=>{
  const inputs=[
   'https://alice:s3cr3t@deck.example.com/',
   'https://alice@deck.example.com/',
   'https://:s3cr3t@deck.example.com/',
   'https://@deck.example.com/',
   'https://:@deck.example.com/',
   'https://user%3Apass@deck.example.com/path',
   'http://admin:pass@127.0.0.1:4040/',
  ];
  for(const input of inputs){
   expect(macDeckShortcut(input)).toBeNull();
  }
 });

 // Protects against executable, local-file, or non-browser schemes.
 test('rejects non-http(s) schemes',()=>{
  const inputs=[
   'javascript:alert(1)',
   'data:text/html,<script>alert(1)</script>',
   'file:///etc/passwd',
   'ftp://deck.example.com/',
   'ws://deck.example.com/',
   'wss://deck.example.com/',
   'mailto:test@example.com',
   'blob:https://deck.example.com/550e8400-e29b-41d4-a716-446655440000',
   'about:blank',
  ];
  for(const input of inputs){
   expect(macDeckShortcut(input)).toBeNull();
  }
 });

 // Protects against malformed inputs and parser-smuggled whitespace/control characters.
 test('rejects malformed URLs, missing authority slashes, and control characters',()=>{
  const inputs=[
   '',
   '   ',
   '/sessions/123',
   'deck.example.com',
   'https:deck.example.com',
   'https:/deck.example.com',
   'https:///deck.example.com',
   'https://deck.example.com:99999/',
   'https://deck.example.com:abc/',
   ' https://deck.example.com/',
   'https://deck.example.com/ ',
   'https://deck.example.com/\r\n',
   'https://deck.example.com\n/foo',
   'https://deck.example.com\t/foo',
  ];
  for(const input of inputs){
   expect(macDeckShortcut(input)).toBeNull();
  }
 });

 // Protects XML well-formedness when an origin carries XML-significant characters allowed by URL parsing.
 test('escapes XML metacharacters in the plist URL string',()=>{
  const input="https://a&b'c.example/path?secret=1";
  const result=macDeckShortcut(input);
  expect(result).not.toBeNull();
  expect(extractPlistUrl(result!.content)).toBe('https://a&amp;b&apos;c.example/');
  expect(result!.content).not.toContain('secret');
 });
});
