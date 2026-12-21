import type {SDKControlGetUsageResponse} from '@anthropic-ai/claude-agent-sdk';
import {setTimeout as delay} from 'node:timers/promises';

type Usage = Pick<SDKControlGetUsageResponse, 'subscription_type' | 'rate_limits_available' | 'rate_limits'>;

export async function verifyUsage<T extends Usage>(plan: string, read: () => Promise<T>, signal?: AbortSignal) {
  // Leave room for initialization and tool checks under the member's 20 s deadline.
  // A stalled control request must end preparation, never start a parallel read.
  const deadline = performance.now() + 8_000;
  for (let attempt = 0; ; attempt++) {
    signal?.throwIfAborted();
    const remaining = deadline - performance.now();
    if (remaining <= 0) return {type: 'usage_unavailable'};
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stop: () => void;
    const timeout = new Promise<undefined>(resolve => {
      stop = () => resolve(undefined);
      signal?.addEventListener('abort', stop, {once: true});
      timer = setTimeout(stop, remaining);
    });
    const usage = await Promise.race([read(), timeout]).finally(() => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', stop);
    });
    signal?.throwIfAborted();
    if (!usage) return {type: 'usage_unavailable'};
    const limits = usage.rate_limits;
    const credits = limits?.extra_usage?.is_enabled;
    if (credits === true) return {type: 'credits_enabled', usage};
    if (usage.subscription_type && usage.subscription_type !== plan) return {type: 'plan_mismatch', usage};
    if ([limits?.five_hour, limits?.seven_day, limits?.seven_day_oauth_apps]
        .some(window => (window?.utilization ?? 0) >= 100)) {
      return {type: 'plan_limit', usage};
    }
    const available = usage.subscription_type === plan && usage.rate_limits_available === true && !!limits;
    if (available && credits === false) return {type: 'ready', usage};
    const backoff = attempt === 0 ? 500 : 1_500;
    if (attempt === 2 || deadline - performance.now() <= backoff) {
      return {type: available ? 'usage_unverified' : 'usage_unavailable', usage};
    }
    await delay(backoff, undefined, {signal});
  }
}
