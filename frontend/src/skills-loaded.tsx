import type {LoadedSkill} from './api';

export function SkillsLoaded({skills,showEmpty=false}:{skills?:LoadedSkill[];showEmpty?:boolean}){
 if(!skills?.length)return showEmpty?<p className="skills-loaded muted">No packaged load recorded</p>:null;
 return <section className="skills-loaded" aria-label="Skills loaded">
  <div className="skills-loaded-label">Skills loaded</div>
  <ul className="skills-loaded-list" role="list">
   {skills.map(({name,references})=><li key={name} className="skills-loaded-chip">
    {references.length?<details>
     <summary>{name} <span className="muted">({references.length})</span></summary>
     <ul>{references.map(path=><li key={path}>{path}</li>)}</ul>
    </details>:name}
   </li>)}
  </ul>
 </section>;
}
