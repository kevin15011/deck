const XML_ENTITIES:Record<string,string>={
 '&':'&amp;',
 '<':'&lt;',
 '>':'&gt;',
 '"':'&quot;',
 "'":'&apos;',
};

function escapeXml(value:string):string{
 return value.replace(/[&<>"']/g,(char)=>XML_ENTITIES[char]);
}

export function macDeckShortcut(href:string):{filename:string;mime:string;content:string}|null{
 if(typeof href!=='string'||!href||href.trim()!==href||/[\u0000-\u001f\u007f]/.test(href))return null;
 if(!/^https?:\/\//i.test(href))return null;
 const schemeEnd=href.indexOf('://');
 const authority=href.slice(schemeEnd+3).split(/[/?#\\]/,1)[0];
 if(!authority||authority.includes('@'))return null;
 let parsed:URL;
 try{
  parsed=new URL(href);
 }catch{
  return null;
 }
 if(parsed.protocol!=='http:'&&parsed.protocol!=='https:')return null;
 if(parsed.username||parsed.password)return null;
 if(!parsed.hostname||parsed.origin==='null')return null;
 const url=`${parsed.origin}/`;
 return {
  filename:'Deck.webloc',
  mime:'application/x-plist',
  content:[
   '<?xml version="1.0" encoding="UTF-8"?>',
   '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
   '<plist version="1.0">',
   '<dict>',
   '\t<key>URL</key>',
   `\t<string>${escapeXml(url)}</string>`,
   '</dict>',
   '</plist>',
   '',
  ].join('\n'),
 };
}
