export interface Locator { uri:string; position:{line:number;character:number}; anchor:string; provider?:string|null }
export interface Selector { arguments?:Record<string,unknown>; generation?:string; provider?:string; path?:string; locator?:Locator; reference?:string; member?:string; dimension?:string; component?:string }
export function selectorFromUrl(url:string):Selector {
  const address=new URL(url,'http://localhost'),params=address.searchParams;
  let locator:Locator|undefined;
  if(address.pathname.startsWith('/e/')) {
    const hex=address.pathname.slice(3);
    if(hex.length>12000 || !/^(?:[a-f0-9]{2})+$/.test(hex))throw new Error('Некорректная ссылка на выражение');
    locator=JSON.parse(new TextDecoder().decode(Uint8Array.from(hex.match(/../g)!,byte=>parseInt(byte,16))));
  }
  return {arguments:params.has('arguments')?JSON.parse(params.get('arguments')!):undefined,generation:params.get('generation')||undefined,provider:params.get('editor')||undefined,path:address.pathname.startsWith('/m/')?decodeURIComponent(address.pathname.slice(3)):undefined,locator,
    reference:params.get('ref')||undefined,member:params.get('metric')||undefined,dimension:params.get('dimension')||undefined,component:params.get('component')||undefined};
}
export function objectAddress(selector:Selector):string {
  let base=selector.path ? '/m/'+encodeURIComponent(selector.path) : '/e/'+[...new TextEncoder().encode(JSON.stringify(selector.locator))].map(b=>b.toString(16).padStart(2,'0')).join('');
  const params=new URLSearchParams();if(selector.provider)params.set('editor',selector.provider);if(selector.arguments!==undefined)params.set('arguments',JSON.stringify(selector.arguments));for(const [key,name] of [['reference','ref'],['member','metric'],['dimension','dimension'],['component','component']] as const)if(selector[key])params.set(name,selector[key]!);
  if(selector.generation && (selector.reference || selector.dimension || selector.component))params.set('generation',selector.generation);
  return base+(params.size?'?'+params:'');
}
let activeGeneration:string|undefined;
export function setActiveGeneration(value?:string){activeGeneration=value;}
export function navigationAddress(path:string|undefined,base:string,params:Record<string,string|null|undefined>):string {
  const current=new URL(typeof location==='undefined'?'http://localhost/':location.href);
  const address=new URL(path?'/m/'+encodeURIComponent(path):base,current);
  const selector=selectorFromUrl(current.href),provider=selector.provider || selector.locator?.provider;
  if(provider)address.searchParams.set('editor',provider);
  for(const [key,value] of Object.entries(params))if(value!=null && value!=='')address.searchParams.set(key,value);
  if(!path && (params.ref || params.component || params.dimension) && (activeGeneration || current.searchParams.get('generation')))address.searchParams.set('generation',activeGeneration || current.searchParams.get('generation')!);
  return address.pathname+address.search;
}
