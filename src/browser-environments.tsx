/**
 * [INPUT]: 独立环境命令、受限配置、只读机器时区目录、原生环境卡数据与详情，以及共享 YAML 文案。
 * [OUTPUT]: 原生环境固定首位；独立卡按 UUID 保存自定义顺序；可显式导出已关闭的托管资料；保留原生/UUID 选择、独立配置和原装浏览器代理边界。
 * [POS]: 浏览器目录与选择边界；不切换 Claude 身份，不向独立环境展示原生缓存或实测报告，不接触资料路径。
 * [PROTOCOL]: 变更时更新此头部，然后检查 CLAUDE.md
 */
import {useEffect, useLayoutEffect, useRef, useState, type ReactNode} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {Button, Checkbox, Input, Panel, PanelHeader, Select} from 'cromma-ui';
import {AppDialog} from './dialog';
import {BrowserAddDialog} from './browser-discovery';
import {BrowserExportDialog} from './browser-export-dialog';
import {useI18n} from './i18n';
import {NATIVE_TARGET, environmentBrowser, environmentFingerprint, environmentDirty, environmentDraft, moveEnvironmentCard, orderEnvironmentCards, resolveBrowserTarget, targetKey, withoutDraft, type BrowserConfig, type EnvironmentBrowser, type EnvironmentDrafts, type EnvironmentSnapshot, type EnvironmentSummary} from './browser-model';

type Creator = {name: string; temporary: boolean; browser: EnvironmentBrowser};
const browsers: {value: EnvironmentBrowser; label: string}[] = [
    {value: 'fingerprint', label: 'Fingerprint (CCBaga-B)'},
    {value: 'chrome', label: 'Chrome'},
    {value: 'brave', label: 'Brave'},
    {value: 'edge', label: 'Edge'},
];
const browserName = (item: EnvironmentSummary) => browsers.find(browser => browser.value === environmentBrowser(item))!.label;
function Migration({item, locked, dirty, act}: {
    item: EnvironmentSummary; locked: boolean; dirty: boolean;
    act: (command: string, args: Record<string, unknown>) => Promise<EnvironmentSnapshot | false>;
}) {
    const {t} = useI18n();
    const source = environmentBrowser(item);
    const options = browsers.filter(option => option.value !== source);
    const [choice, setChoice] = useState<EnvironmentBrowser | null>(null);
    const target = item.preview ?? choice;
    const blocked = locked || dirty || item.running || !!item.error;
    async function migrate(action: 'preview'|'switch'|'cancel') {
        if (!target || locked) return;
        const result = await act('browser_environment_migrate', {id:item.id, source, target, action});
        if (result && action !== 'preview') setChoice(null);
    }
    if (!target) return <Button size="small" variant="secondary" disabled={blocked}
        onClick={() => setChoice(options.find(option => option.value !== 'fingerprint')!.value)}>{t("迁移浏览器")}</Button>;
    return <Panel className="system-card"><PanelHeader title={t("迁移浏览器")}/><div className="system-card-body">
        <label>{t("目标浏览器")}</label>
        <Select aria-label={t("目标浏览器")} value={target} items={options} disabled={locked || !!item.preview}
            onValueChange={value => { const match = options.find(option => option.value === value); if (match) setChoice(match.value); }}/>
        <p className="system-hint">{t("首次使用目标浏览器时带入本卡书签；切回时沿用已有资料。登录可能需要重新验证。")}</p>
        {item.preview && <p role="status">{t("试用中。本卡仍默认使用 {v0}。", {v0: browserName(item)})}</p>}
        <div className="system-card-actions">
            {target !== 'fingerprint' && <Button variant="secondary" size="small" disabled={blocked} onClick={() => void migrate('preview')}>{t("试开浏览器")}</Button>}
            <Button variant="ink" size="small" disabled={blocked} onClick={() => void migrate('switch')}>{t("确认切换")}</Button>
            <Button variant="ghost" size="small" disabled={locked} onClick={() => item.preview ? void migrate('cancel') : setChoice(null)}>{t(item.preview ? "退出试用" : "取消")}</Button>
        </div>
    </div></Panel>;
}
/** The native card stays owned by BrowserPanel; running=null means its state has not been read back. */
export type NativeCard = {running: boolean | null; linked: boolean; summary: string | null; footer: ReactNode; detail: ReactNode};
const languages = ['en-US', 'en-CA', 'en-GB', 'en-SG', 'en-AU', 'en', 'zh-Hans', 'zh-Hant', 'fr', 'de', 'es', 'it', 'ja', 'ko'];
const STORAGE = 'browser-environment-selected-v2';

export function BrowserEnvironments({disabled = false, platform, timezones = [], native, onBusy, onRefresh}: {
    disabled?: boolean;
    platform?: string;
    timezones?: string[];
    native: NativeCard;
    onBusy?: (busy: boolean) => void;
    onRefresh?: () => Promise<void>;
}) {
    const {t} = useI18n();
    const [snapshot, setSnapshot] = useState<EnvironmentSnapshot | null>(null);
    const [busy, setBusy] = useState(false), [error, setError] = useState('');
    const [pending, setPending] = useState<{command:string; id?:string}|null>(null);
    const [creator, setCreator] = useState<Creator | null>(null);
    const [renaming, setRenaming] = useState<EnvironmentSummary | null>(null);
    const [renameValue, setRenameValue] = useState('');
    const [removing, setRemoving] = useState<EnvironmentSummary | null>(null);
    const [accepted, setAccepted] = useState(false);
    const [adding, setAdding] = useState(false);
    // Unsaved edits are kept per UUID, so one environment's draft can never be saved into another.
    const [drafts, setDrafts] = useState<EnvironmentDrafts>({});
    const gate = useRef(false), reading = useRef(false), live = useRef(true), revision = useRef(0);
    const [stored, setStored] = useState<string | null>(() => {
        try { return localStorage.getItem(STORAGE); } catch { return null; }
    });
    const [order, setOrder] = useState<string[]>(() => {
        try {
            const value: unknown = JSON.parse(localStorage.getItem('browser-environment-order-v1') ?? '[]');
            return Array.isArray(value) ? value.filter(id => typeof id === 'string' && /^[a-f0-9]{32}$/.test(id)) : [];
        } catch { return []; }
    });
    const ordered = orderEnvironmentCards(snapshot?.items ?? [], order);
    const dragging = useRef<string | null>(null);
    const dragFromControl = useRef(false);
    const [dropHint, setDropHint] = useState<{id:string; after:boolean} | null>(null);
    const [feedback, setFeedback] = useState('');
    const [exportAlert, setExportAlert] = useState<EnvironmentSummary | null>(null);
    const target = resolveBrowserTarget(snapshot?.items ?? null, stored);
    const key = targetKey(target);
    const active = target?.kind === 'environment' ? snapshot?.items.find(item => item.id === target.id) ?? null : null;
    const cardGroup = useRef<HTMLDivElement>(null);
    const [outline, setOutline] = useState('');
    useLayoutEffect(() => {
        const group = cardGroup.current;
        if (!group) return;
        const rail = group.querySelector<HTMLElement>('.environment-card-selector');
        const report = group.querySelector<HTMLElement>('.environment-detail');
        if (!rail || !report) return;
        function measure() {
            const card = group!.querySelector<HTMLElement>('.environment-card-frame.selected');
            const box = group!.getBoundingClientRect(), panel = report!.getBoundingClientRect();
            const w = box.width - 1, h = box.height - 1, t = panel.top - box.top + 1, r = 16;
            const c = card?.getBoundingClientRect();
            if (!c || c.right <= box.left || c.left >= box.right) {
                setOutline(`M ${r+1} ${t} H ${w-r} Q ${w} ${t} ${w} ${t+r} V ${h-r} Q ${w} ${h} ${w-r} ${h} H ${r+1} Q 1 ${h} 1 ${h-r} V ${t+r} Q 1 ${t} ${r+1} ${t} Z`);
                return;
            }
            const x = Math.max(1, c.left-box.left), right = Math.min(w,c.right-box.left), y = c.top-box.top+1;
            const leftCorner = Math.min(r,Math.max(0,(x-1)/2)), rightCorner = Math.min(r,Math.max(0,(w-right)/2));
            // Card radius 16 + frame padding 8: the tab corner stays concentric with the card inside it.
            const cap = Math.min(24,(right-x)/2);
            setOutline(`M 1 ${t+leftCorner} Q 1 ${t} ${1+leftCorner} ${t} H ${x-leftCorner} Q ${x} ${t} ${x} ${t-leftCorner} V ${y+cap} Q ${x} ${y} ${x+cap} ${y} H ${right-cap} Q ${right} ${y} ${right} ${y+cap} V ${t-rightCorner} Q ${right} ${t} ${right+rightCorner} ${t} H ${w-rightCorner} Q ${w} ${t} ${w} ${t+rightCorner} V ${h-r} Q ${w} ${h} ${w-r} ${h} H ${r+1} Q 1 ${h} 1 ${h-r} Z`);
        }
        measure();
        const resize = new ResizeObserver(measure);
        resize.observe(group); resize.observe(rail); resize.observe(report);
        rail.addEventListener('scroll', measure, {passive:true});
        return () => { resize.disconnect(); rail.removeEventListener('scroll', measure); };
    }, [key, snapshot?.items.length, order]);
    const externalBusy = useRef(disabled);
    externalBusy.current = disabled;
    // Persist the resolved target, including the safe native fallback after a deletion.
    useEffect(() => {
        if (!key || key === stored) return;
        setStored(key);
        try { localStorage.setItem(STORAGE, key); } catch { /* Optional UI preference. */ }
    }, [key, stored]);
    // Card clicks select in the capture phase, before a card button starts its own locked action.
    function select(next: string) {
        if (gate.current || externalBusy.current) return;
        setStored(next); setError('');
        try { localStorage.setItem(STORAGE, next); } catch { /* Optional UI preference. */ }
    }

    useEffect(() => { onBusy?.(busy); return () => onBusy?.(false); }, [busy, onBusy]);
    async function read() {
        if (gate.current || reading.current || externalBusy.current) return;
        reading.current = true;
        const began = revision.current;
        try {
            const next = await invoke<EnvironmentSnapshot>('browser_environments_read');
            if (live.current && began === revision.current) setSnapshot(next);
        } catch (e) {
            if (live.current && began === revision.current) { setError(String(e)); setSnapshot(null); }
        } finally { reading.current = false; }
    }
    useEffect(() => {
        live.current = true;
        void read();
        const timer = window.setInterval(() => void read(), 2000);
        const focus = () => void read();
        window.addEventListener('focus', focus);
        return () => { live.current = false; window.clearInterval(timer); window.removeEventListener('focus', focus); };
    }, []);

    async function act(command: string, args: Record<string, unknown> = {}) {
        if (gate.current || externalBusy.current) return false;
        gate.current = true; revision.current += 1; setBusy(true); setPending({command, id: typeof args.id === 'string' ? args.id : undefined}); setError('');
        try {
            const next = await invoke<EnvironmentSnapshot>(command, args);
            if (live.current) setSnapshot(next);
            return next;
        } catch (e) {
            if (live.current) setError(String(e));
            try {
                const next = await invoke<EnvironmentSnapshot>('browser_environments_read');
                if (live.current) setSnapshot(next);
            } catch { if (live.current) setSnapshot(null); }
            return false;
        } finally { gate.current = false; if (live.current) { setBusy(false); setPending(null); } }
    }

    function status(item: EnvironmentSummary) {
        if (pending?.id === item.id && pending.command === 'browser_environment_quit') return t("正在关闭");
        if (pending?.id === item.id && pending.command === 'browser_environment_launch') return t("正在打开");
        switch (item.runtime_status) {
            case 'open': return t("已打开");
            case 'background': return t("后台运行");
            case 'residual': return t("后台未退出");
            case 'starting': return t("正在打开");
            case 'closing': return t("正在关闭");
            case 'checking': return t("正在确认");
            case 'unknown': return t("状态未知");
            case 'stopped': return t(item.cleanup_pending ? "等待清理" : "已关闭");
            default: return t(item.running ? "运行中" : item.cleanup_pending ? "等待清理" : "已关闭");
        }
    }
    const nativeStatus = t(native.running === null ? "状态未知" : native.running ? "运行中" : "已关闭");
    const background = (item:EnvironmentSummary) => item.runtime_status === 'background' || item.runtime_status === 'residual';
    const locked = busy || disabled;
    const removalCurrent = removing ? snapshot?.items.find(item => item.id === removing.id) : null;
    const renameCurrent = renaming ? snapshot?.items.find(item => item.id === renaming.id) : null;
    const renameValid = !!renameValue.trim() && Array.from(renameValue.trim()).length <= 80 && !/[\u0000-\u001f\u007f-\u009f]/.test(renameValue.trim());
    const creatorValid = !!creator?.name.trim() && Array.from(creator.name.trim()).length <= 80;
    // Native managed browsers expose only proxy; external references keep their original settings.
    const draft = active ? environmentDraft(active, drafts) : null;
    const dirty = !!active && environmentDirty(active, drafts);
    const draftValid = !!draft && !!active && (!environmentFingerprint(active) || (Number.isInteger(draft.seed) && draft.seed > 0 && draft.seed <= 4294967295 && !!draft.timezone.trim()));
    const editLocked = locked || !active || !!active.preview || active.running || active.cleanup_pending || !!active.error;
    async function saveName() {
        if (!renaming || !renameCurrent || locked || !renameValid) return;
        if (await act('browser_environment_rename', {id: renaming.id, name: renameValue.trim()}) && live.current) setRenaming(null);
    }
    function editConfig<K extends keyof BrowserConfig>(field: K, value: BrowserConfig[K]) {
        if (!active || !draft) return;
        const id = active.id, base = draft;
        setDrafts(old => ({...old, [id]: {...(old[id] ?? base), [field]: value}}));
    }
    async function saveConfig() {
        if (!active || !draft || editLocked || !dirty || !draftValid) return;
        const id = active.id;
        // Explicit UUID and the current server-side name; the snapshot returned by the command is the read-back.
        if (await act('browser_environment_save', {id, name: active.name, config: draft}) && live.current)
            setDrafts(old => withoutDraft(old, id));
    }
    async function create() {
        if (!creator || locked || !creatorValid) return;
        const previous = new Set(snapshot?.items.map(item => item.id));
        const next = await act('browser_environment_create', {name: creator.name.trim(), temporary: creator.temporary, browser: creator.browser, config: null});
        if (!next || !live.current) return;
        const created = next.items.find(item => !previous.has(item.id));
        setCreator(null);
        if (created) select(created.id);
    }
    async function refresh() {
        if (await act('browser_environments_read')) await onRefresh?.();
    }
    function begin(temporary: boolean) {
        setError('');
        setCreator({name: '', temporary, browser: !temporary && platform === 'macos' ? 'chrome' : 'fingerprint'});
    }
    const running = (snapshot?.items.filter(item => item.running).length ?? 0) + (native.running ? 1 : 0);

    function move(from: string, to: string, after: boolean) {
        if (locked) return;
        const next = moveEnvironmentCard(ordered.map(item => item.id), from, to, after);
        if (!next) return;
        try { localStorage.setItem('browser-environment-order-v1', JSON.stringify(next)); }
        catch { setError(t('无法保存卡片顺序。')); return; }
        setOrder(next);
        setFeedback(t('已移动 {v0}，当前位置 {v1}/{v2}。', {v0: ordered.find(item => item.id === from)?.name ?? '', v1: next.indexOf(from) + 1, v2: next.length}));
    }
    async function exportBrowser(item: EnvironmentSummary, selected: string[]) {
        if (gate.current || externalBusy.current) return;
        gate.current = true; setBusy(true); setError(''); setFeedback('');
        try {
            const result = await invoke<{file:string; skipped:number} | null>('browser_environment_export', {id: item.id, selected});
            if (live.current) {
                setExportAlert(null);
                if (result) setFeedback(t(result.skipped ? '已导出：{v0}。{v1} 项未能读取，详情见归档。' : '已导出：{v0}', {v0:result.file, v1:result.skipped}));
            }
        } catch (e) { if (live.current) setError(String(e)); }
        finally { gate.current = false; if (live.current) setBusy(false); }
    }
    const renderCard = (item: EnvironmentSummary, index: number) => (<div key={item.id} role="listitem"
        className={`environment-card-frame${key === item.id ? ' selected' : ''}${dropHint?.id === item.id ? (dropHint.after ? ' drop-after' : ' drop-before') : ''}`}
        onDragOver={event => {
            if (!dragging.current || dragging.current === item.id || locked) return;
            event.preventDefault(); event.dataTransfer.dropEffect = 'move';
            const rect = event.currentTarget.getBoundingClientRect();
            const after = event.clientX > rect.left + rect.width / 2;
            setDropHint(old => old?.id === item.id && old.after === after ? old : {id: item.id, after});
        }} onDragLeave={event => { if (!(event.relatedTarget instanceof Node) || !event.currentTarget.contains(event.relatedTarget)) setDropHint(null); }}
        onDrop={event => {
            const from = dragging.current; dragging.current = null; setDropHint(null);
            if (!from) return;
            event.preventDefault();
            const rect = event.currentTarget.getBoundingClientRect();
            move(from, item.id, event.clientX > rect.left + rect.width / 2);
        }}>
                        <article className={`identity-card browser-environment-card${item.running && item.runtime_status !== 'unknown' ? ' current' : ''}${background(item) ? ' environment-background' : ''}`}
                            draggable={!locked && ordered.length > 1} onPointerDownCapture={event => {
                                dragFromControl.current = event.target instanceof Element && !!event.target.closest('button,input,select,a');
                            }} onDragStart={event => {
                                if (locked || dragFromControl.current || ordered.length < 2) { event.preventDefault(); return; }
                                dragging.current = item.id;
                                event.dataTransfer.effectAllowed = 'move';
                                event.dataTransfer.setData('text/plain', 'CCBaga');
                                event.dataTransfer.setDragImage(event.currentTarget, event.currentTarget.clientWidth / 2, 42);
                            }} onDragEnd={() => { dragging.current = null; setDropHint(null); }}
                            aria-label={`${item.name} · ${status(item)}`} onClickCapture={event => {
                                if (!(event.target instanceof Element) || !event.target.closest('.environment-card-order')) select(item.id);
                            }}>
                            <div className="identity-card-head"><div className="identity-avatar" aria-hidden="true">{Array.from(item.name)[0]?.toUpperCase()}</div><span className="identity-live-badge">{status(item)}</span></div>
                            {ordered.length > 1 && <div className="environment-card-order" role="group" aria-label={t('调整 {v0} 的顺序', {v0:item.name})}>
                                <button type="button" disabled={locked || index === 0} aria-label={t('左移 {v0}', {v0:item.name})} onClick={event => {event.stopPropagation(); if (index > 0) move(item.id, ordered[index-1].id, false);}}>←</button>
                                <span aria-hidden="true" className="environment-drag-grip" title={t('左右拖动排序')}>⠿</span>
                                <button type="button" disabled={locked || index === ordered.length - 1} aria-label={t('右移 {v0}', {v0:item.name})} onClick={event => {event.stopPropagation(); if (index + 1 < ordered.length) move(item.id, ordered[index+1].id, true);}}>→</button>
                            </div>}
                            <h3 className="environment-card-name">
                                <button type="button" className="environment-card-choice" disabled={locked} aria-pressed={key === item.id}
                                    aria-label={t("选择环境 {v0}", {v0: item.name})} onClick={() => select(item.id)}>{item.name}</button>
                                {!item.daily && <button type="button" className="environment-card-rename" disabled={locked} aria-label={t("重命名环境 {v0}", {v0: item.name})}
                                    onClick={() => { setError(''); setRenaming(item); setRenameValue(item.name); }}>✎</button>}
                            </h3>
                            <div className="identity-badges"><span className="identity-status-badge">{environmentFingerprint(item) ? t(item.temporary ? "一次性环境" : "长期环境") : browserName(item)}</span></div>
                            <div className="identity-account environment-config-summary">{item.source ? t(item.source) : !environmentFingerprint(item) ? t("独立资料环境") : item.config.follow_machine ? t("语言与时区跟随机器") : `${item.config.language} · ${item.config.timezone}`}</div>
                            {background(item) && <p className="environment-runtime-hint" role="status">{t(item.runtime_status === 'residual' ? "相关后台进程未退出" : "未见窗口，进程仍在")}</p>}
                            {item.error && <p role="alert" className="environment-card-error" title={t(item.error)}>{t(item.error)}</p>}
                            <div className="identity-card-footer">
                                <Button size="small" variant="secondary" disabled={locked || (item.cleanup_pending && !item.running) || !!item.error || environmentDirty(item, drafts)} onClick={() => void act('browser_environment_launch', {id: item.id})}>{t("打开窗口")}</Button>
                                {!item.daily && <Button size="small" variant="ghost" disabled={locked || !item.running} loading={pending?.command === 'browser_environment_quit' && pending.id === item.id}
                                    onClick={() => void act('browser_environment_quit', {id: item.id})}>{t("关闭浏览器")}</Button>}
                            </div>
                        </article>
                    </div>);

    return <Panel className="system-card" aria-label={t("浏览器目录")}>
        <PanelHeader title={t("浏览器目录")} actions={<div className="environment-directory-status">{snapshot && <span role="status" className="system-card-number">{t("{v0} 个环境 · {v1} 运行中", {v0: snapshot.items.length + 1, v1: running})}</span>}<Button size="small" variant="secondary" disabled={locked} onClick={() => void refresh()}>{t("刷新状态")}</Button></div>}/>
        <div className="system-card-body">
            <div className="browser-actions">
                <Button variant="ink" disabled={locked || !snapshot} onClick={() => setAdding(true)}>{t("添加环境")}</Button>
                {snapshot?.items.some(item => item.temporary && item.cleanup_pending && !item.running) && <Button variant="ghost" disabled={locked} onClick={() => void act('browser_environments_cleanup')}>{t("清理一次性残留")}</Button>}
            </div>
            {error && <p role="alert" className="system-feedback error">{t(error)}</p>}
            {!!snapshot?.errors?.length && <div role="alert" className="system-feedback error">
                <p>{t("部分环境配置无法读取，资料已保留；其他环境仍可使用。")}</p>
                {snapshot.errors.map(item => <p key={item.id}><span>{t("未读取环境 {v0}", {v0: item.id})}</span><br/>{t(item.error)}</p>)}
            </div>}
            {!snapshot && <p role="status" className="system-hint">{t("环境状态尚未读取。")}</p>}
            <div className="environment-card-report-group" ref={cardGroup}>
                <svg className="environment-selection-outline" aria-hidden="true"><path d={outline}/></svg>
                <div className="environment-card-selector" role="list" aria-label={t("浏览器目录")}>
                    <div role="listitem" className={`environment-card-frame${key === NATIVE_TARGET ? ' selected' : ''}`}>
                        <article className={`identity-card browser-environment-card${native.running ? ' current' : ''}`}
                            aria-label={`${t("原生环境")} · ${nativeStatus}`} onClickCapture={() => select(NATIVE_TARGET)}>
                            <div className="identity-card-head"><div className="identity-avatar" aria-hidden="true">{Array.from(t("原生环境"))[0]?.toUpperCase()}</div><span className="identity-live-badge">{nativeStatus}</span></div>
                            <h3 className="environment-card-name">
                                <button type="button" className="environment-card-choice" disabled={locked} aria-pressed={key === NATIVE_TARGET}
                                    aria-label={t("选择环境 {v0}", {v0: t("原生环境")})} onClick={() => select(NATIVE_TARGET)}>{t("原生环境")}</button>
                            </h3>
                            {native.linked && <div className="identity-badges"><span className="identity-status-badge">{t("身份联动")}</span></div>}
                            {native.summary && <div className="identity-account environment-config-summary">{native.summary}</div>}
                            <div className="identity-card-footer">{native.footer}</div>
                        </article>
                    </div>
                    {ordered.map(renderCard)}
                </div>
                <section className="environment-detail" aria-label={key === NATIVE_TARGET ? t("原生环境") : active?.name}>
                    {feedback && <p role="status" className="system-hint">{feedback}</p>}
                    {key === NATIVE_TARGET ? <>
                        <div className="environment-detail-heading"><h3>{t("原生环境")}</h3><span>{nativeStatus}</span></div>
                        {native.detail}
                    </> : active ? <div key={active.id}>
                        <div className="environment-detail-heading"><h3>{active.name}</h3><span>{status(active)}</span></div>
                        {platform === 'macos' && !active.daily && !active.temporary && !active.external_profile &&
                            <Migration key={active.id + environmentBrowser(active)} item={active} locked={locked} dirty={dirty} act={act}/>}
                        {!active.daily && !active.external_profile && <div className="browser-actions">
                            <Button size="small" variant="secondary" disabled={locked || active.running || !!active.preview || !!active.error || active.cleanup_pending}
                                onClick={() => {setError(''); setExportAlert(active);}}>{t('导出浏览器资料')}</Button>
                            {active.running && <span className="system-hint">{t('关闭浏览器后可导出。')}</span>}
                        </div>}
                        {active.source && <p className="system-hint">{t(active.source)}</p>}
                        {active.external_profile && <p className="system-hint">{active.external_profile}</p>}
                        {!environmentFingerprint(active) && <p className="system-hint">{t("独立资料环境；不提供完整指纹配置。")}</p>}
                        {!draft ? <p className="system-hint">{t("此环境沿用浏览器原设置，请在浏览器中配置。")}</p> : <div className="environment-settings">
                            <Panel className="system-card"><PanelHeader title={t(environmentFingerprint(active) ? "指纹与代理设置" : "浏览器代理")}/><div className="system-card-body">
                                {environmentFingerprint(active) && <>
                                <label htmlFor="environment-seed">{t("稳定指纹种子")}</label>
                                <Input id="environment-seed" type="number" min={1} max={4294967295} value={draft.seed} disabled={editLocked} onChange={event => editConfig('seed', Number(event.currentTarget.value))}/>
                                </>}
                                <label htmlFor="environment-proxy">{t("浏览器代理")}</label>
                                <Input id="environment-proxy" placeholder={t("留空沿用当前网络")} value={draft.proxy} disabled={editLocked} onChange={event => editConfig('proxy', event.currentTarget.value)}/>
                                {environmentFingerprint(active) && <>
                                <label className="browser-toggle"><Checkbox checked={draft.follow_machine} disabled={editLocked} onCheckedChange={value => editConfig('follow_machine', value === true)}/>{t("语言与时区跟随机器")}</label>
                                {!draft.follow_machine && <>
                                    <label>{t("网页语言")}</label>
                                    <Select aria-label={t("浏览器语言")} value={draft.language} disabled={editLocked} onValueChange={value => { if (value) editConfig('language', value); }} items={languages.map(value => ({value, label: value}))}/>
                                    <label>{t("网页时区")}</label>
                                    <Select aria-label={t("浏览器时区")} value={draft.timezone} disabled={editLocked} onValueChange={value => { if (value) editConfig('timezone', value); }} items={[...new Set([draft.timezone, ...timezones])].map(value => ({value, label: value}))}/>
                                </>}
                                <label className="browser-toggle" title={draft.seeded_media ? t("取消勾选后，Canvas、元素矩形、GPU 和音频使用此环境的种子设置。") : t("仅控制 Canvas 与页面元素矩形；取消勾选仅请求种子扰动，不代表完整设备指纹。")}><Checkbox checked={draft.native_graphics} disabled={editLocked} onCheckedChange={value => editConfig('native_graphics', value === true)}/>{t("保留原始图形特征")}</label>
                                </>}
                                {dirty && <p className="system-hint" role="status">{t("先保存设置，再打开窗口。")}</p>}
                                <div className="system-card-actions">
                                    <Button variant="ink" size="small" disabled={editLocked || !dirty || !draftValid} loading={pending?.command === 'browser_environment_save' && pending.id === active.id} onClick={() => void saveConfig()}>{t("保存设置")}</Button>
                                    {dirty && <Button variant="ghost" size="small" disabled={locked} onClick={() => { const id = active.id; setDrafts(old => withoutDraft(old, id)); }}>{t("取消")}</Button>}
                                </div>
                            </div></Panel>
                        </div>}
                        {!active.daily && <div className="environment-danger">
                            <Button variant="ghost" size="small" disabled={locked || !!active.preview || (!active.external_profile && (active.running || !!active.error))} onClick={() => { setAccepted(false); setRemoving(active); }}>{t(active.external_profile ? "解除引用" : "删除环境")}</Button>
                        </div>}
                    </div> : <p role="status" className="system-hint">{t("环境状态尚未读取。")}</p>}
                </section>
            </div>
        </div>

        <BrowserAddDialog open={adding} disabled={locked} onOpenChange={setAdding} onCreate={begin} onReference={async (name, path) => {
            const next = await act('browser_environment_reference', {name, path});
            if (next) { setAdding(false); select(next.items.find(item => item.external_profile === path)?.id ?? NATIVE_TARGET); }
            return !!next;
        }}/>
        <AppDialog open={!!renaming} onOpenChange={open => { if (!open && !locked) setRenaming(null); }} title={t("重命名环境")} footer={<>
            <Button variant="secondary" disabled={locked} onClick={() => setRenaming(null)}>{t("取消")}</Button>
            <Button variant="ink" disabled={locked || !renameCurrent || !renameValid} loading={busy} onClick={() => void saveName()}>{t("保存")}</Button>
        </>}>
            <div className="system-card-body">
                <label htmlFor="environment-rename">{t("环境名称")}</label>
                <Input id="environment-rename" value={renameValue} disabled={locked} onChange={event => setRenameValue(event.currentTarget.value)}
                    onKeyDown={event => { if (event.key === 'Enter' && !event.nativeEvent.isComposing) { event.preventDefault(); void saveName(); } }}/>
                {!renameValid && <p className="system-hint">{t("环境名称须为 1–80 个字符且不能包含控制字符。")}</p>}
                {error && <p role="alert" className="system-feedback error">{t(error)}</p>}
                {renaming && !renameCurrent && <p role="status" className="system-hint">{t("环境状态已变化，暂时无法保存。请关闭编辑并刷新。")}</p>}
            </div>
        </AppDialog>

        {exportAlert && <BrowserExportDialog key={exportAlert.id} id={exportAlert.id} name={exportAlert.name} locked={locked} error={error}
            close={() => setExportAlert(null)} save={files => void exportBrowser(exportAlert, files)}/>}

        <AppDialog open={!!creator} onOpenChange={open => { if (!open && !locked) setCreator(null); }} title={t(creator?.temporary ? "新建一次性环境" : "新建长期环境")} footer={<>
            <Button variant="secondary" disabled={locked} onClick={() => setCreator(null)}>{t("取消")}</Button>
            <Button variant="ink" disabled={locked || !creatorValid} loading={busy} onClick={() => void create()}>{t(creator?.browser === 'fingerprint' ? "创建并配置" : "创建")}</Button>
        </>}>
            <div className="system-card-body">
                <label>{t("浏览器类型")}</label>
                <Select aria-label={t("浏览器类型")} value={creator?.browser ?? 'fingerprint'} disabled={locked || !!creator?.temporary}
                    items={browsers} onValueChange={value => {
                        const browser = browsers.find(item => item.value === value)?.value;
                        if (browser) setCreator(old => old ? {...old, browser} : old);
                    }}/>
                {creator?.browser !== 'fingerprint' && <p className="system-hint">{t("独立资料环境；不提供完整指纹配置。")}</p>}
                <label htmlFor="environment-name">{t("环境名称")}</label>
                <Input id="environment-name" value={creator?.name || ''} disabled={locked} onChange={event => { const name = event.currentTarget.value; setCreator(old => old ? {...old, name} : old); }}
                    onKeyDown={event => { if (event.key === 'Enter' && !event.nativeEvent.isComposing) { event.preventDefault(); void create(); } }}/>
                {error && <p role="alert" className="system-feedback error">{t(error)}</p>}
            </div>
        </AppDialog>

        <AppDialog alert className="identity-delete-alert" open={!!removing} onOpenChange={open => { if (!open && !locked) { setRemoving(null); setAccepted(false); } }} title={t("删除环境")} description={t(removing?.external_profile ? "仅解除 CCBaga 登记；不关闭浏览器，不删除磁盘资料。" : "永久删除所选环境的登录、密码、书签、历史、扩展、设置和缓存，不创建备份。")} footer={<>
            <Button variant="secondary" data-dialog-cancel disabled={locked} onClick={() => { setRemoving(null); setAccepted(false); }}>{t("取消")}</Button>
            <Button variant="ink" className="identity-delete-button" disabled={locked || !accepted || !removalCurrent || (!removalCurrent.external_profile && (removalCurrent.running || !!removalCurrent.error))} loading={busy} onClick={() => { if (!removing || !accepted || !removalCurrent || (!removalCurrent.external_profile && (removalCurrent.running || removalCurrent.error))) return; void act('browser_environment_delete', {id: removing.id}).then(ok => { if (ok && live.current) { setRemoving(null); setAccepted(false); } }); }}>{t(removing?.external_profile ? "解除引用" : "确认删除环境")}</Button>
        </>}>
            <div className="identity-confirm">
                <strong>{removing?.name}</strong>
                <p>{t("其他独立环境、身份联动资料和身份保险库不受影响。")}</p>
                <Checkbox checked={accepted} disabled={locked} onCheckedChange={value => setAccepted(value === true)} label={t("我知道此操作无法撤销")}/>
                {error && <p role="alert" className="system-feedback error">{t(error)}</p>}
            </div>
        </AppDialog>
    </Panel>;
}
