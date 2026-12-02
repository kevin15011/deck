import {expect,test} from 'bun:test';
import {renderToStaticMarkup} from 'react-dom/server';
import {SkillsLoaded} from './skills-loaded';

// Protects the delivery grouping: only the skill that loaded references can
// expand, and its disclosure contains the recorded resource paths.
test('groups reference paths under their loaded skill',()=>{
 const html=renderToStaticMarkup(<SkillsLoaded skills={[
  {name:'deck-verification',references:[]},
  {name:'archify',references:['examples/flow.json','references/guide.md']},
 ]}/>);
 expect(html).toContain('Skills loaded');
 expect(html).toContain('deck-verification');
 const disclosures=Array.from(html.matchAll(/<details>(.*?)<\/details>/gs),match=>match[1]);
 expect(disclosures).toHaveLength(1);
 expect(disclosures[0]).toContain('archify');
 expect(disclosures[0]).toContain('examples/flow.json');
 expect(disclosures[0]).toContain('references/guide.md');
});

// Protects against suggesting the runner did no skill reads when the packaged
// delivery ledger is empty or the host predates the projection.
test('keeps empty Lead turns quiet and describes missing attempt evidence',()=>{
 for(const skills of [undefined,[]]){
  expect(renderToStaticMarkup(<SkillsLoaded skills={skills}/>)).toBe('');
  expect(renderToStaticMarkup(<SkillsLoaded skills={skills} showEmpty/>)).toContain('No packaged load recorded');
 }
});
