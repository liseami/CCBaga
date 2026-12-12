import {useEffect, useRef, useState, type ReactNode} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {Button} from 'cromma-ui';
import {AppDialog} from './dialog';
import {useI18n} from './i18n';

const groups = [
    {label:'浏览资料', files:[['bookmarks.html','书签'],['history.csv','浏览记录'],['downloads.csv','下载记录']]},
    {label:'环境与配置', files:[['environment.json','环境设置'],['preferences.json','浏览器偏好'],['extensions.json','扩展清单']]},
] as const;

function Pick({total, checked, onChange, disabled, children}: {
    total:number; checked:number; disabled:boolean; onChange:(checked:boolean)=>void; children:ReactNode;
}) {
    const box = useRef<HTMLInputElement>(null);
    useEffect(() => { if (box.current) box.current.indeterminate = checked > 0 && checked < total; }, [total, checked]);
    return <label className="browser-export-pick"><input ref={box} type="checkbox" checked={total > 0 && checked === total}
        disabled={disabled || total === 0} onChange={event => onChange(event.currentTarget.checked)}/>{children}</label>;
}

export function BrowserExportDialog({id, name, locked, error, close, save}: {
    id:string; name:string; locked:boolean; error:string; close:()=>void; save:(files:string[])=>void;
}) {
    const {t} = useI18n();
    const [files, setFiles] = useState<string[] | null>(null);
    const [selected, setSelected] = useState<string[]>([]);
    const [problem, setProblem] = useState('');
    useEffect(() => {
        let active = true;
        invoke<string[]>('browser_environment_export_files', {id}).then(list => {
            if (active) {setFiles(list); setSelected(list);}
        }, reason => { if (active) setProblem(String(reason)); });
        return () => { active = false; };
    }, [id]);
    const ready = files ?? [];
    function toggle(names: readonly string[], checked:boolean) {
        setSelected(current => ready.filter(file => names.includes(file) ? checked : current.includes(file)));
    }
    return <AppDialog open onOpenChange={open => {if (!open && !locked) close();}} title={t('导出浏览器资料')}
        description={t('导出为未加密文件，可能含个人书签和历史。不会导出密码、Cookie、登录会话或站点存储。')}
        footer={<><Button variant="secondary" disabled={locked} onClick={close}>{t('取消')}</Button>
            <Button variant="ink" disabled={locked || selected.length === 0} loading={locked} onClick={() => save(selected)}>{t('选择保存位置')}</Button></>}>
        <div className="browser-export-tree">
            <strong>{name}</strong>
            {!files && !problem && <p role="status">{t('正在读取可导出的文件。')}</p>}
            {(problem || error) && <p role="alert" className="system-feedback error">{t(problem || error)}</p>}
            {files && <>
                <Pick total={ready.length} checked={selected.length} disabled={locked} onChange={value => toggle(ready, value)}>
                    {t('选择全部')}<span>{t('{v0}/{v1} 个文件', {v0:selected.length,v1:ready.length})}</span>
                </Pick>
                {groups.map(group => {
                    const available = group.files.map(([file]) => file).filter(file => ready.includes(file));
                    return <fieldset key={group.label}>
                        <legend>{t(group.label)}</legend>
                        <Pick total={available.length} checked={available.filter(file => selected.includes(file)).length} disabled={locked} onChange={value => toggle(available, value)}>
                            {t('选择本类')}<span>{t('{v0}/{v1} 个文件', {v0:available.filter(file => selected.includes(file)).length,v1:available.length})}</span>
                        </Pick>
                        <ul>{group.files.map(([file, label]) => <li key={file}>
                            <Pick total={ready.includes(file) ? 1 : 0} checked={Number(selected.includes(file))} disabled={locked} onChange={value => toggle([file], value)}>
                                {t(label)} <span>{ready.includes(file) ? file.split('.').pop()?.toUpperCase() : t('无可导出资料')}</span>
                            </Pick>
                        </li>)}</ul>
                    </fieldset>;
                })}
                <p className="system-hint">{t('选一个文件直接保存；选多个文件打包为 TAR.GZ。')}</p>
            </>}
        </div>
    </AppDialog>;
}
