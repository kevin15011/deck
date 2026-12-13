import {test,expect} from 'bun:test';
import {changes} from './change';
import {API,receipt} from './api';
// Runtime boundary: malformed or foreign check projections cannot be rendered
// as verified state. Oracle: lifecycle API requires attributable typed evidence.
const c={request:{id:'change',session:'session',intent:'Feature',acceptance:'Required examples',scope:['source.py'],check:'checks.py',command_source:'project.json'},revision:1,owner:'lead',roots:[],completion:'incomplete',reviews:[],findings:[],artifacts:[]};
test('typed lifecycle projection accepts pending intent and refuses untyped evidence',()=>{
 expect(changes({api:API,changes:[c]})[0]?.completion).toBe('incomplete');
 for(const value of [null,{api:API-1,changes:[]},{api:API,changes:[{...c,request:{}}]},{api:API,changes:[{...c,reviews:[{exit_code:0}]}]},{api:API,changes:[{...c,findings:[{severity:'major'}]}]}])expect(()=>changes(value)).toThrow();
});

const nativeCommand={
 item:'check',command:'/usr/bin/python3 -I -B checks.py',cwd:'/project',
 exit_code:0,duration_ms:42,thread:'native-thread',turn:'native-turn',
};
const review={
 id:'review',owner:'quality',phase:'verify',
 candidate:{id:'candidate',inputs:{'source.py':'digest'}},
 native_session:'native-thread',native_turn:'native-turn',model:'review-model',
 commands:[nativeCommand],report:'Checks passed',treatment:null,
 delivery:'Review delivery',prompt:'Review prompt',
};

test('lifecycle projection returns a full review with native command evidence',()=>{
 const projection=[{...c,reviews:[review]}];
 expect(changes({api:API,changes:projection})).toBe(projection);
});

test('lifecycle projection rejects a full review with a string exit code',()=>{
 const invalidReview={...review,commands:[{...nativeCommand,exit_code:'0'}]};
 expect(()=>changes({api:API,changes:[{...c,reviews:[invalidReview]}]}))
  .toThrow('Invalid review or native check evidence');
});
