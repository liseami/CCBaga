import {expect, test} from 'bun:test';
import {environmentBrowser, environmentDirty, environmentDraft, moveEnvironmentCard, orderEnvironmentCards, resolveBrowserTarget, targetKey, withoutDraft, type EnvironmentSummary} from './browser-model';

const item = (id: string, extra: Partial<EnvironmentSummary> = {}): EnvironmentSummary => ({
    id, name: id, temporary: false, running: false, cleanup_pending: false, error: null,
    config: {seed: 1, proxy: '', follow_machine: true, language: 'en-US', timezone: 'UTC', native_graphics: true},
    ...extra,
});
const A = 'a'.repeat(32), B = 'b'.repeat(32);

test('first use selects native even when another environment is running', () => {
    expect(resolveBrowserTarget([item(A, {running: true, runtime_status: 'open'})], null)).toEqual({kind: 'native'});
    expect(resolveBrowserTarget(null, 'native')).toEqual({kind: 'native'});
});

test('a stored UUID survives rename, refresh and reordering, not array position', () => {
    expect(resolveBrowserTarget([item(B), item(A, {name: 'renamed'})], A)).toEqual({kind: 'environment', id: A});
    expect(resolveBrowserTarget([item(A), item(B)], B)).toEqual({kind: 'environment', id: B});
});

test('an unread list holds the stored UUID instead of showing another target', () => {
    expect(resolveBrowserTarget(null, A)).toBeNull();
    expect(targetKey(null)).toBeNull();
});

test('a removed or unlisted UUID falls back to native, never to a neighbouring environment', () => {
    expect(resolveBrowserTarget([item(B)], A)).toEqual({kind: 'native'});
    expect(resolveBrowserTarget([], A)).toEqual({kind: 'native'});
    expect(targetKey({kind: 'native'})).toBe('native');
    expect(targetKey({kind: 'environment', id: A})).toBe(A);
});

test('an unsaved draft gates only its own card and save clears only that UUID', () => {
    const a = item(A), b = item(B);
    const drafts = {[A]: {...a.config, seed: 2}};
    expect(environmentDirty(a, drafts)).toBe(true);
    expect(environmentDirty(b, drafts)).toBe(false);
    const both = {...drafts, [B]: {...b.config, proxy: 'http://127.0.0.1:1'}};
    const savedB = withoutDraft(both, B);
    expect(environmentDirty(a, savedB)).toBe(true);
    expect(environmentDirty(b, savedB)).toBe(false);
    // Read-back equal to the draft is clean even before the draft is dropped.
    expect(environmentDirty({...a, config: {...a.config, seed: 2}}, drafts)).toBe(false);
});

test('external Brave references never form an editable draft', () => {
    const brave = item(A, {brave: true, external_profile: '/fixture/brave'});
    expect(environmentDraft(brave, {[A]: {...brave.config, seed: 9}})).toBeNull();
    expect(environmentDirty(brave, {[A]: {...brave.config, seed: 9}})).toBe(false);
});

test('empty catalog and obsolete daily selection resolve to native', () => {
    expect(resolveBrowserTarget(null, null)).toEqual({kind: 'native'});
    expect(resolveBrowserTarget([], null)).toEqual({kind: 'native'});
    expect(resolveBrowserTarget(null, 'daily')).toEqual({kind: 'native'});
    expect(resolveBrowserTarget([item(A)], 'daily')).toEqual({kind: 'native'});
    expect(resolveBrowserTarget([], 'native')).toEqual({kind: 'native'});
});

test('native browser drafts accept only proxy differences and preserve legacy classification', () => {
    expect(environmentBrowser(item(A))).toBe('fingerprint');
    expect(environmentBrowser(item(A, {brave: true}))).toBe('brave');
    for (const browser of ['brave', 'chrome', 'edge'] as const) {
        const native = item(A, {browser, brave: true, fingerprint_configurable: false, proxy_configurable: true});
        expect(environmentBrowser(native)).toBe(browser);
        const stale = {[A]: {...native.config, seed: 99, language: 'ja', timezone: 'Asia/Tokyo'}};
        expect(environmentDirty(native, stale)).toBe(false);
        const changed = {[A]: {...stale[A], proxy: 'http://127.0.0.1:8888'}};
        expect(environmentDraft(native, changed)).toEqual({...native.config, proxy: 'http://127.0.0.1:8888'});
        expect(environmentDirty(native, changed)).toBe(true);
        expect(environmentDraft({...native, proxy_configurable: false}, changed)).toBeNull();
    }
});


test('personal order survives renamed cards and refresh; new cards append and missing IDs are ignored', () => {
    const C = 'c'.repeat(32);
    expect(orderEnvironmentCards([item(A), item(B, {name: 'new name'}), item(C), item('daily', {daily:true})], ['gone', B, B, A]).map(v => v.id)).toEqual([B, A, C]);
    expect(orderEnvironmentCards([item(A), item(C)], [B, A]).map(v => v.id)).toEqual([A, C]);
});

test('dropping before or after a card moves it by ID and refuses the pinned native card', () => {
    const C = 'c'.repeat(32);
    expect(moveEnvironmentCard([A, B, C], A, C, true)).toEqual([B, C, A]);
    expect(moveEnvironmentCard([A, B, C], C, A, false)).toEqual([C, A, B]);
    expect(moveEnvironmentCard([A, B, C], B, 'native', false)).toBeNull();
    expect(moveEnvironmentCard([A, B, C], B, B, true)).toBeNull();
});
