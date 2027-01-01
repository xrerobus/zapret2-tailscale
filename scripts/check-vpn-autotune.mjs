// Pure offline checks for VPN auto-selection; no network, drivers, VPN or subprocesses.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";
const exports={};
vm.runInNewContext(ts.transpileModule(readFileSync("src/utils/vpnAutoTune.ts","utf8"), {
  compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.CommonJS}
}).outputText,{exports,URL});
const {vpnAutoDefaults:defaults, normalizeVpnAuto, vpnAutoTargets, vpnWorkPool, tuneVpn, canAutoConnect}=exports;
const candidate=id=>({id,revision:"revision-"+id,name:"server-"+id});
const sample=ms=>({ms});
const pause=ms=>new Promise(resolve=>setTimeout(resolve,ms));
const targets={target:"https://first.invalid/",secondary:"https://second.invalid/"};
const rows=(...ids)=>ids.map(candidate);
const plain=value=>JSON.parse(JSON.stringify(value));

{
  const normalized=normalizeVpnAuto({scope:"invalid",samples:2,finalists:9000,rank:"bogus",reliability:"bogus",target:"http://unsafe.invalid/",secondary:"https://user:pass@bad.invalid/"});
  assert.deepEqual(plain(normalized),plain(defaults));
  assert.equal(normalizeVpnAuto({autoConnect:"true"}).autoConnect,false);
  assert.equal(normalizeVpnAuto({autoConnect:true}).autoConnect,true);
  assert.deepEqual(plain(vpnAutoTargets({...defaults,target:"https://example.invalid",secondary:"https://example.invalid/"})),["https://example.invalid/"]);
  for(const raw of ["", "http://example.invalid/", "https://u:p@example.invalid/", "https://example.invalid/#hash"]) {
    assert.throws(()=>vpnAutoTargets({...defaults,target:raw}),/HTTPS URL/);
  }
  console.log("PASS VPN HTTPS targets, deduplication and persisted option validation");
}
{
  const attempts=new Map();
  const result=await tuneVpn({candidates:rows(1,2,3),options:{...defaults,...targets,samples:3,finalists:3},concurrency:3,alive:()=>true,
    async measure(c,url){
      const key=c.id+url;
      const n=(attempts.get(key)||0)+1;attempts.set(key,n);
      if(c.id===1)return n>1&&url.includes("second")&&n!==2?sample(null):sample(1);
      if(c.id===2)return sample(48);
      return sample(null);
    }
  });
  assert.equal(result.winner.candidate.id,2,"a quick single answer cannot outrank reliable multi-target replies");
  assert.equal(result.results.find(r=>r.candidate.id===1).eligible,false);
  assert.equal(result.winner.replies,6);
  const live={active:null,profiles:[{}, {revision:"revision-1"},{revision:"revision-2"}]};
  assert.equal(canAutoConnect(defaults,result.winner,live,true,true),false);
  assert.equal(canAutoConnect({...defaults,autoConnect:true},result.winner,live,true,true),true);
  assert.equal(canAutoConnect({...defaults,autoConnect:true},result.winner,live,true,false),false);
  assert.equal(canAutoConnect({...defaults,autoConnect:true},result.winner,live,false,true),false);
  assert.equal(canAutoConnect({...defaults,autoConnect:true},result.winner,{...live,active:0},true,true),false);
  assert.equal(canAutoConnect({...defaults,autoConnect:true},result.winner,{...live,profiles:[{}, {}, {revision:"edited"}]},true,true),false);
  assert.equal(canAutoConnect({...defaults,autoConnect:true},null,live,true,true),false);
  assert.equal(result.winner.attempts,6);
  assert.equal(attempts.get("2https://first.invalid/"),4,"screen sample is not reused");
  assert.equal(attempts.get("3https://first.invalid/"),1,"fully blocked server isn't a finalist");
  console.log("PASS fresh multi-target finals, incomplete fast server rejection and no zero for failures");
}
{
  const opts={...defaults,target:"https://single.invalid/",samples:3};
  async function pick(rank,reliability="majority"){
    const times=new Map();
    return tuneVpn({candidates:rows(1,2),options:{...opts,rank,reliability},concurrency:2,alive:()=>true,
      async measure(c){
        const n=times.get(c.id)||0;times.set(c.id,n+1);
        return sample((c.id===1?[10,10,20,100]:[11,45,46,47])[n]??null);
      }
    });
  }
  assert.equal((await pick("fast")).winner.candidate.id,1);
  assert.equal((await pick("stable")).winner.candidate.id,2);
  const hits=new Map();
  const strict=await tuneVpn({candidates:rows(1),options:{...opts,reliability:"all"},concurrency:1,alive:()=>true,
    async measure(c){const n=hits.get(c.id)||0;hits.set(c.id,n+1);return sample(n===3?null:10);}});
  assert.equal(strict.winner,null);
  assert.equal(strict.results[0].replies,2);
  assert.equal(strict.results[0].median,10);
  console.log("PASS ranking preferences and strict all-sample reliability");
}
{
  let active=0,peak=0,calls=0;
  let alive=true;
  const report=[];
  const result=await tuneVpn({candidates:rows(1,2,3,4,5,6),options:{...defaults,...targets},concurrency:2,alive:()=>alive,
    async measure(){calls++;active++;peak=Math.max(peak,active);if(calls===2)alive=false;await pause(5);active--;return sample(1);},
    report:r=>report.push(r)
  });
  assert.equal(peak,2);assert.equal(calls,2);assert.equal(active,0);
  assert.equal(result.cancelled,true);assert.equal(result.winner,null);assert.equal(report.length,0);
  let work=0;
  await assert.rejects(vpnWorkPool([1,2,3,4],2,()=>true,async i=>{
    work++;try{await pause(i===1?2:10);if(i===1)throw Error("probe error");}finally{work--;}
  }),/probe error/);
  assert.equal(work,0,"pool rejects only after in-flight tasks are drained");
  console.log("PASS bounded concurrency, cancellation and pending work cleanup");
}
{
  let calls=0;
  const result=await tuneVpn({candidates:rows(0,0),options:{...defaults,finalists:1},concurrency:99,alive:()=>true,
    async measure(){calls++;return sample(calls===1?0:calls===2?NaN:calls===3?-1:0);}
  });
  assert.equal(result.winner,null);
  assert.equal(result.results[0].median,0,"zero ms is a valid sub-millisecond response");
  assert.equal(result.results[0].replies,1);
  assert.equal(calls,4,"duplicate profile slot is screened only once");
  console.log("PASS duplicate profile and invalid metrics");
}
