import { useLayoutPreference } from './session-layout';
import { createThemeReveal } from './theme-reveal';
import {
 readPreference,
 savePreference,
 resolveTheme,
 resolveFont,
 resolveSplit,
 resolveChatWidth,
 resolveContentMode,
 resolveSidebarPinned,
} from './preferences';
import { gsap } from 'gsap';
import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useEntrances } from './motion';
import { useActiveIndicator } from './view-motion';

export function useAppLayout(scope: string) {
 const [settingsOpen, setSettingsOpen] = useState(false),
  [font, setFont] = useState(() => resolveFont(readPreference('font')));
 const [split] = useLayoutPreference(scope, 'pane-split', value => resolveSplit(value || readPreference('pane-split')));
 const [theme, setTheme] = useState(() => resolveTheme(readPreference('theme'))),
  [nav, setNav] = useState(false);
 // Previous browser preferences seed untouched sessions, but are never overwritten.
 const [chatWidth, setChatWidth] = useLayoutPreference(scope, 'chat-width',
  value => resolveChatWidth(value || readPreference('chat-width')));
 const [tab, setTab] = useLayoutPreference<string>(scope, 'panel',
  value => value === 'review' || value === 'subagents' ? value : 'activity');
 const [sidebarPinned, setSidebarPinned] = useLayoutPreference(scope, 'sidebar-pinned',
  value => resolveSidebarPinned(value || readPreference('sidebar-pinned'), readPreference('sidebar-collapsed')));
 const [contentMode, setContentMode] = useLayoutPreference(scope, 'content-mode',
  value => resolveContentMode(value || readPreference('content-mode'), readPreference('workspace-collapsed')));
 const reveal = useRef<ReturnType<typeof createThemeReveal> | null>(null);
 useLayoutEffect(() => {
  document.documentElement.dataset.theme = theme;
  reveal.current = createThemeReveal();
  return () => {
   reveal.current?.dispose();
   reveal.current = null;
  };
 }, []);
 return {
  settingsOpen,
  setSettingsOpen,
  font,
  setFont,
  split,
  chatWidth,
  setChatWidth,
  theme,
  setTheme,
  tab,
  setTab,
  nav,
  setNav,
  sidebarPinned,
  setSidebarPinned,
  contentMode,
  setContentMode,
  reveal,
 };
}

type UseLayoutMotionOptions = {
 chatWidth: import('./preferences').ChatWidth;
 tab: string;
};

export function useLayoutMotion({ chatWidth, tab }: UseLayoutMotionOptions) {
 const root = useRef<HTMLDivElement>(null),
  tabsRef = useRef<HTMLDivElement>(null);
 useEntrances(root);
 useActiveIndicator(tabsRef, tab, '[aria-selected="true"]', true);
 useLayoutEffect(() => {
  const node = root.current;
  if (!node || !node.style.getPropertyValue('--chat-column-width')) return;
  const column = node.querySelector<HTMLElement>(
   '.app-body:not([hidden]) .conversation>.transcript-window, .history-view .conversation>.history-content',
  );
  const parent = column?.parentElement;
  if (!parent) {
   node.style.removeProperty('--chat-column-width');
   return;
  }
  const padding = getComputedStyle(parent),
   available = parent.clientWidth - parseFloat(padding.paddingLeft) - parseFloat(padding.paddingRight);
  const target = chatWidth === 'compact' ? Math.min(760, available) : available,
   media = matchMedia('(prefers-reduced-motion: reduce)');
  const settle = () => {
   gsap.killTweensOf(node, '--chat-column-width');
   node.style.removeProperty('--chat-column-width');
  };
  if (media.matches) settle();
  else
   gsap.to(node, {
    '--chat-column-width': target + 'px',
    duration: 0.2,
    ease: 'power2.out',
    overwrite: 'auto',
    onComplete: settle,
   });
  const changed = () => {
   if (media.matches) settle();
  };
  media.addEventListener('change', changed);
  return () => {
   media.removeEventListener('change', changed);
   gsap.killTweensOf(node, '--chat-column-width');
  };
 }, [chatWidth]);
 return {
  root,
  tabsRef,
 };
}

type UseTranscriptTransitionOptions = {
 selected: string;
 transcript: React.RefObject<HTMLElement | null>;
};

export function useTranscriptTransition({ selected, transcript }: UseTranscriptTransitionOptions) {
 useLayoutEffect(() => {
  const node = transcript.current;
  if (!node) return;
  const media = matchMedia('(prefers-reduced-motion: reduce)');
  const settle = () => {
   gsap.killTweensOf(node);
   gsap.set(node, { clearProps: 'opacity' });
  };
  if (media.matches) settle();
  else {
   if (!node.style.opacity) gsap.set(node, { opacity: 0.65 });
   gsap.to(node, { opacity: 1, duration: 0.18, ease: 'power2.out', overwrite: true, clearProps: 'opacity' });
  }
  const update = () => {
   if (media.matches) settle();
  };
  media.addEventListener('change', update);
  return () => {
   media.removeEventListener('change', update);
   gsap.killTweensOf(node);
  };
 }, [selected]);
}

type UseLayoutPreferencesOptions = {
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
};

export function useLayoutPreferences({ font, theme }: UseLayoutPreferencesOptions) {
 useLayoutEffect(() => {
  savePreference('theme', theme);
 }, [theme]);
 useLayoutEffect(() => {
  document.documentElement.dataset.font = font;
  savePreference('font', font);
 }, [font]);
}

type UseSidebarLayoutOptions = {
 setNav: React.Dispatch<React.SetStateAction<boolean>>;
 sidebarPinned: boolean;
 setSidebarPinned: React.Dispatch<React.SetStateAction<boolean>>;
};

export function useSidebarLayout({ setNav, sidebarPinned, setSidebarPinned }: UseSidebarLayoutOptions) {
 const [narrow, setNarrow] = useState(() => matchMedia('(max-width:1000px)').matches);
 const sidebarDocked = sidebarPinned && !narrow;
 useEffect(() => {
  if (sidebarDocked) setNav(false);
 }, [sidebarDocked]);
 function toggleSidebarPin() {
  const pinned = !sidebarPinned;
  setSidebarPinned(pinned);
  setNav(false);
 }

 useEffect(() => {
  const mq = matchMedia('(max-width:1000px)'),
   update = () => setNarrow(mq.matches);
  mq.addEventListener('change', update);
  return () => mq.removeEventListener('change', update);
 }, []);
 return {
  narrow,
  sidebarDocked,
  toggleSidebarPin,
 };
}
