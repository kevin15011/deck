import { UpdateSettings, useUpdates } from './updates';
import { usePushNotifications, NotificationsDialog } from './push-notifications';
import { useAutoCompact } from './auto-compact';
import { WorkspaceDialog } from './workspace-dialogs';
import { ImagePreview, type Preview } from './images';
import { Appearance, AgentSettings } from './appearance';
import { useInstallDeck } from './install-settings';
import { savePreference } from './preferences';
import { gsap } from 'gsap';
import React, { useState } from 'react';
import type { Workspace } from './api';

type AppDialogsProps = {
 installDeck: ReturnType<typeof useInstallDeck>;
 w: Workspace | undefined;
 connected: boolean;
 autoCompact: ReturnType<typeof useAutoCompact>;
 notifications: ReturnType<typeof usePushNotifications>;
 notificationsOpen: boolean;
 setNotificationsOpen: React.Dispatch<React.SetStateAction<boolean>>;
 selected: string;
 preview: Preview | undefined;
 setPreview: React.Dispatch<React.SetStateAction<Preview | undefined>>;
 creationProject: string;
 sessionDialog: 'new' | 'assignments' | 'transition' | null;
 setSessionDialog: React.Dispatch<React.SetStateAction<'new' | 'assignments' | 'transition' | null>>;
 dictationSettings: boolean;
 setDictationSettings: React.Dispatch<React.SetStateAction<boolean>>;
 updateSettings: boolean;
 setUpdateSettings: React.Dispatch<React.SetStateAction<boolean>>;
 updates: ReturnType<typeof useUpdates>;
 chatWidth: import('./preferences').ChatWidth;
 setChatWidth: React.Dispatch<React.SetStateAction<import('./preferences').ChatWidth>>;
 terminalPosition: import('./preferences').TerminalPosition;
 onTerminalPosition: (value: import('./preferences').TerminalPosition) => void;
 quotaRunners: readonly import('./quota-types').QuotaRunner[];
 setQuotaRunners: React.Dispatch<React.SetStateAction<readonly import('./quota-types').QuotaRunner[]>>;
 settingsOpen: boolean;
 setSettingsOpen: React.Dispatch<React.SetStateAction<boolean>>;
 font:
  | 'system'
  | 'inter'
  | 'geist'
  | 'jetbrains-mono'
  | 'fira-code'
  | 'nunito-sans'
  | 'space-grotesk'
  | 'source-serif-4'
  | 'lora'
  | 'ibm-plex-mono';
 setFont: React.Dispatch<
  React.SetStateAction<
   | 'system'
   | 'inter'
   | 'geist'
   | 'jetbrains-mono'
   | 'fira-code'
   | 'nunito-sans'
   | 'space-grotesk'
   | 'source-serif-4'
   | 'lora'
   | 'ibm-plex-mono'
  >
 >;
 theme:
  | 'dark'
  | 'light'
  | 'green'
  | 'eva01'
  | 'cyberpunk'
  | 'github'
  | 'github-light'
  | 'one-dark-pro'
  | 'one-dark-blood'
  | 'dracula'
  | 'catppuccin-mocha'
  | 'catppuccin-latte'
  | 'tokyo-night'
  | 'nord'
  | 'gruvbox-dark'
  | 'monokai-pro'
  | 'rose-pine'
  | 'night-owl'
  | 'solarized-light';
 setTheme: React.Dispatch<
  React.SetStateAction<
   | 'dark'
   | 'light'
   | 'green'
   | 'eva01'
   | 'cyberpunk'
   | 'github'
   | 'github-light'
   | 'one-dark-pro'
   | 'one-dark-blood'
   | 'dracula'
   | 'catppuccin-mocha'
   | 'catppuccin-latte'
   | 'tokyo-night'
   | 'nord'
   | 'gruvbox-dark'
   | 'monokai-pro'
   | 'rose-pine'
   | 'night-owl'
   | 'solarized-light'
  >
 >;
 reveal: React.RefObject<{
  select(
   theme: import('./preferences').Theme,
   bounds: { readonly left: number; readonly top: number; width: number; height: number },
  ): void;
  cancel: () => void;
  dispose(): void;
 } | null>;
 root: React.RefObject<HTMLDivElement | null>;
 narrow: boolean;
 conversation: Workspace['sessions'][number] | undefined;
 selectedProject: Workspace['sessions'][number]['project'];
 sessionSaved: (id: string) => Promise<void>;
};

export function AppDialogs({
 installDeck,
 w,
 connected,
 autoCompact,
 notifications,
 notificationsOpen,
 setNotificationsOpen,
 selected,
 preview,
 setPreview,
 creationProject,
 sessionDialog,
 setSessionDialog,
 dictationSettings,
 setDictationSettings,
 updateSettings,
 setUpdateSettings,
 updates,
 chatWidth,
 setChatWidth,
 terminalPosition,
 onTerminalPosition,
 quotaRunners,
 setQuotaRunners,
 settingsOpen,
 setSettingsOpen,
 font,
 setFont,
 theme,
 setTheme,
 reveal,
 root,
 narrow,
 conversation,
 selectedProject,
 sessionSaved,
}: AppDialogsProps) {
 React.useEffect(() => {
  if (!settingsOpen) setDictationSettings(false);
 }, [settingsOpen, setDictationSettings]);
 const target = sessionDialog === 'transition' ? conversation?.project
  : w?.projects?.find(project => project.id === creationProject);
 const trusted = target && (w?.project_trust?.[target.id] ?? (target.root === w?.project && w.trusted));
 return (
  <>
   <Appearance
    applicationOnOpen={updateSettings}
    updates={
     <UpdateSettings
      {...updates}
      sessionNames={new Map(w?.sessions.map((session) => [session.id, session.title]))}
     />
    }
    installDeck={installDeck}
    resources={
     w ? (
      <AgentSettings
       autoCompact={autoCompact}
       w={w}
       connected={connected}
       projectId={w.sessions.find((s) => s.id === selected)?.project?.id}
      />
     ) : null
    }
    notifications={notifications}
    dictation={dictationSettings}
    open={settingsOpen}
    narrow={narrow}
    theme={theme}
    font={font}
    chatWidth={chatWidth}
    onChatWidth={(value) => {
     const node = root.current;
     if (!node || value === chatWidth) return;
     const column = node.querySelector<HTMLElement>(
      '.app-body:not([hidden]) .conversation>.transcript-window, .history-view .conversation>.history-content',
     );
     const current = column?.getBoundingClientRect().width;
     gsap.killTweensOf(node, '--chat-column-width');
     savePreference('chat-width', value);
     setChatWidth(value);
     if (current !== undefined) {
      // Start at the current visual width; the effect retargets after layout commits.
      node.style.setProperty('--chat-column-width', current + 'px');
     }
    }}
    quotaRunners={quotaRunners}
    terminalPosition={terminalPosition}
    onTerminalPosition={onTerminalPosition}
    onQuotaRunners={(value) => {
     savePreference('quota-runners', JSON.stringify(value));
     setQuotaRunners(value);
    }}
    onTheme={(value, bounds) => {
     reveal.current?.select(value, bounds);
     setTheme(value);
    }}
    onFont={setFont}
    onBack={() => {
     setSettingsOpen(false);
     setUpdateSettings(false);
    }}
   />
   <>
    {notificationsOpen && (
     <NotificationsDialog settings={notifications} onClose={() => setNotificationsOpen(false)} />
    )}
   </>
   <WorkspaceDialog
    project={target} trusted={trusted}
    transitionSource={sessionDialog === 'transition' ? conversation : undefined}
    projectId={
     sessionDialog === 'assignments' || sessionDialog === 'transition' ? selectedProject?.id : creationProject
    }
    open={sessionDialog !== null}
    session={sessionDialog === 'assignments' ? conversation : undefined}
    onClose={() => setSessionDialog(null)}
    onSaved={(id) => void sessionSaved(id)}
   />
   <ImagePreview image={preview} onClose={() => setPreview(undefined)} />
  </>
 );
}

export function useSessionDialogState() {
 const [creationProject, setCreationProject] = useState('');
 const [sessionDialog, setSessionDialog] = useState<'new' | 'assignments' | 'transition' | null>(null);
 return { creationProject, setCreationProject, sessionDialog, setSessionDialog };
}

export function useAppDialogSettings() {
 const [notificationsOpen, setNotificationsOpen] = useState(false);
 const [dictationSettings, setDictationSettings] = useState(false);
 const [updateSettings, setUpdateSettings] = useState(false);
 const updates = useUpdates();
 return {
  notificationsOpen,
  setNotificationsOpen,
  dictationSettings,
  setDictationSettings,
  updateSettings,
  setUpdateSettings,
  updates,
 };
}
