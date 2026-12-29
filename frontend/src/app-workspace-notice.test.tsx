import React from 'react';
import {expect, test} from 'bun:test';
import {WorkspaceNotice} from './app-workspace';
import {imageProblem} from './images';

type Control = React.ReactElement<{children?: React.ReactNode; onClick?: () => void}>;
function buttons(node: React.ReactNode): Control[] {
 return React.Children.toArray(node).flatMap(child => {
  if (!React.isValidElement<Control['props']>(child)) return [];
  return child.type === 'button' ? [child] : buttons(child.props.children);
 });
}

test('only a visible image rejection dismisses without retrying the connection', () => {
 const rejected = imageProblem({name:'photo.heic', type:'image/heic', size:12}, 0, 0)! + ' Your text is retained.';
 for (const [error, workspaceError, retry] of [[rejected, '', false], ['Upload failed', '', true], [rejected, 'Disconnected', true]] as const) {
  let retried = false, cleared = '';
  const controls = buttons(WorkspaceNotice({
   authError:'', pairingRequired:false, setPairingRequired:()=>{}, error, workspaceError,
   workspaceUpdating:false, denied:{current:false}, setRetry:()=>{retried=true;},
   setError:value=>{if(value==='') cleared='error';},
   setWorkspaceError:value=>{if(value==='') cleared='workspace';},
  }));
  expect(controls.some(button=>button.props.children==='Reconnect')).toBe(retry);
  controls.find(button=>button.props.children==='Dismiss')!.props.onClick!();
  expect(retried).toBe(retry);
  expect(cleared).toBe(workspaceError?'workspace':'error');
 }
});
