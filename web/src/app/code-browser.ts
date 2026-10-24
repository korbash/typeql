import { selectorFromUrl } from '../../shared/address';
import { Injectable, inject, signal } from '@angular/core';
import { Api } from './api';
import type * as Monaco from 'monaco-editor';

export interface SourceFile { path: string; source: string; saved: boolean }
export interface CodeLocation { path: string; line: number; focusLine: number; code: string }
@Injectable({providedIn:'root'})
export class CodeBrowser {
  private api=inject(Api);
  private readonly clientId=crypto.randomUUID();
  visible=signal(false);
  loading=signal(false);
  filesLoading=signal(false);
  selected=signal<{path:string;line:number;column:number;context?:string}|null>(null);
  files=signal<string[]>([]);
  error=signal('');
  drafts=new Map<string,string>();
  onOpen?: (file: {path:string;line:number;column:number;context?:string}|null) => void;
  onClose?: () => void;
  open(path?:string,line=1,context?:string,column=1,record=true) {
    this.loading.set(!!path);this.visible.set(true);this.error.set('');
    this.selected.set(path ? {path,line,column,context} : null);
    if(record) this.onOpen?.(this.selected());
    if(!this.files().length && !this.filesLoading()) {
      this.filesLoading.set(true);
      this.api.request<string[]>('/code/files').then(files=>this.files.set(files)).catch(e=>this.error.set(e.message)).finally(()=>this.filesLoading.set(false));
    }
  }
  file(path:string,context?:string) {return this.api.request<SourceFile>('/code/file?'+new URLSearchParams({path,...(context?{context}:{})}));}
  request(operation:string,path:string,position:{line:number;character:number},options:{source?:string;context?:string;snippet?:CodeLocation}={},signal?:AbortSignal) {
    const prefix=(options.context||'disk')+':';
    const buffers=options.source===undefined?undefined:Object.fromEntries([...this.drafts].filter(([key])=>key.startsWith(prefix)).map(([key,text])=>[key.slice(prefix.length),text]));
    return this.api.request<any>('/code/lsp',{operation,path,position,...options,clientId:this.clientId,locator:options.context?selectorFromUrl('/e/'+options.context).locator:undefined,buffers},signal);
  }
  jump(uri:string,line=1,column=1,context?:string) {
    const url=new URL(uri,location.origin);
    if(url.protocol==='file:') this.open(decodeURIComponent(url.pathname),Number(url.hash.match(/^#L(\d+)/)?.[1])||line,context,column);
    else if(url.pathname==='/code') this.open(url.searchParams.get('path')||'',Number(url.searchParams.get('line'))||line,url.searchParams.get('context')||context,column);
    else if(url.origin===location.origin || ['localhost','127.0.0.1'].includes(url.hostname)) location.assign(url.pathname+url.search);
  }
  context(url:string) {const selector=selectorFromUrl(url);const locator=selector.locator || (selector.provider?{provider:selector.provider}:undefined);return locator?[...new TextEncoder().encode(JSON.stringify(locator))].map(b=>b.toString(16).padStart(2,'0')).join(''):undefined;}
}

let loaded:Promise<typeof Monaco>|undefined;
export function loadMonaco():Promise<typeof Monaco> {
  if(loaded) return loaded;
  loaded=new Promise((resolve,reject)=>{
    const script=document.createElement('script');script.src='/monaco/vs/loader.js';
    script.onload=()=>{
      const amd=(window as any).require;
      amd.config({paths:{vs:'/monaco/vs'}});
      amd(['vs/editor/editor.main'],()=>resolve((window as any).monaco),reject);
    };
    script.onerror=()=>{loaded=undefined;reject(new Error('Не удалось загрузить редактор'));};
    document.head.appendChild(script);
  });
  return loaded;
}
