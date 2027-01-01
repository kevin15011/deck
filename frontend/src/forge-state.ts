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

export type Scan={viewerLogin?:string;approved:number;assignedToViewer:number;partial:boolean};

export function assignmentNotice(scan:Scan|null|undefined,login:string|undefined){
 if(login&&scan?.viewerLogin===login&&scan.partial===false&&scan.approved>0&&scan.assignedToViewer===0){
  return `There are approved issues, but none are assigned to @${login}. Assign an issue to yourself to start work.`;
 }
}
