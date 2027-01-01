import {readFileSync} from "node:fs";
import vm from "node:vm";
import assert from "node:assert/strict";
const html=readFileSync("src-tauri/src/media_check.html","utf8");
const source=html.split("<script>")[1].split("</script>")[0];
function fixture(goal){
  const nodes=new Map();
  function el(id){
    if(!nodes.has(id)) nodes.set(id,{value:id==="video"?"auto":"",replaceChildren(){}});
    return nodes.get(id);
  }
  let now=1000,state=1,time=0,seek,submit,tick;
  const root={location:{origin:"http://localhost",pathname:"/check"},performance:{now:()=>now},
    document:{getElementById:el,createElement:()=>({}),querySelector:el,head:{append(){}}},
    setInterval(fn){tick=fn},clearInterval(){},setTimeout(){},clearTimeout(){},
    fetch:async(_,init)=>{submit=JSON.parse(init.headers["X-Measurement"]);return {ok:true}}};
  root.window=root;
  vm.runInNewContext(source.replace("__GOAL__",goal),root);
  const api={pauseVideo(){},playVideo(){},mute(){},getPlayerState:()=>state,getCurrentTime:()=>time,seekTo:t=>{seek=t}};
  let events,attempts=0;
  root.YT={Player:function(_,opts){attempts++;events=opts.events;return api}};
  if(goal!=="discord"){root.onYouTubeIframeAPIReady();events.onReady({target:api})}
  return {el,run(n,s=1){state=s;for(let i=0;i<n;i++){now+=250;if(state===1)time+=.25;tick()}},
    get result(){return submit},get seek(){return seek},jump(t){time=t},
    get attempts(){return attempts},ready(){events.onReady({target:api})}};
}
const yt=fixture("youtube");
yt.run(8);yt.run(5,3);yt.run(16);
assert.equal(yt.seek,60);
yt.run(30);
assert.equal(yt.result,undefined,"continuous playback without seeking must not pass");
yt.jump(60);yt.run(22);
assert.equal(yt.result.video,"played");
assert.equal(yt.result.stalls,1);
// Playback resumed beyond the seek target is not proof of a seek.
const resumed=fixture("youtube");
resumed.jump(58);resumed.run(22);assert.equal(resumed.seek,60);
resumed.run(45);assert.equal(resumed.result,undefined,"monotonic resumed playback must not count as a seek");
resumed.jump(60);resumed.run(22);assert.equal(resumed.result.video,"played");
const invalid=fixture("youtube");
invalid.jump(NaN);invalid.run(30);assert.equal(invalid.result,undefined,"non-finite player time cannot pass");
const retry=fixture("youtube");
retry.run(54,3);
assert.equal(retry.attempts,2);
retry.ready();retry.run(23);retry.jump(60);retry.run(22);
assert.equal(retry.result.video,"played");
assert.equal(retry.result.stalls,1);
const stuck=fixture("youtube");
stuck.run(55,3);stuck.ready();stuck.run(130,3);
assert.equal(stuck.attempts,2);
assert.equal(stuck.result.video,"failed");
const dc=fixture("discord");
dc.el("voice").value="both";
dc.el("ping").value="31";dc.el("ping").valueAsNumber=31;
dc.el("form").onsubmit({preventDefault(){}});
assert.equal(dc.result.ping,31);
assert.equal(dc.result.loss,null);
assert.equal(dc.result.video,"off");
console.log("PASS playback advancement, buffering, seek, Discord RTT, unknown loss");
