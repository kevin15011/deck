import { expect, test } from 'bun:test';
import { readApprovalNotificationPreference, writeApprovalNotificationPreference } from './push-notifications';

test('approval opt-in migrates once and false remains authoritative during worker rollout', async () => {
    const origin = 'https://fixture.example';
    const key = `${origin}/__deck_notification_preferences__`;
    const legacy = 'deck-notification-preferences';
    const current = 'deck2-notification-preferences';
    const buckets = new Map<string, Map<string, Response>>();
    const store = {
        has: async (name: string) => buckets.has(name),
        open: async (name: string) => {
            if (!buckets.has(name)) buckets.set(name, new Map());
            const cache = buckets.get(name)!;
            return {
                match: async (url: string) => cache.get(url)?.clone(),
                put: async (url: string, response: Response) => { cache.set(url, response.clone()); },
            };
        },
        match: async (url: string, options: CacheQueryOptions & { cacheName: string }) =>
            buckets.get(options.cacheName)?.get(url)?.clone(),
    } as unknown as CacheStorage;
    const previous = await store.open(legacy);
    await previous.put(key, new Response(JSON.stringify({ approvalActions: true, retained: 'legacy' })));
    expect(await readApprovalNotificationPreference(store, origin)).toBe(true);
    expect(await (await (await store.open(current)).match(key))?.json()).toEqual({ approvalActions: true });

    await writeApprovalNotificationPreference(false, store, origin);
    expect(await (await previous.match(key))?.json()).toEqual({ approvalActions: false, retained: 'legacy' });
    await previous.put(key, new Response(JSON.stringify({ approvalActions: true })));
    expect(await readApprovalNotificationPreference(store, origin)).toBe(false);
});
