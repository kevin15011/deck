import {expect, spyOn, test} from 'bun:test';
import {verifyUsage} from './claude-usage';

const limits = {
  five_hour: {utilization: 20, resets_at: null},
  extra_usage: {is_enabled: false, monthly_limit: null, used_credits: null, utilization: null},
};
const usable = {subscription_type: 'team', rate_limits_available: true, rate_limits: limits};
const incomplete = {...usable, rate_limits: {five_hour: limits.five_hour}};

for (const [name, first, next, expected, reads] of [
  ['fresh confirmation', incomplete, usable, 'ready', 2],
  ['missing credits', incomplete, incomplete, 'usage_unverified', 3],
  ['null credits', {...usable, rate_limits: {...limits, extra_usage: null}}, incomplete, 'usage_unverified', 3],
  ['unavailable limits', {...usable, rate_limits_available: false}, usable, 'ready', 2],
  ['missing plan', {...usable, subscription_type: null}, {...usable, subscription_type: null}, 'usage_unavailable', 3],
  ['missing limits', {...usable, rate_limits: null}, {...usable, rate_limits: null}, 'usage_unavailable', 3],
  ['different plan', {...usable, subscription_type: 'pro'}, usable, 'plan_mismatch', 1],
  ['enabled credits', {...usable, rate_limits: {...limits, extra_usage: {...limits.extra_usage, is_enabled: true}}}, usable, 'credits_enabled', 1],
  ['exhausted without credits data', {...usable, rate_limits: {seven_day: {utilization: 100, resets_at: null}}}, usable, 'plan_limit', 1],
] as const) {
  test(name, async () => {
    let calls = 0;
    const result = await verifyUsage('team', async () => calls++ ? next : first);
    expect(result.type).toBe(expected);
    expect(calls).toBe(reads);
    if (expected === 'ready') expect(result.usage).toBe(usable);
  });
}

test('transport errors escape without usage retries', async () => {
  let calls = 0;
  await expect(verifyUsage('team', async () => {
    calls++;
    throw new Error('transport');
  })).rejects.toThrow('transport');
  expect(calls).toBe(1);
});

test('cancellation during backoff prevents the next read', async () => {
  const controller = new AbortController();
  let calls = 0;
  const check = verifyUsage('team', async () => {
    calls++;
    return incomplete;
  }, controller.signal);
  setTimeout(() => controller.abort(), 10);
  await expect(check).rejects.toThrow();
  expect(calls).toBe(1);
});

test('a stalled pipe ends preparation without overlapping reads', async () => {
  let calls = 0;
  const result = await verifyUsage('team', () => {
    calls++;
    return new Promise<typeof usable>(() => {});
  });
  expect(result.type).toBe('usage_unavailable');
  expect(calls).toBe(1);
}, 10_000);

test('a second incomplete read can recover on the final check', async () => {
  let calls = 0;
  const result = await verifyUsage('team', async () => ++calls === 3 ? usable : incomplete);
  expect(result.type).toBe('ready');
  expect(calls).toBe(3);
});

test('a late incomplete read preserves credit evidence without waiting past the deadline', async () => {
  const clock = spyOn(performance, 'now').mockReturnValue(0);
  let calls = 0;
  try {
    const result = await verifyUsage('team', async () => {
      calls++;
      clock.mockReturnValue(7_900);
      return incomplete;
    });
    expect(result).toEqual({type: 'usage_unverified', usage: incomplete});
    expect(calls).toBe(1);
  } finally {
    clock.mockRestore();
  }
});

test('abort interrupts a pending read without retrying', async () => {
  const controller = new AbortController();
  let calls = 0;
  const check = verifyUsage('team', () => {
    calls++;
    return new Promise<typeof usable>(() => {});
  }, controller.signal);
  controller.abort(new Error('cancelled'));
  await expect(check).rejects.toThrow('cancelled');
  expect(calls).toBe(1);
});
