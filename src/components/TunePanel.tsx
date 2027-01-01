import React from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../i18n';
import { useNetwork } from '../utils/network';
import { preferences, read, write, change, type RunMode, type Quality } from '../utils/tuneMemory';
import type { LuaStrategy } from '../types';
const labels={
 ru:['Режим','Полный','Повторить топ-5','Сравнить два','Профили и история','Игры','Запустить','Качество за 24 часа','Нет замеров','Избранное','Закрепить','Отзыв','Отлично','Проблемы с YouTube','Проблемы с Discord','Без видеосегмента','В финале пять замеров. STUN проверяет UDP, но не голосовой звонок. Прочерк означает отсутствие данных.','Нет успешных запусков','Сначала выберите два разных пресета','Назначения','Открепить','Снять звезду','Расширенный поиск при сбое','Нет сети'],
 uk:['Режим','Повний','Повторити топ-5','Порівняти два','Профілі й історія','Ігри','Запустити','Якість за 24 години','Немає вимірів','Обране','Закріпити','Відгук','Чудово','Проблеми з YouTube','Проблеми з Discord','Без відеосегмента','У фіналі п’ять вимірів. STUN перевіряє UDP, а не голосовий виклик. Риска означає брак даних.','Немає успішних запусків','Оберіть два різні пресети','Призначення','Відкріпити','Зняти зірку','Розширений пошук у разі збою','Немає мережі'],
 en:['Mode','Full','Retest top 5','Compare two','Profiles and history','Games','Start','Quality over 24 hours','No samples','Favorite','Pin','Feedback','Works well','YouTube problems','Discord problems','Skip video segment','Five final measurements. STUN tests UDP connectivity only. A dash means no data.','No successful runs','Choose two distinct presets','Assignments','Unpin','Remove star','Expand search on failure','No network'],
};
function useChanges(){
 const [,refresh]=React.useReducer(n=>n+1,0);
 React.useEffect(()=>{window.addEventListener('tune175',refresh);return()=>window.removeEventListener('tune175',refresh)},[]);
}
const control='min-w-0 max-w-full rounded-control border border-line bg-cardin px-2 py-1 text-xs text-ink2';
export function RatePreset({net,goal,id}:{net:string|null;goal:string;id:string}){
 useChanges();
 const l=labels[useI18n().language];
 if(!net)return null;
 const p=preferences(net,goal),fav=p.favorites.includes(id);
 return <div className="flex flex-wrap gap-1 my-1">
 <button className={control} aria-pressed={fav} title={fav?l[21]:l[9]} onClick={()=>change(net,goal,{favorites:fav?p.favorites.filter(v=>v!==id):[id,...p.favorites]})}>{fav?'★':'☆'} {l[9]}</button>
 <button className={control} aria-pressed={id===p.pin} onClick={()=>change(net,goal,{pin:p.pin===id?'':id})}>{p.pin===id?l[20]:l[10]}</button>
 <select aria-label={l[11]} className={control} value={p.ratings[id]??''} onChange={e=>change(net,goal,{ratings:{...p.ratings,[id]:e.target.value}})}>
 {['','good','youtube','discord'].map((k,i)=><option key={k} value={k}>{l[11+i]}</option>)}</select></div>
}

export function TunePanel({goal,disabled,onStart}:{goal:string;disabled?:boolean;onStart?:(id:string)=>void}){
 useChanges();
 const net=useNetwork()?.id??null;
 const {language}=useI18n(), l=labels[language];
 const p=preferences(net,goal);
 const [items,setItems]=React.useState<LuaStrategy[]>([]);
 React.useEffect(()=>{void invoke<LuaStrategy[]>('list_strategies').then(setItems).catch(()=>setItems([]))},[]);
 const name=(id:string)=>items.find(s=>s.id===id)?.name??id;
 const mode=read<RunMode>('mode','full'), pair=read<string[]>('pair',['','']);
 const data=net?read<Quality[]>(net+'.quality',[]):[];
 const hour=Math.floor(Date.now()/3600000);
 const choose=(value:string,title:string,save:(id:string)=>void)=><select className={control+' flex-1'} aria-label={title} value={value} onChange={e=>save(e.target.value)}>
 <option value="">—</option>{items.map(s=><option key={s.id} value={s.id}>{p.favorites.includes(s.id)?'★ ':''}{s.name}</option>)}</select>;
 return <fieldset disabled={disabled} className="basis-full min-w-0 space-y-2 text-xs">
  <div className="flex flex-wrap gap-2 items-center">{l[0]}
   <select className={control} value={mode} aria-label={l[0]} onChange={e=>write('mode',e.target.value)}>
    <option value="quick">{{ru:'До первого успеха',uk:'До першого успіху',en:'First success'}[language]}</option>
    {['full','recent','compare'].map((v,i)=><option value={v} key={v}>{l[1+i]}</option>)}
   </select>
   <label><input type="checkbox" checked={read('skipVideo',false)} onChange={e=>write('skipVideo',e.target.checked)}/> {l[15]}</label>
  </div>
  {mode!=='quick' && goal!=='discord' && <label className="block">
    <input type="checkbox" checked={read('mediaCheck',true)} onChange={e=>write('mediaCheck',e.target.checked)}/> {({ru:'Автоматически проверить видео YouTube с перемоткой у лидера',uk:'Автоматично перевірити відео YouTube з перемотуванням у лідера',en:'Automatically test YouTube playback and seeking for the leader'})[language]}
  </label>}
  {mode!=='quick' && goal!=='youtube' && <label className="block">
    <input type="checkbox" checked={read('manualVoice',false)} onChange={e=>write('manualVoice',e.target.checked)}/> {({ru:'Дополнительно подтвердить звук Discord вручную (до 3 минут)',uk:'Додатково підтвердити звук Discord вручну (до 3 хвилин)',en:'Also confirm Discord audio manually (up to 3 minutes)'})[language]}
  </label>}
  {mode!=='quick' && ((goal!=='discord'&&read('mediaCheck',true))||(goal!=='youtube'&&read('manualVoice',false))) && /Windows/i.test(navigator.userAgent) &&
    <label className="block"><input type="checkbox" checked={read('mediaChrome',true)} onChange={e=>write('mediaChrome',e.target.checked)}/> {({ru:'Использовать Google Chrome, если установлен',uk:'Використовувати Google Chrome, якщо встановлено',en:'Prefer Google Chrome when installed'})[language]}</label>}
  {!read('skipVideo',false) && mode!=='quick' && goal!=='discord' && <p className="text-ink4">
    {{ru:'Если YouTube не выдаст ссылку на сегмент, измерим скорость на Cloudflare отдельно (512 КиБ).',uk:'Якщо YouTube не надасть посилання на сегмент, окремо перевіримо Cloudflare (512 КіБ).',en:'If no YouTube segment URL is available, a separate Cloudflare test downloads 512 KiB.'}[language]}
  </p>}
  {mode==='compare'&&<div className="grid gap-1">{[0,1].map(i=><div key={i} className="flex gap-2 items-center">{i?'B':'A'}{choose(pair[i],i?'B':'A',id=>write('pair',i?[pair[0],id]:[id,pair[1]]))}</div>)}
    {(!pair[0]||!pair[1]||pair[0]===pair[1])&&l[18]}</div>}
  {mode==='recent'&&<p>{l[22]} · {p.history.find(h=>h.mode!=='compare')?.ids.map(name).join(' · ')||l[17]}</p>}
  <details className="rounded-control border border-line p-2">
    <summary className="cursor-pointer text-accent">{l[4]} · {net?.slice(0,8)??l[23]}</summary>
    <p className="mt-2">{l[16]}</p>
    {net&&<>
    <h4 className="text-ink2 mt-3">{l[19]}</h4>
    <p>{{ru:'Запуск меняет активный пресет целиком. Для игр учитывается текущий режим фильтрации.',uk:'Запуск змінює весь активний пресет. Для ігор діє поточний режим фільтрації.',en:'Start switches the active preset globally. Games use your current filter mode.'}[language]}</p>
    {['youtube','discord','game'].map((key,i)=>{
      const cfg=preferences(net,key);
      const id=key==='game'?cfg.game:cfg.pin;
      const title=['YouTube','Discord',l[5]][i];
      return <div key={key} className="flex gap-2 items-center my-1"><span className="w-16">{title}</span>
      {choose(id,title,v=>change(net,key,key==='game'?{game:v}:{pin:v}))}
      <button className={control} disabled={!id||!onStart} onClick={()=>onStart?.(id)}>{l[6]}</button></div>
    })}
    <div className="flex items-center gap-2 my-2">{l[10]} {choose(p.pin,l[10],pin=>change(net,goal,{pin}))}</div>
    {p.lastPair && !p.favorites.includes(p.lastPair) && <div className="mt-2">
      {({ru:'Последняя выбранная пара',uk:'Остання вибрана пара',en:'Last selected pair'})[language]} · {p.lastPair.split(':').slice(1).map(name).join(' + ')}
      <RatePreset net={net} goal={goal} id={p.lastPair}/>
    </div>}
    {p.favorites.map(id=><div key={id} className="mt-2">{name(id)}<RatePreset net={net} goal={goal} id={id}/></div>)}
    <h4 className="mt-3 text-ink2">{l[7]}</h4>
    <div className="grid grid-cols-12 gap-1 my-2" role="img" aria-label={l[7]}>
    {Array.from({length:24},(_,i)=>{
      const bucket=hour-23+i;
      const rows=data.filter(v=>Math.floor(v.at/3600000)===bucket);
      const score=rows.length?Math.round(rows.reduce((a,b)=>a+b.score,0)/rows.length):null;
      const stamp=new Date(bucket*3600000).getHours()+'h';
      return <div key={i} title={stamp+' · '+(score==null?l[8]:score+'%')} className="text-center text-[10px]">
        <div className="h-7 flex items-end bg-cardin rounded-sm overflow-hidden">
        {score!=null&&<div className={'w-full '+(score>=90?'bg-emerald-500':score>=50?'bg-amber-400':'bg-red-400')} style={{height:Math.max(score,5)+'%'}}/>}</div>{stamp}</div>
    })}</div>
    <div className="max-h-44 overflow-y-auto">{p.history.length?p.history.map(h=><p key={h.at} className="py-2 border-t border-line">
      {new Date(h.at).toLocaleString(language)} · {h.mean} ms<br/>◎ {name(h.stable)} · ⚡ {name(h.fast)}</p>):l[17]}</div>
    </>}
  </details>
 </fieldset>
}
