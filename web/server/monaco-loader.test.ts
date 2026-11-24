import test from 'node:test';
import assert from 'node:assert/strict';
import {monacoLoader,type LoaderScript} from '../src/app/monaco-loader.ts';

test('a failed editor.main load is forgotten and the next request reloads Monaco',async()=>{
 const monaco={editor:{}} as any;
 const scripts:LoaderScript[]=[];
 const removed:LoaderScript[]=[];
 const configured:unknown[]=[];
 let requests=0,resets=0;
 const amd=Object.assign((modules:string[],loaded:()=>void,failed:(error:Error)=>void)=>{
  assert.deepEqual(modules,['vs/editor/editor.main']);
  // The first editor.main request fails, as an aborted network load does.
  if(++requests===1) failed(new Error('editor.main failed'));else loaded();
 },{config:(options:unknown)=>configured.push(options),reset:()=>resets++});
 const load=monacoLoader({
  createScript(){
   const script:LoaderScript={src:'',onload:null,onerror:null,remove(){removed.push(script);}};
   scripts.push(script);
   return script;
  },
  append(script){queueMicrotask(()=>script.onload?.());},
  amd:()=>amd,
  monaco:()=>monaco,
 });
 await assert.rejects(load(),{message:'editor.main failed'});
 assert.deepEqual(removed,[scripts[0]]);
 assert.equal(resets,1);
 assert.equal(await load(),monaco);
 assert.equal(await load(),monaco);
 assert.deepEqual(scripts.map(script=>script.src),['/monaco/vs/loader.js','/monaco/vs/loader.js']);
 assert.deepEqual(configured,[{paths:{vs:'/monaco/vs'}},{paths:{vs:'/monaco/vs'}}]);
 assert.equal(requests,2);
 assert.equal(removed.length,1);
});

test('a failed loader.js is removed and retried',async()=>{
 const monaco={editor:{}} as any;
 const scripts:LoaderScript[]=[];
 let attempts=0;
 const amd=Object.assign((modules:string[],loaded:()=>void)=>loaded(),{config(){},reset(){}});
 const load=monacoLoader({
  createScript(){
   const script:LoaderScript={src:'',onload:null,onerror:null,remove(){}};
   scripts.push(script);
   return script;
  },
  append(script){queueMicrotask(()=>++attempts===1?script.onerror?.():script.onload?.());},
  amd:()=>amd,
  monaco:()=>monaco,
 });
 await assert.rejects(load(),{message:'Не удалось загрузить редактор'});
 assert.equal(await load(),monaco);
 assert.equal(scripts.length,2);
});
