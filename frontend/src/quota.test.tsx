import React from 'react';
import { expect, test } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { ComposerQuota, MobileComposerStatus, QuotaContents, QuotaSectionView } from './quota';
import type { QuotaRunner, QuotaState, QuotaView } from './quota-types';
import type { ContextReading } from './context-window';

const emptyView: QuotaView = { refreshAfter: 0, refreshing: false };
const noop = () => {};

function stateOf(overrides: Partial<Record<QuotaRunner, QuotaView>>): QuotaState {
    return {
        runners: {
            claude: overrides.claude ?? emptyView,
            codex: overrides.codex ?? emptyView,
            agy: overrides.agy ?? emptyView,
        },
    };
}

function reading(tokens: number, capacity = 100_000): ContextReading {
    return {
        basis: 'claude-context-usage',
        tokens,
        capacity,
        native_thread_id: 'thread',
        native_turn_id: 'turn',
        attempt: 'attempt',
        model_id: 'model',
        observed_ms: 1_000,
    };
}

test('QuotaContents shows expired windows as historical details without warning or progressbar', () => {
    const now = 1_000_000;
    const state = stateOf({
        claude: {
            ...emptyView,
            snapshot: {
                runnerId: 'claude',
                updatedAt: now - 60_000,
                windows: [{ id: 'five-hour', usedPercent: 100, resetsAt: now - 1_000 }],
            },
        },
    });
    const html = renderToStaticMarkup(
        <QuotaContents state={state} now={now} onRefresh={noop} visibleRunners={['claude']} />,
    );
    expect(html).toContain('Historical · 0% remaining');
    expect(html).toContain('data-quota-historical="true"');
    expect(html).toContain('Scheduled reset time passed');
    expect(html).toContain('aria-label="Refresh Claude quota"');
    expect(html).not.toContain('data-quota-tone=');
    expect(html).not.toContain('role="progressbar"');
});

test('QuotaContents preserves fresh zero and renders tiny remaining values as <0.1%', () => {
    const now = 1_000_000;
    const state = stateOf({
        claude: {
            ...emptyView,
            snapshot: {
                runnerId: 'claude',
                updatedAt: now,
                windows: [
                    { id: 'five-hour', usedPercent: 100, resetsAt: now + 60_000 },
                    { id: 'seven-day', usedPercent: 99.95, resetsAt: now + 60_000 },
                ],
            },
        },
        codex: {
            ...emptyView,
            snapshot: {
                runnerId: 'codex',
                updatedAt: now,
                windows: [{ id: 'seven-day', usedPercent: 99.9, resetsAt: now + 60_000 }],
            },
        },
    });
    const html = renderToStaticMarkup(
        <QuotaContents state={state} now={now} onRefresh={noop} visibleRunners={['claude', 'codex']} />,
    );
    expect(html).toContain('0% remaining');
    expect(html).toContain('aria-valuenow="0"');
    expect(html).toContain('style="width:0%"');
    expect(html).toContain('&lt;0.1% remaining');
    expect(html).toContain('aria-valuetext="&lt;0.1% remaining"');
    expect(html).toContain('aria-valuenow="0.05"');
    expect(html).toContain('0.1% remaining');
    expect(html).toContain('data-quota-tone="critical"');
    expect(html).not.toContain('Antigravity');
    expect(html).not.toContain('data-quota-historical');
});

test('QuotaContents filters hidden runners and treats invalid percentages as unknown', () => {
    const now = 1_000_000;
    const state = stateOf({
        claude: { ...emptyView, error: 'Hidden error', snapshot: { runnerId: 'claude', updatedAt: now, windows: [{ id: 'five-hour', usedPercent: 100, resetsAt: now + 60_000 }] } },
        codex: { ...emptyView, snapshot: { runnerId: 'codex', updatedAt: now, windows: [{ id: 'seven-day', usedPercent: Number.NaN }] } },
    });
    expect(renderToStaticMarkup(<QuotaContents state={state} now={now} onRefresh={noop} visibleRunners={[]} />)).toBe('');

    const html = renderToStaticMarkup(
        <QuotaContents state={state} now={now} onRefresh={noop} visibleRunners={['codex']} />,
    );
    expect(html).toContain('Codex');
    expect(html).toContain('Unknown');
    expect(html).not.toContain('Claude');
    expect(html).not.toContain('Hidden error');
    expect(html).not.toContain('role="progressbar"');
});

test('ComposerQuota filters hidden runners, hides expired percentages, formats tiny values, and marks errors stale', () => {
    const now = Date.now();
    const state = stateOf({
        claude: {
            ...emptyView,
            snapshot: {
                runnerId: 'claude',
                updatedAt: now,
                windows: [
                    { id: 'five-hour', usedPercent: 100, resetsAt: now - 60_000 },
                    { id: 'seven-day', usedPercent: 99.95, resetsAt: now + 3_600_000 },
                ],
            },
        },
        codex: {
            ...emptyView,
            error: 'Rate limited',
            snapshot: {
                runnerId: 'codex',
                updatedAt: now,
                windows: [{ id: 'seven-day', usedPercent: 100, resetsAt: now + 3_600_000 }],
            },
        },
    });
    const baseQuota = { state, loading: false, message: '', onRefresh: noop };

    expect(renderToStaticMarkup(<ComposerQuota quota={{ ...baseQuota, visibleRunners: [] }} connected />)).toBe('');

    const claudeOnly = renderToStaticMarkup(
        <ComposerQuota quota={{ ...baseQuota, visibleRunners: ['claude'] }} connected />,
    );
    expect(claudeOnly).toContain('Claude');
    expect(claudeOnly).not.toContain('Codex');
    expect(claudeOnly).not.toContain('Rate limited');
    expect(claudeOnly).toContain('&lt;0.1%');
    expect(claudeOnly).toContain('>—<');
    expect(claudeOnly).toContain('composer-quota-stale');
    expect(claudeOnly).toContain('Historical · 0% remaining');

    const codexOnly = renderToStaticMarkup(
        <ComposerQuota quota={{ ...baseQuota, visibleRunners: ['codex'] }} connected />,
    );
    expect(codexOnly).toContain('Codex');
    expect(codexOnly).toContain('0%');
    expect(codexOnly).toContain('data-quota-tone="critical"');
    expect(codexOnly).toContain('composer-quota-stale');
    expect(codexOnly).toContain('Rate limited');
    expect(codexOnly).not.toContain('Claude');
});

test('MobileComposerStatus retains context when no runners are selected and isolates alerts and staleness', () => {
    const now = Date.now();
    const state = stateOf({
        claude: {
            ...emptyView,
            error: 'Failed',
            snapshot: {
                runnerId: 'claude',
                updatedAt: now,
                windows: [{ id: 'five-hour', usedPercent: 100, resetsAt: now + 3_600_000 }],
            },
        },
        codex: {
            ...emptyView,
            snapshot: {
                runnerId: 'codex',
                updatedAt: now,
                windows: [{ id: 'seven-day', usedPercent: 25, resetsAt: now + 3_600_000 }],
            },
        },
        agy: {
            ...emptyView,
            snapshot: {
                runnerId: 'agy',
                updatedAt: now,
                windows: [{ id: 'five-hour', usedPercent: 100, resetsAt: now - 60_000 }],
            },
        },
    });
    const baseQuota = { state, loading: false, message: '', onRefresh: noop };

    const noneHealthy = renderToStaticMarkup(
        <MobileComposerStatus quota={{ ...baseQuota, visibleRunners: [] }} connected observation={reading(40_000)} resetKey="1" />,
    );
    expect(noneHealthy).toContain('Context 40%');
    expect(noneHealthy).not.toContain('Quotas');
    expect(noneHealthy).not.toContain('data-tone="warning"');

    const noneHigh = renderToStaticMarkup(
        <MobileComposerStatus quota={{ ...baseQuota, visibleRunners: [] }} connected observation={reading(85_000)} resetKey="1" />,
    );
    expect(noneHigh).toContain('Context 85%');
    expect(noneHigh).not.toContain('Quotas');
    expect(noneHigh).toContain('data-tone="warning"');

    const codexHealthy = renderToStaticMarkup(
        <MobileComposerStatus quota={{ ...baseQuota, visibleRunners: ['codex'] }} connected observation={reading(40_000)} resetKey="1" />,
    );
    expect(codexHealthy).toContain('Quotas ✓');
    expect(codexHealthy).not.toContain('data-tone="warning"');

    const agyExpired = renderToStaticMarkup(
        <MobileComposerStatus quota={{ ...baseQuota, visibleRunners: ['agy'] }} connected observation={reading(40_000)} resetKey="1" />,
    );
    expect(agyExpired).toContain('Quotas · Last reported');
    expect(agyExpired).not.toContain('Quotas low');
    expect(agyExpired).not.toContain('data-tone="warning"');

    const claudeLow = renderToStaticMarkup(
        <MobileComposerStatus quota={{ ...baseQuota, visibleRunners: ['claude'] }} connected observation={reading(40_000)} resetKey="1" />,
    );
    expect(claudeLow).toContain('Quotas · Last reported');
    expect(claudeLow).toContain('data-tone="warning"');

    const errorNoSnapshot = renderToStaticMarkup(
        <MobileComposerStatus
            quota={{ state: stateOf({ codex: { ...emptyView, error: 'Offline' } }), loading: false, message: '', onRefresh: noop, visibleRunners: ['codex'] }}
            connected
            observation={reading(40_000)}
            resetKey="1"
        />,
    );
    expect(errorNoSnapshot).toContain('Quotas · Stale');
});

test('QuotaSectionView filters collapsed summary, excludes expired windows, and formats tiny values', () => {
    const now = 1_000_000;
    const state = stateOf({
        claude: {
            ...emptyView,
            snapshot: {
                runnerId: 'claude',
                updatedAt: now,
                windows: [
                    { id: 'five-hour', usedPercent: 100, resetsAt: now - 1_000 },
                    { id: 'seven-day', usedPercent: 99.95, resetsAt: now + 60_000 },
                ],
            },
        },
        codex: {
            ...emptyView,
            error: 'Stale error',
            snapshot: {
                runnerId: 'codex',
                updatedAt: now,
                windows: [{ id: 'seven-day', usedPercent: 100, resetsAt: now + 60_000 }],
            },
        },
        agy: {
            ...emptyView,
            snapshot: {
                runnerId: 'agy',
                updatedAt: now,
                windows: [{ id: 'five-hour', usedPercent: 100, resetsAt: now - 1_000 }],
            },
        },
    });
    expect(renderToStaticMarkup(
        <QuotaSectionView collapsed onToggle={noop} state={state} now={now} loading={false} message="" onRefresh={noop} visibleRunners={[]} />,
    )).toBe('');

    const html = renderToStaticMarkup(
        <QuotaSectionView collapsed onToggle={noop} state={state} now={now} loading={false} message="" onRefresh={noop} visibleRunners={['claude', 'codex', 'agy']} />,
    );
    const summaryHtml = html.match(/<span class="usage-summary">([\s\S]*?)<\/span><\/button>/)?.[1] ?? '';
    expect(summaryHtml).toContain('Claude &lt;0.1% remaining');
    expect(summaryHtml).toContain('Codex 0% remaining');
    expect(summaryHtml).toContain('composer-quota-stale');
    expect(summaryHtml).not.toContain('Antigravity');
    expect(html).toContain('Historical · 0% remaining');
});
