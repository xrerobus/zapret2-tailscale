import React from 'react';
import {createPortal} from 'react-dom';
import { CalendarDays, Flower2, Leaf, Snowflake, Sun, Ban } from 'lucide-react';
import { useI18n } from '../i18n';
import { modes, readSeason, seasonFor, type Mode } from '../utils/seasons';
import './seasons.css';

const icons = {auto:CalendarDays,winter:Snowflake,spring:Flower2,summer:Sun,autumn:Leaf,off:Ban};
const labels = {
  ru:['Сезонное оформление','Авто','Зима','Весна','Лето','Осень','Выкл.','По календарю компьютера','Анимация'],
  uk:['Сезонне оформлення','Авто','Зима','Весна','Літо','Осінь','Вимк.','За календарем комп’ютера','Анімація'],
  en:['Seasonal effects','Auto','Winter','Spring','Summer','Autumn','Off','By local calendar','Animation'],
};
const key = 'zapret.season';
const current = () => seasonFor(new Date().getMonth());
function get(key: string) {
  try { return localStorage.getItem(key); } catch { return null; }
}
function usePreferences() {
  const [mode, change] = React.useState(() => readSeason(get(key)));
  const [motion, animate] = React.useState(() => get(key+'.motion') !== 'off');
  const [calendar, refresh] = React.useState(current);
  const [failed, fail] = React.useState(false);
  React.useEffect(() => {
    if (mode !== 'auto') return;
    const update = () => refresh(current());
    update();
    const timer = window.setInterval(update, 60000);
    window.addEventListener('focus',update);
    document.addEventListener('visibilitychange',update);
    return () => {
      clearInterval(timer);
      window.removeEventListener('focus',update);
      document.removeEventListener('visibilitychange',update);
    };
  },[mode]);
  function save(next: Mode, moving: boolean) {
    change(next);
    animate(moving);
    try {
      localStorage.setItem(key,next);
      localStorage.setItem(key+'.motion',moving?'on':'off');
      fail(false);
    } catch { fail(true); }
  }
  return {mode, active:mode === 'auto' ? calendar : mode, motion, save, failed};
}
const Context = React.createContext<(ReturnType<typeof usePreferences> & {amount:number;setAmount:(v:number)=>void;compact:boolean;setCompact:(v:boolean)=>void}) | null>(null);
export function SeasonProvider({children}: React.PropsWithChildren) {
  const value = usePreferences();
  const [amount,setAmount]=React.useState(()=>Math.max(0,Math.min(100,Number(get(key+'.strength')??75))));
  const [compact,setCompact]=React.useState(()=>get(key+'.compact')==='yes');
  React.useEffect(()=>{
    document.documentElement.style.setProperty('--season-factor',String(amount/75));
    document.documentElement.classList.toggle('density-compact',compact);
    try{localStorage.setItem(key+'.strength',String(amount));localStorage.setItem(key+'.compact',compact?'yes':'no')}catch{/* optional */}
  },[amount,compact]);
  const [dialog,setDialog]=React.useState<HTMLDialogElement|null>(null);
  React.useEffect(()=>{
    const update=()=>setDialog(document.querySelector<HTMLDialogElement>('dialog[open]'));
    const observer=new MutationObserver(update);
    observer.observe(document.body,{subtree:true,attributes:true,attributeFilter:['open']});
    update();
    return ()=>observer.disconnect();
  },[]);
  return <Context.Provider value={{...value,amount,setAmount,compact,setCompact}}>
    {children}
    {createPortal(<SeasonalArt/>,document.body)}
    {dialog&&createPortal(<SeasonalArt/>,dialog)}
  </Context.Provider>;
}
export function SeasonPicker() {
  const {language,t} = useI18n();
  const l = labels[language];
  const {mode,active,motion,save,failed,amount,setAmount,compact,setCompact} = React.useContext(Context)!;
  return <section className="season-picker mt-5 border-t border-line pt-4">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h3 className="text-sm font-semibold text-ink">{l[0]}</h3>
      <label className="flex gap-2 items-center text-xs text-ink3">
        <input type="checkbox" className="accent-accent" disabled={mode==='off'} checked={motion && mode!=='off'}
          onChange={event => save(mode,event.target.checked)}/>{l[8]}
      </label>
    </div>
    <div className="season-grid" role="group" aria-label={l[0]}>
      {modes.map((item,i) => {
        const Icon = icons[item];
        return <button type="button" key={item} data-season={item} aria-pressed={mode===item}
          onClick={() => save(item,motion)}><Icon size={17} aria-hidden="true"/>{l[i+1]}</button>;
      })}
    </div>
    <div className="mt-3 flex flex-wrap gap-4 text-xs text-ink2">
      <label className="flex items-center gap-2">{{ru:'Интенсивность',uk:'Інтенсивність',en:'Intensity'}[language]}
        <input type="range" min="0" max="100" step="5" value={amount} onChange={e=>setAmount(Number(e.target.value))} disabled={mode==='off'}/>{amount}%
      </label>
      <label><input type="checkbox" checked={compact} onChange={e=>setCompact(e.target.checked)}/> {{ru:'Компактный интерфейс',uk:'Компактний інтерфейс',en:'Compact layout'}[language]}</label>
    </div>
    <p role="status" className="mt-2 text-xs text-ink3">
      {mode==='auto' ? l[7]+' · ' : ''}{l[modes.indexOf(active)+1]}
      {failed && ' · '+t.expert.storageError}
    </p>
  </section>;
}

export function SeasonalArt({hero=false}:{hero?:boolean}) {
  const prefs = React.useContext(Context);
  if (!prefs || !prefs.amount || prefs.active==='off') return null;
  const {active,motion} = prefs;
  const Icon = icons[active];
  return <div aria-hidden="true" data-season={active} data-moving={motion}
    className={hero?'season-art season-landscape':'season-art season-backdrop'}>
    {Array.from({length:hero?25:52},(_,i) =>
      <i key={i} style={{left:(i*37+7)%97+'%',top:(i*23+4)%87+'%',
        opacity:0.35+(i%5)*0.13,animationDelay:-i*1.7+'s',animationDuration:9+i%7+'s'}}>
        {active==='winter' && i%4===0 ? <Icon size={12}/> :
          active==='autumn' ? <Leaf size={9+i%6} fill="currentColor" style={{transform:'rotate('+i*43+'deg)'}}/> :
          <b style={{transform:'rotate('+i*37+'deg)'}}/>}
      </i>)}
  </div>;
}
