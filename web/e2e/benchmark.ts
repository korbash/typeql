// Tooling only. Run against a prebuilt interface and an already warm server:
// node web/e2e/benchmark.ts http://127.0.0.1:4310 base.Item
import { chromium } from '@playwright/test';
const base=process.argv[2] || 'http://127.0.0.1:4310';
const model=process.argv[3] || 'base.Item';
const browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH || '/usr/bin/chromium',args:['--no-sandbox']});
const page=await browser.newPage({viewport:{width:1440,height:1000}});
const wait=async(kind:string)=>{
  if(kind==='graph'||kind==='types'){
    await page.getByRole('region',{name:kind==='graph'?'Граф dimensions и метрик':'Граф типов и подтипов',exact:true}).waitFor();
    await page.waitForFunction((name)=>document.querySelector(`[aria-label="${name}"]`)?.getAttribute('aria-busy')==='false',kind==='graph'?'Граф dimensions и метрик':'Граф типов и подтипов');
  }else await page.getByRole('heading',{name:model.split('.').at(-1),exact:true,level:1}).waitFor();
  await page.waitForFunction(()=>document.querySelector('.explorer-content')?.getAttribute('aria-busy')==='false');
};
const started=performance.now();await page.goto(base+'/m/'+encodeURIComponent(model)+'?inspect=1');await wait('description');
const first=performance.now()-started;
const switches:Record<string,number[]>= {graph:[],types:[],description:[]};
for(let i=0;i<3;i++)for(const kind of ['graph','types','description']) {
  const start=performance.now();
  await page.getByRole('tab',{name:kind==='graph'?'Граф связей':kind==='types'?'Типы и подтипы':'Описание',exact:true}).click();
  await wait(kind);switches[kind].push(performance.now()-start);
}
console.log(JSON.stringify({base,model,firstOpenMs:first,tabSwitchMs:switches}));await browser.close();
