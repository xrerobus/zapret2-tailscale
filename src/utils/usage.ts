type Pair = [number,number];
export type Usage = {days:Record<string,Pair>; last?:[number,number,number]};
export function day(date:Date){
  return [date.getFullYear(),date.getMonth()+1,date.getDate()].map(n=>String(n).padStart(2,'0')).join('-');
}
export function record(data:Usage,sample:[number,number,number],now:Date){
  const [port,down,up]=sample;
  const last=data.last;
  const same=last && last[0]===port && down>=last[1] && up>=last[2];
  const today=day(now);
  const previous=data.days[today]??[0,0];
  data.days[today]=[previous[0]+down-(same?last[1]:0),previous[1]+up-(same?last[2]:0)];
  data.last=sample;
  for(const key of Object.keys(data.days).sort().slice(0,-35)) delete data.days[key];
}
export function total(data:Usage,count:number,now:Date):Pair{
  const sum:Pair=[0,0];
  for(let i=0;i<count;i++){
    const date=new Date(now);
    date.setDate(now.getDate()-i);
    const row=data.days[day(date)];
    if(row){sum[0]+=row[0];sum[1]+=row[1];}
  }
  return sum;
}
