export type Reply<T>={status:string;data?:T};

// A failed write may have committed on either side. Never return the old
// editable form or repeat the action if the read also fails.
export async function saveAndRead<T>(call:(body?:unknown)=>Promise<Reply<T>>,body?:unknown){
 const attempt=async(input?:unknown):Promise<Reply<T>>=>{
  try{return await call(input);}catch{return {status:'unknown'};}
 };
 const first=await attempt(body);
 const error=first.status==='ok'?'':first.status;
 if(!body||!error)return {data:first.data,error};
 const current=await attempt();
 return {data:current.data,error};
}

export function viewerLogin(value:unknown){
 return typeof value==='string'&&value.length<=128&&value.trim()&&!value.includes('\0')?value:undefined;
}
