export const settingsSections = ['Appearance', 'Chat', 'Agents & tools', 'Notifications', 'Application'] as const;
export type SettingsSection = (typeof settingsSections)[number];

type Setting = {
 id: string;
 section: SettingsSection;
 title: string;
 description: string;
 keywords: string;
};

const runners = [
 ['claude', 'Claude Code'],
 ['agy', 'Antigravity'],
 ['codex', 'Codex'],
] as const;

function settings(section: SettingsSection, rows: readonly (readonly [string, string, string, string])[]): Setting[] {
 return rows.map(([id, title, description, keywords]) => ({id, section, title, description, keywords}));
}

const index = [
 ...settings('Appearance', [
  ['theme', 'Theme', 'Colors for this browser.', 'color scheme dark light palette'],
  ['interface-font', 'Interface font', 'Choose the typeface for the interface.', 'typography text lettering system'],
 ]),
 ...settings('Chat', [
  ['conversation-width', 'Conversation width', 'Choose the width of the chat and message box in this session.', 'layout full width compact composer'],
  ['terminal-position', 'Terminal position', 'Choose where project terminals open in this session.', 'terminal dock panel layout bottom right left side inspector'],
  ['subscription-usage', 'Subscription usage', 'Choose which subscription usage quotas to display.', 'quota usage runners claude codex antigravity agy hide show visible display'],
 ]),
 ...settings('Agents & tools', [
  ['lead-personality', 'Lead personality', 'Choose how the Lead communicates with you.', 'teacher pragmatic extreme saver guide brevity output tokens'],
  ['main-session-limit', 'Main sessions at once', 'Set how many main sessions can run across all projects.', 'lead budget forge slots concurrency'],
  ['runner-updates', 'Runner updates', 'Check installed versions and update supported runners.', 'codex claude code antigravity agy pi opencode native upgrade maintenance'],
  ['context-mode-cli', 'Context Mode CLI', 'Install the standalone command independently of runner plugins.', 'npm context-mode binary update'],
  ['handy', 'Handy', 'Record in this browser and transcribe on the Deck host.', 'dictation live preview speech-to-text voice audio microphone model language Spanish español Parakeet Canary legacy cleanup'],
  ['codebase-memory', 'Codebase Memory', 'Indexes trusted projects so agents can search functions and their relationships.', 'cbm code map graph symbols mcp capabilities install update'],
  ['rtk', 'RTK', 'Compresses command output agents read, so they use fewer tokens.', 'output compression shell install update'],
  ['context7', 'Context7', 'Gives agents current library documentation and code examples.', 'context 7 docs mcp install update'],
  ['playwright-cli', 'Playwright CLI', 'Powers browser automation for the playwright-cli skill.', 'browser automation npm install update'],
  ['standalone-skills', 'Standalone skills', 'Install and uninstall skills across host destinations.', 'catalog shared codex opencode claude antigravity deck 1'],
  ['context-mode', 'Context Mode', 'Keeps large tool output out of the conversation.', 'context window mcp plugin install update'],
  ...runners.flatMap(([id, name]) => [
   [`runner-${id}`, name, 'Check runner readiness.', 'agents runners status authentication subscription quota'],
   [`auto-compact-${id}`, 'Auto-compact', `${name} summarizes the conversation when its context reaches the token limit.`, 'tokens context window summarization compaction'],
   [`rtk-runner-${id}`, name, 'RTK changes the selected runner’s configuration. Restart it after a change.', 'rtk runners integration install update remove'],
   [`context-mode-runner-${id}`, name, `Install or update Context Mode for ${name}.`, 'mcp plugin runners setup migration refresh repair enable disable uninstall'],
  ] as const),
  ['context-mode-runner-opencode', 'OpenCode', 'Manage Context Mode for OpenCode.', 'mcp plugin runner refresh repair enable disable uninstall'],
  ['restart-codex-server', 'Restart Codex server', 'Restarting disconnects all sessions using this Codex server and can interrupt active turns.', 'daemon reload process'],
 ]),
 ...settings('Notifications', [
  ['browser-notifications', 'Browser notifications', 'Get a private alert when the Lead is ready or work needs your attention.', 'push alerts enable disable permissions'],
  ['answer-approvals', 'Answer approvals', 'Allow once or deny normal-risk requests from supported browsers.', 'push notifications approval permissions allow deny'],
 ]),
 ...settings('Application', [
  ['deck-updates', 'Deck updates', 'Check for updates and install a verified Deck release.', 'version build download update later restart'],
  ['install-deck', 'Install Deck', 'Install Deck or create a browser shortcut.', 'pwa desktop standalone shortcut firefox zen chrome edge safari webloc dock'],
  ['browser-access', 'Browser access', 'Keep access in this browser profile for up to 180 days, including after Deck restarts.', 'remember forget authorization sign in device'],
  ['connect-phone', 'Connect phone', 'Open this Deck workspace on your phone with Tailscale.', 'remote access mobile qr pairing paired devices workspace address'],
  ['storage', 'Storage', 'See how much disk space Deck 2 uses.', 'disk logs sqlite database archive cleanup files attachments'],
  ['migrate-deck-1', 'Migrate from Deck 1', 'Import and verify Deck 1 data.', 'migration legacy history sessions import cleanup runner integrations'],
  ['restart-deck', 'Restart Deck', 'Restart the daemon to load the installed version of Deck.', 'system application daemon update reload'],
 ]),
];

export const normalizeSearch = (value: string) => value.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().trim();

const searchIndex = index.map(setting => ({
 setting,
 text: normalizeSearch([setting.section, setting.title, setting.description, setting.keywords].join(' ')),
}));

export function searchSettings(query: string): Setting[] {
 const normalized = normalizeSearch(query);
 if (!normalized) return [];
 const tokens = normalized.split(/\s+/);
 return searchIndex.filter(({text}) => tokens.every(token => text.includes(token))).map(({setting}) => setting);
}
