import { useDisclosureMotion } from './view-motion';
import React, { useEffect, useId, useMemo, useRef, useState } from 'react';
import type { QuotaRunner, QuotaState, QuotaWindow } from './quota-types';
import { NavigationIcon } from './navigation-icon';
import { RunnerMark } from './runner-mark';
import { MobileSheet } from './app-mobile';
import { ContextWindowDetails, contextEstimate, type ContextReading, type TurnUsage } from './context-window';

const empty: QuotaState = { runners: { claude: { refreshAfter: 0, refreshing: false }, codex: { refreshAfter: 0, refreshing: false }, agy: { refreshAfter: 0, refreshing: false } } };
const names = { claude: 'Claude', codex: 'Codex', agy: 'Antigravity' };
const runners = ['claude', 'codex', 'agy'] as const;
const normalizeVisibleRunners = (selected: readonly QuotaRunner[] = runners): readonly QuotaRunner[] =>
    runners.filter(runner => selected.includes(runner));
const composerWindows = {
    claude: [{id:'five-hour', label:'5h'}, {id:'seven-day', label:'Week'}],
    codex: [{id:'seven-day', label:'Week'}],
    agy: [{id:'five-hour', label:'5h'}, {id:'seven-day', label:'Week'}],
} as const;
// A genuine positive balance must survive rounding at the exhaustion boundary.
const remainingPercent = (used: number): number | null => {
    if (!Number.isFinite(used) || used < 0 || used > 100) return null;
    if (used > 99.9 && used < 100) return Number((100 - used).toPrecision(12));
    return (1000 - Math.round(used * 10)) / 10;
};
const formatRemaining = (remaining: number) =>
    remaining > 0 && remaining < 0.1 ? '<0.1%' : `${remaining}%`;
const windowLabels = {
    'five-hour': '5-hour',
    'seven-day': '7-day',
    'seven-day-oauth-apps': '7-day · Claude Code and apps',
    'seven-day-opus': '7-day · Opus',
    'seven-day-sonnet': '7-day · Sonnet',
} as const;
const windowLabel = (id: QuotaWindow['id']) => id in windowLabels
    ? windowLabels[id as keyof typeof windowLabels]
    : `7-day · ${id.slice('model:'.length)}`;
const resetTimestamp = (window: QuotaWindow) => {
    const at = window.resetsAt;
    if (typeof at !== 'number' || !Number.isFinite(at)) return null;
    const time = new Date(at).getTime();
    return Number.isFinite(time) ? time : null;
};
const isWindowExpired = (window: QuotaWindow, now: number) => {
    const at = resetTimestamp(window);
    return at !== null && at <= now;
};
const quotaTone = (remaining: number) => remaining <= 5 ? 'critical' : remaining <= 10 ? 'warning' : undefined;
const resetDuration = (remainingMs: number) => {
    const totalMinutes = Math.floor(remainingMs / 60_000);
    if (totalMinutes < 1) return 'less than 1 minute';
    const days = Math.floor(totalMinutes / 1440);
    const hours = Math.floor(totalMinutes / 60) % 24;
    const minutes = totalMinutes % 60;
    return [days && `${days}d`, hours && `${hours}h`, minutes && `${minutes}m`].filter(Boolean).join(' ');
};
const elapsed = (at: number, now: number) => {
    const seconds = Math.max(0, Math.floor((now - at) / 1000));
    return seconds < 60 ? 'just now' : seconds < 3600 ? `${Math.floor(seconds / 60)}m ago` : seconds < 86400 ? `${Math.floor(seconds / 3600)}h ago` : `${Math.floor(seconds / 86400)}d ago`;
};
function QuotaMeter({ window, label, runnerName, now }: { window: QuotaWindow; label: string; runnerName: string; now: number }) {
    const remaining = remainingPercent(window.usedPercent);
    const resetMs = resetTimestamp(window);
    const resetDate = resetMs === null ? null : new Date(resetMs);
    const resetIn = resetMs === null ? null : resetMs - now;
    const expired = resetIn !== null && resetIn <= 0;
    const valueText = remaining === null
        ? 'Unknown'
        : expired
            ? `Historical · ${formatRemaining(remaining)} remaining`
            : `${formatRemaining(remaining)} remaining`;
    const tone = remaining === null || expired ? undefined : quotaTone(remaining);
    return <div className="quota-window" data-quota-tone={tone} data-quota-historical={expired ? 'true' : undefined}>
        <div className="quota-window-label"><span>{label}</span><span className="quota-value">{valueText}</span></div>
        {remaining !== null && !expired && <div className="quota-track" role="progressbar" aria-label={`${runnerName} ${label} subscription quota`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={remaining} aria-valuetext={valueText}><span style={{ width: `${remaining}%` }}/></div>}
        <p className="muted">{resetDate && resetIn !== null ? expired ? <>
            <time dateTime={resetDate.toISOString()} title={resetDate.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'long' })}>
                Scheduled reset time passed
            </time> · Refresh to check current quota
        </> : <>
            Resets in <time dateTime={resetDate.toISOString()} title={resetDate.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'long' })}>
                {resetDuration(resetIn)}
            </time>
        </> : 'Reset time not reported'}</p>
    </div>;
}

function AntigravityQuotaDetails({ windows, now }: { windows: QuotaWindow[]; now: number }) {
    const [expanded, setExpanded] = useState(false);
    const id = useId();
    return <>
        <button type="button" className="quiet" aria-expanded={expanded} aria-controls={id} onClick={() => setExpanded(!expanded)}>
            Details
        </button>
        <div id={id} hidden={!expanded}>
            {windows.map(window => <QuotaMeter key={window.id} window={window} now={now} runnerName={names.agy}
                label={`Claude and GPT shared · ${windowLabel(window.id)}`}/>)}
        </div>
    </>;
}

export function QuotaContents({ state, now, onRefresh, loading = false, visibleRunners = runners }: {
    state: QuotaState;
    now: number;
    onRefresh(runner: QuotaRunner): void;
    loading?: boolean;
    visibleRunners?: readonly QuotaRunner[];
}) {
    const visible = normalizeVisibleRunners(visibleRunners);
    if (!visible.length) return null;
    return <div className="quota-runners">{visible.map(runner => {
        const view = state.runners[runner], snapshot = view.snapshot;
        const sharedWindows = runner === 'agy' ? snapshot?.sharedClaudeGptWindows : undefined;
        const wait = Math.max(0, Math.ceil((view.refreshAfter - now) / 1000));
        return <section key={runner} className={`quota-runner quota-${runner}`} aria-label={`${names[runner]} quota`}>
            <div className="quota-heading"><h3>{names[runner]}</h3><span className="quota-actions"><button type="button" className="quiet" aria-label={`Refresh ${names[runner]} quota`} disabled={view.supported===false || loading || view.refreshing || wait > 0} onClick={() => onRefresh(runner)}>{view.refreshing ? 'Refreshing…' : wait ? `Refresh in ${wait}s` : 'Refresh'}</button></span></div>
            {view.supported===false ? <p className="muted">Quota refresh is not yet available for this runner.</p> : snapshot ? <p className="muted">Updated {elapsed(snapshot.updatedAt, now)}{snapshot.plan ? ` · Plan: ${snapshot.plan}` : ''}</p> : <p className="muted">No quota snapshot yet</p>}
            {view.supported===false ? null : snapshot?.windows.length ? snapshot.windows.map(window => (
                <QuotaMeter key={window.id} window={window} label={windowLabel(window.id)} runnerName={names[runner]} now={now}/>
            )) : <p className="quota-empty">{sharedWindows?.length ? 'No Gemini quota data' : snapshot ? 'No subscription quota data' : 'Refresh to check subscription quota.'}</p>}
            {view.supported !== false && !!sharedWindows?.length && <AntigravityQuotaDetails windows={sharedWindows} now={now}/>}
            {view.error && <p className="quota-note">{view.error}{snapshot ? ' Showing the last reported quota.' : ''}</p>}
            {snapshot?.overageStatus?.startsWith('allowed') && <p className="muted">Extra usage enabled: billed beyond plan limits</p>}
        </section>;
    })}</div>;
}

export const QUOTA_POLL_MS = 15_000;

type QuotaModel = {
    state: QuotaState;
    loading: boolean;
    message: string;
    readFailed?: boolean;
    onRefresh(runner: QuotaRunner): void;
    visibleRunners?: readonly QuotaRunner[];
};

/** A single host snapshot feed for the sidebar and composer. Only explicit refresh invokes a runner. */
export function useQuota(
    api: (path: string, init?: RequestInit) => Promise<any>,
    connected: boolean,
    visibleRunners: readonly QuotaRunner[] = runners,
): QuotaModel {
    const controller = useRef<AbortController | null>(null);
    const pending = useRef(new Set<QuotaRunner>());
    const revision = useRef(0);
    const failedAt = useRef(new Map<QuotaRunner, number>());
    const [state, setState] = useState<QuotaState>(empty);
    const [loading, setLoading] = useState(true);
    const [readError, setReadError] = useState('');
    const [actionMessage, setActionMessage] = useState<{ runner: QuotaRunner; text: string } | null>(null);
    const visibleKey = normalizeVisibleRunners(visibleRunners).join(',');
    const visible = useMemo<readonly QuotaRunner[]>(
        () => visibleKey ? visibleKey.split(',') as QuotaRunner[] : [],
        [visibleKey],
    );
    const hasVisible = visible.length > 0;
    const visibleRef = useRef<readonly QuotaRunner[]>(visible);

    useEffect(() => {
        visibleRef.current = visible;
        setActionMessage(previous => previous && visible.includes(previous.runner) ? previous : null);
    }, [visible]);

    useEffect(() => {
        if (!hasVisible) {
            setReadError('');
            setActionMessage(null);
            return;
        }
        if (!connected) return;
        const abort = new AbortController();
        controller.current = abort;
        let reading = false;
        const read = () => {
            if (reading || abort.signal.aborted || document.visibilityState === 'hidden') return;
            const requestedRevision = revision.current;
            reading = true;
            void api('/api/quota', { signal: abort.signal }).then((data: QuotaState) => {
                if (abort.signal.aborted) return;
                if (requestedRevision === revision.current) {
                    const observed = {...data.runners};
                    for (const [runner, timestamp] of failedAt.current) {
                        const view = observed[runner];
                        if (!view || pending.current.has(runner)) continue;
                        if (view.snapshot && view.snapshot.updatedAt > timestamp) {
                            failedAt.current.delete(runner);
                            setActionMessage(previous => previous?.runner === runner ? null : previous);
                        } else if (!view.error) {
                            observed[runner] = {...view, error: 'Could not refresh quota.'};
                        }
                    }
                    const busy = new Set(pending.current);
                    setState(previous => ({
                        runners: {
                            claude: busy.has('claude') ? previous.runners.claude : observed.claude,
                            codex: busy.has('codex') ? previous.runners.codex : observed.codex,
                            agy: busy.has('agy') ? previous.runners.agy : (observed.agy ?? previous.runners.agy),
                        },
                    }));
                    setReadError('');
                }
            }).catch(() => {
                if (!abort.signal.aborted) setReadError('Could not read the latest quota.');
            }).finally(() => {
                reading = false;
                if (!abort.signal.aborted) setLoading(false);
            });
        };
        read();
        const timer = setInterval(read, QUOTA_POLL_MS);
        document.addEventListener('visibilitychange', read);
        return () => {
            abort.abort();
            if (controller.current === abort) controller.current = null;
            pending.current.clear();
            clearInterval(timer);
            document.removeEventListener('visibilitychange', read);
        };
    }, [api, connected, hasVisible]);

    function updateRunner(runner: QuotaRunner, view: QuotaState['runners'][QuotaRunner]) {
        setState(previous => ({runners: {...previous.runners, [runner]: view}}));
    }

    async function refresh(runner: QuotaRunner) {
        const signal = controller.current?.signal;
        const view = state.runners[runner];
        if (!connected || !hasVisible || !visibleRef.current.includes(runner) || !signal || signal.aborted || loading || view.refreshing || pending.current.has(runner)) return;
        pending.current.add(runner);
        revision.current++;
        setActionMessage(null);
        updateRunner(runner, {...view, error: undefined, refreshing: true});
        try {
            const data: {state: QuotaState} = await api(`/api/quota/${runner}/refresh`, {method: 'POST', body: '{}', signal});
            if (!signal.aborted) {
                failedAt.current.delete(runner);
                updateRunner(runner, data.state.runners[runner]);
                if (visibleRef.current.includes(runner)) {
                    setActionMessage({ runner, text: `${names[runner]} quota updated.` });
                }
            }
        } catch (error) {
            if (!signal.aborted) {
                failedAt.current.set(runner, view.snapshot?.updatedAt ?? -1);
                updateRunner(runner, {...view, error: view.error || 'Could not refresh quota.'});
                if (visibleRef.current.includes(runner)) {
                    setActionMessage({ runner, text: `${names[runner]} · ${(error as Error).message || 'Could not refresh quota.'}` });
                }
            }
        } finally {
            if (!signal.aborted) {
                pending.current.delete(runner);
                revision.current++;
            }
        }
    }

    const message = !hasVisible
        ? ''
        : !connected
            ? 'Offline · showing the last reported quota.'
            : readError || (actionMessage && visible.includes(actionMessage.runner) ? actionMessage.text : '');

    return {
        state,
        loading: connected && hasVisible && loading,
        message,
        onRefresh: runner => void refresh(runner),
        readFailed: !!readError,
        visibleRunners: visible,
    };
}

function useQuotaClock(visible: boolean) {
    const [now, setNow] = useState(Date.now);
    useEffect(() => {
        if (!visible) return;
        setNow(Date.now());
        const timer = setInterval(() => setNow(Date.now()), 1000);
        return () => clearInterval(timer);
    }, [visible]);
    return now;
}

function reportedQuotaWindows(state: QuotaState, visibleRunners: readonly QuotaRunner[] = runners) {
    return normalizeVisibleRunners(visibleRunners).flatMap(runner => {
        const { supported, snapshot } = state.runners[runner];
        if (supported === false || !snapshot) return [];
        const shared = runner === 'agy' ? (snapshot.sharedClaudeGptWindows ?? []) : [];
        return [...snapshot.windows, ...shared];
    });
}

function activeQuotaWindows(state: QuotaState, visibleRunners: readonly QuotaRunner[] = runners, now = Date.now()) {
    return reportedQuotaWindows(state, visibleRunners).filter(window => !isWindowExpired(window, now));
}

export function composerStatusTone(
    contextPercent: number | null,
    state: QuotaState,
    visibleRunners: readonly QuotaRunner[] = runners,
    now = Date.now(),
) {
    if ((contextPercent ?? 0) > 80) return 'warning';
    if (activeQuotaWindows(state, visibleRunners, now).some(window => {
        const remaining = remainingPercent(window.usedPercent);
        return remaining !== null && quotaTone(remaining);
    })) {
        return 'warning';
    }
}

export function MobileComposerStatus({quota, connected, observation, turnUsage, compactLimit, resetKey}: {
    quota: QuotaModel;
    connected: boolean;
    observation?: ContextReading;
    turnUsage?: TurnUsage;
    compactLimit?: number;
    resetKey: string;
}) {
    const [open, setOpen] = useState(false);
    const now = useQuotaClock(open);
    const summaryTime = open ? now : Date.now();
    const visible = normalizeVisibleRunners(quota.visibleRunners);
    const hasVisibleQuotas = visible.length > 0;
    const {percent} = contextEstimate(observation, compactLimit);
    const windows = reportedQuotaWindows(quota.state, visible);
    const hasKnownValue = windows.some(window => remainingPercent(window.usedPercent) !== null);
    const hasExpired = windows.some(window => isWindowExpired(window, summaryTime));
    const hasError = visible.some(runner => !!quota.state.runners[runner].error);
    const quotaWarning = composerStatusTone(null, quota.state, visible, summaryTime);
    const tone = composerStatusTone(percent, quota.state, visible, summaryTime);
    const stale = !connected || quota.readFailed || hasError || hasExpired;
    const quotaLabel = !hasKnownValue
        ? (hasError ? 'Quotas · Stale' : 'Quotas —')
        : stale
            ? 'Quotas · Last reported'
            : quotaWarning
                ? 'Quotas low'
                : 'Quotas ✓';
    return <>
        <button type="button" className="quiet mobile-composer-status" data-tone={tone} aria-haspopup="dialog"
            aria-expanded={open} onClick={() => setOpen(true)}>
            <span>{percent === null ? 'Context —' : `Context ${percent}%`}</span>
            {hasVisibleQuotas && <>
                <span aria-hidden="true">·</span>
                <span>{quotaLabel}</span>
            </>}
            <NavigationIcon kind="chevron" />
        </button>
        {open && <MobileSheet title={hasVisibleQuotas ? 'Context and quotas' : 'Context'} onClose={() => setOpen(false)}>
            <section className="mobile-context-details" aria-label="Lead context">
                <h3>Lead context</h3>
                <ContextWindowDetails observation={observation} turnUsage={turnUsage} compactLimit={compactLimit} resetKey={resetKey}/>
            </section>
            {hasVisibleQuotas && <section className="mobile-quota-details" aria-label="Subscription usage">
                <h3>Subscription usage</h3>
                <QuotaContents state={quota.state} now={now} loading={!connected || quota.loading} onRefresh={quota.onRefresh} visibleRunners={visible}/>
                <p className="quota-status muted" role="status">{quota.loading ? 'Reading latest quota…' : quota.message}</p>
            </section>}
        </MobileSheet>}
    </>;
}

export function ComposerQuota({quota, connected}: {quota: QuotaModel; connected: boolean}) {
    const id = useId();
    const [open, setOpen] = useState(false);
    const now = useQuotaClock(open);
    const summaryTime = open ? now : Date.now();
    const visible = normalizeVisibleRunners(quota.visibleRunners);
    if (!visible.length) return null;
    return <>
        <button type="button" className="quiet composer-quota" popoverTarget={id} aria-expanded={open}>
            <span className="sr-only">Subscription usage, remaining quota.</span>
            {visible.map(runner => {
                const {supported, snapshot, error} = quota.state.runners[runner];
                const windows = composerWindows[runner].map(({id, label}) => {
                    const window = supported === false ? undefined : snapshot?.windows.find(candidate => candidate.id === id);
                    const expired = !!window && isWindowExpired(window, summaryTime);
                    const remaining = window && !expired ? remainingPercent(window.usedPercent) : null;
                    return {id, label, expired, remaining};
                });
                const values = windows.flatMap(({remaining}) => remaining == null ? [] : [remaining]);
                const lowest = values.length ? Math.min(...values) : null;
                const stale = !connected || quota.readFailed || !!error || windows.some(({expired}) => expired);
                return <span key={runner} className="composer-quota-runner">
                    <RunnerMark runner={runner} decorative/>
                    <span className="composer-quota-name">{names[runner]}</span>
                    <span className="composer-quota-windows">
                        {windows.map(({id, label, remaining}) =>
                            <span key={id}><span className="composer-quota-window-label">{label} </span><b className="quota-value" data-quota-tone={remaining == null ? undefined : quotaTone(remaining)}>{remaining == null ? '—' : formatRemaining(remaining)}</b></span>
                        )}
                    </span>
                    {runner === 'claude' && <span className="composer-quota-low quota-value" data-quota-tone={lowest == null ? undefined : quotaTone(lowest)}><span className="sr-only">Lowest remaining: </span>{lowest == null ? '—' : formatRemaining(lowest)}</span>}
                    {stale && <><span className="composer-quota-stale" title="Last reported quota" aria-hidden="true">*</span><span className="sr-only"> (last reported quota)</span></>}
                </span>;
            })}
        </button>
        <section id={id} popover="auto" className="composer-quota-panel" aria-labelledby={`${id}-title`}
            onToggle={event => setOpen(event.currentTarget.matches(':popover-open'))}>
            <div className="composer-quota-title"><h2 id={`${id}-title`}>Subscription usage</h2><button type="button" className="quiet" popoverTarget={id} popoverTargetAction="hide" aria-label="Close subscription usage"><NavigationIcon kind="close"/></button></div>
            <QuotaContents state={quota.state} now={now} loading={!connected || quota.loading} onRefresh={quota.onRefresh} visibleRunners={visible}/>
            <p className="quota-status muted" role="status">{quota.loading ? 'Reading latest quota…' : quota.message}</p>
        </section>
    </>;
}

function quotaSummary(state: QuotaState, visibleRunners: readonly QuotaRunner[] = runners, now = Date.now()) {
    return normalizeVisibleRunners(visibleRunners).flatMap(runner => {
        const { supported, snapshot, error } = state.runners[runner];
        if (supported === false || !snapshot?.windows.length) return [];
        const current = snapshot.windows
            .filter(window => !isWindowExpired(window, now))
            .flatMap(window => {
                const remaining = remainingPercent(window.usedPercent);
                return remaining === null ? [] : [remaining];
            });
        if (!current.length) return [];
        return [{ runner, remaining: Math.min(...current), stale: !!error }];
    });
}

export function QuotaSectionView({ collapsed, onToggle, state, now, loading, message, onRefresh, visibleRunners = runners }: {
    collapsed: boolean;
    onToggle(): void;
    state: QuotaState;
    now: number;
    loading: boolean;
    message: string;
    onRefresh(runner: QuotaRunner): void;
    visibleRunners?: readonly QuotaRunner[];
}) {
    const visible = normalizeVisibleRunners(visibleRunners);
    const summary = quotaSummary(state, visible, now), body = useRef<HTMLDivElement>(null);
    useDisclosureMotion(body, !collapsed);
    if (!visible.length) return null;
    return <section className="usage-section" aria-labelledby="usage-section-title">
        <button type="button" className="quiet usage-toggle" aria-expanded={!collapsed} aria-controls="usage-section-body" onClick={onToggle}>
            <NavigationIcon kind="chevron" expanded={!collapsed}/><span id="usage-section-title">Usage</span>
            {collapsed && summary.length > 0 && <span className="usage-summary">{summary.map(({ runner, remaining, stale }) =>
                <span key={runner} className="quota-value" data-quota-tone={quotaTone(remaining)} title={stale ? 'Last reported quota' : undefined}>
                    {names[runner]} {formatRemaining(remaining)} remaining{stale ? <><span className="composer-quota-stale" aria-hidden="true"> *</span><span className="sr-only"> (last reported quota)</span></> : null}
                </span>
            )}</span>}
        </button>
        <div ref={body} id="usage-section-body" className="usage-body" hidden={collapsed} inert={collapsed} aria-hidden={collapsed}>
            <QuotaContents state={state} now={now} loading={loading} onRefresh={onRefresh} visibleRunners={visible}/>
            <p className="quota-status muted" role="status" aria-live="polite">{loading ? 'Reading latest quota…' : message}</p>
        </div>
    </section>;
}
