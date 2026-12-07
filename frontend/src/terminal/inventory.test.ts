import {expect,test} from 'bun:test';
import {countOpenTerminals,type TerminalInfo} from './inventory';

test('counts live terminals in the selected project and across the host',()=>{
 const open={id:'shell',cwd:'/project',projectId:'selected',busy:false};
 const items:TerminalInfo[]=[
  open,
  {...open,id:'waiting',busy:true,waiting:true,exit:null},
  {...open,id:'completed',exit:{code:0,signal:null}},
  {...open,id:'stopped',exit:{code:null,signal:15}},
  {...open,id:'other',projectId:'another'},
  {...open,id:'unassigned',projectId:null},
 ];
 expect(countOpenTerminals(items,'selected')).toBe(2);
 expect(countOpenTerminals(items,'empty')).toBe(0);
 expect(countOpenTerminals(items)).toBe(4);
 expect(countOpenTerminals([])).toBe(0);
});
