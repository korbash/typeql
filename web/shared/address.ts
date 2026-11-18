import type { Locator, SavedAddress, Selector } from './wire.generated.ts';
export type { Locator, SavedAddress, Selector } from './wire.generated.ts';
function savedAddress(value:unknown):SavedAddress {
  const v=value as SavedAddress;
  if(!v || typeof v!=='object' || Object.keys(v).some(key=>!['cell','name','namespace','domain'].includes(key)) || typeof v.cell!=='string' || !/^[a-f0-9]{64}$/.test(v.cell) || [v.namespace,v.name].some(s=>typeof s!=='string' || !s || new TextEncoder().encode(s).length>2048 || /[\u0000-\u001f\u007f-\u009f]/.test(s)) || v.namespace.startsWith('@') || v.domain!==undefined && (typeof v.domain!=='string' || !v.domain || new TextEncoder().encode(v.domain).length>4096 || /[\u0000-\u001f\u007f-\u009f]/.test(v.domain)))throw new Error('Некорректная ссылка на сохранённое имя');
  const saved:SavedAddress={cell:v.cell,namespace:v.namespace,name:v.name};
  if(v.domain!==undefined)saved.domain=v.domain;
  if(new TextEncoder().encode(JSON.stringify(saved)).length>6000)throw new Error('Некорректная ссылка на сохранённое имя');
  return saved;
}
export function selectorFromUrl(url:string):Selector {
  const address=new URL(url,'http://localhost'),params=address.searchParams;
  let saved:SavedAddress|undefined;
  if(address.pathname.startsWith('/e/')) throw new Error('Ссылки на выражения из редактора временно недоступны.');
  if(address.pathname.startsWith('/c/')) {
    const hex=address.pathname.slice(3);
    if(hex.length>12000 || !/^(?:[a-f0-9]{2})+$/.test(hex))throw new Error('Некорректная ссылка на сохранённое имя');
    saved=savedAddress(JSON.parse(new TextDecoder().decode(Uint8Array.from(hex.match(/../g)!,byte=>parseInt(byte,16)))));
  }
  return {arguments:params.has('arguments')?JSON.parse(params.get('arguments')!):undefined,generation:params.get('generation')||undefined,path:address.pathname.startsWith('/m/')?decodeURIComponent(address.pathname.slice(3)):undefined,saved,
    reference:params.get('ref')||undefined,member:params.get('metric')||undefined,dimension:params.get('dimension')||undefined,component:params.get('component')||undefined};
}
export function objectAddress(selector:Selector):string {
  if(selector.saved && Object.entries(selector).some(([key,value])=>!['saved','generation'].includes(key) && value!==undefined))throw new Error('Неоднозначная ссылка');
  if(selector.locator)throw new Error('Ссылки на выражения из редактора временно недоступны.');
  if(!selector.saved && !selector.path)throw new Error('Выберите сохранённое имя');
  let base=selector.saved ? '/c/'+[...new TextEncoder().encode(JSON.stringify(savedAddress(selector.saved)))].map(b=>b.toString(16).padStart(2,'0')).join('') : '/m/'+encodeURIComponent(selector.path!);
  const params=new URLSearchParams();if(selector.arguments!==undefined)params.set('arguments',JSON.stringify(selector.arguments));for(const [key,name] of [['reference','ref'],['member','metric'],['dimension','dimension'],['component','component']] as const)if(selector[key])params.set(name,selector[key]!);
  if(selector.generation && (selector.reference || selector.dimension || selector.component))params.set('generation',selector.generation);
  return base+(params.size?'?'+params:'');
}
let activeGeneration:string|undefined;
export function setActiveGeneration(value?:string){activeGeneration=value;}
export function navigationAddress(path:string|undefined,base:string,params:Record<string,string|null|undefined>):string {
  const current=new URL(typeof location==='undefined'?'http://localhost/':location.href);
  const address=new URL(path?'/m/'+encodeURIComponent(path):base,current);
  for(const [key,value] of Object.entries(params))if(value!=null && value!=='')address.searchParams.set(key,value);
  if(!path && (params.ref || params.component || params.dimension) && (activeGeneration || current.searchParams.get('generation')))address.searchParams.set('generation',activeGeneration || current.searchParams.get('generation')!);
  return address.pathname+address.search;
}
