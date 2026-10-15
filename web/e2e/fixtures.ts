import { objectAddress } from '../shared/address.ts';
import {test as base,expect,type Page,type Route,type Request} from '@playwright/test';
import {native,relationshipData,namespaceVisibility,namespaceTree} from '../server/testing/explorer.ts';
// Keep UI fixtures at the HTTP boundary when moving computation out of JS.
// Existing declaration/inspection fixtures feed the actual Rust view builder.
async function install(page:Page){
 const route=page.route.bind(page);const definitions:{matcher:any;handler:any}[]=[];
 const sessions=new Map<string,any>();
 const matches=(matcher:any,url:string)=>{if(typeof matcher==='function')return matcher(new URL(url));if(matcher instanceof RegExp)return matcher.test(url);if(typeof matcher==='string'){const pattern=matcher.replace(/[.+^${}()|[\]\\]/g,'\\$&').replace(/\*\*/g,'\u0000').replace(/\*/g,'[^/]*').replace(/\u0000/g,'.*').replace(/\?/g,'\\?');return new RegExp('^'+pattern+'$').test(url)}return false;};
 const find=(url:string)=>[...definitions].reverse().find(d=>matches(d.matcher,url));
 const capture=async(url:string,actual:Route)=>{
   const definition=find(url);
   if(!definition){const response=await page.request.get(url);return {status:response.status(),json:await response.json()};}
   let result:any;
   const request=new Proxy(actual.request(),{get(target,key){if(key==='url')return ()=>url;if(key==='method')return ()=>'GET';const value=(target as any)[key];return typeof value==='function'?value.bind(target):value;}});
   const proxy=new Proxy(actual,{get(target,key){if(key==='request')return ()=>request;if(key==='fulfill')return async(value:any)=>{result={status:value.status || 200,json:value.json ?? JSON.parse(value.body)};};if(key==='fetch')return (options:any={})=>page.request.get(options.url || url,options);if(key==='continue')return async()=>{const r=await page.request.get(url);result={status:r.status(),json:await r.json()};};const value=(target as any)[key];return typeof value==='function'?value.bind(target):value;}});
   await definition.handler(proxy,request);return result;
 };
 const active=()=>definitions.some(d=>typeof d.matcher==='string'&&(/\/api\/graph$/.test(d.matcher)||/\/api\/inspect\?/.test(d.matcher)||/\/api\/fixtures\/doc\/(?:[a-f0-9]{64}|\*)$/.test(d.matcher)));
 const project=async(r:Route)=>{const url=new URL('/api/graph',r.request().url()).href;return capture(url,r);};
 const document=async(selector:any,r:Route)=>{
   if(selector.locator){
     const id=selector.locator.uri.split('/').at(-1)?.replace(/\.lua$/,'');
     const url=new URL('/api/fixtures/doc/'+id,r.request().url()).href;
     const result=await capture(url,r);if(result.status!==200)return result;
     if(!result.json.inspection)return {status:404,json:{error:'Описание не найдено'}};
     return {status:200,json:native('select',{document:result.json.inspection,reference:selector.reference,member:selector.member,dimension:selector.dimension,component:selector.component})};
   }
   const url=new URL('/api/inspect',r.request().url());url.searchParams.set('path',selector.path);
   if(selector.dimension)url.searchParams.set('dimension',selector.dimension);if(selector.component)url.searchParams.set('component',selector.component);
   return capture(url.href,r);
 };
 await route('**/api/explorer/resource?*',async r=>{if(!active())return r.continue();const result=await project(r);return r.fulfill(result.status!==200?result:{json:{version:'fixture',namespaces:result.json.namespaces || []}});});
 await route('**/api/explorer/open',async r=>{if(!active())return r.continue();const input=r.request().postDataJSON(),result=await document(input.selector,r);if(result.status!==200)return r.fulfill(result);const graph=await project(r);if(graph.status!==200)return r.fulfill(graph);const data={document:result.json,graph:graph.json,documentUrl:input.documentUrl,objectUrl:input.selector.locator?objectAddress({...input.selector,provider:undefined,reference:undefined,member:undefined,dimension:undefined,component:undefined}):'',reference:input.selector.dimension||input.selector.component?undefined:input.selector.reference};const root=relationshipData(data.document,data.objectUrl,data.graph,data.reference,data.documentUrl).root;const session=JSON.stringify(input.selector);sessions.set(session,data);return r.fulfill({json:{session,root,version:'fixture',document:data.document,resource:{version:'fixture',namespaces:graph.json.namespaces || []},view:input.options?native('fixture_view',{...data,options:input.options,compact:true}):undefined}});});
 await route('**/api/explorer/view',async r=>{if(!active())return r.continue();const input=r.request().postDataJSON(),data=sessions.get(input.session);return r.fulfill({json:data?native('fixture_view',{...data,options:input.options,knownScope:input.knownScope,compact:true}):{reset:true}});});
 await route('**/api/explorer/navigation',async r=>{if(!active())return r.continue();const result=await project(r);if(result.status!==200)return r.fulfill(result);const namespaces=result.json.namespaces || [],order=r.request().postDataJSON().order;const visibility=namespaceVisibility(namespaces,order);return r.fulfill({json:{counts:Object.fromEntries(visibility.counts),trees:Object.fromEntries(namespaces.map((ns:any)=>[ns.name,namespaceTree(ns,'',visibility.visible)]))}});});
 // Original fixtures still answer their public inspection/file endpoints.
 page.route=async(matcher:any,handler:any,options?:any)=>{definitions.push({matcher,handler});return route(matcher,handler,options);};
}
export const test=base.extend({page:async({page},use)=>{await install(page);try{await use(page);}finally{await page.unrouteAll({behavior:'ignoreErrors'});}}});
export {expect};
export type {Page,Route,Request};
export type {Locator} from '@playwright/test';

export function expressionUrl(id:string):string { return '/e/'+Buffer.from(JSON.stringify({uri:'file:///fixtures/'+id+'.lua',position:{line:0,character:0},anchor:'0000000000000000'})).toString('hex'); }
