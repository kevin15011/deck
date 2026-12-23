import {useEffect,useMemo,useState} from 'react';
import {sameFolder,type Workspace} from './api';
import {clearReviewCache,createReviewStore,useReviewStore} from './review-panel/store';

type Conversation=Workspace['sessions'][number];
type ConversationReviewOptions={
 w:Workspace|undefined;
 conversation:Conversation|undefined;
 selectedProject:Conversation['project'];
 selected:string;
 previousFolder:boolean;
 denied:boolean;
 connected:boolean;
 reviewVisible:boolean;
};

export function useConversationReview({
 w,conversation,selectedProject,selected,previousFolder,denied,connected,reviewVisible,
}:ConversationReviewOptions){
 const reviewBinding=w&&conversation?JSON.stringify([w.host_id,selectedProject?.id??w.project,selectedProject?.identity??null,selected]):'';
 const reviewScope=previousFolder||denied||!reviewBinding?'':reviewBinding;
 const reviewStore=useMemo(()=>createReviewStore(reviewScope,selected),[reviewScope,selected]);
 useEffect(()=>{if(!reviewScope&&reviewBinding)clearReviewCache(reviewBinding);},[reviewScope,reviewBinding]);
 const relatedSessions=new Set(w?.sessions.filter(s=>selectedProject
  ?s.project?.id===selectedProject.id&&sameFolder(s.project.identity,selectedProject.identity)
  :s.id===selected).map(s=>s.id));
 const reviewActivity=JSON.stringify([
  w?.receipts.filter(r=>relatedSessions.has(r.session)).map(r=>[r.id,r.attempt,r.phase]),
  w?.tasks.filter(t=>relatedSessions.has(t.session)).map(t=>[t.id,t.attempts.at(-1)?.id,t.attempts.at(-1)?.phase]),
 ]);
 const changedFiles=useReviewStore(reviewScope,reviewStore,connected,reviewVisible,reviewActivity);
 const [reviewLoaded,setReviewLoaded]=useState(false);
 useEffect(()=>{if(reviewVisible)setReviewLoaded(true);},[reviewVisible]);
 return {reviewScope,reviewStore,changedFiles,reviewLoaded};
}
