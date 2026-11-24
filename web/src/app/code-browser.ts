import { Injectable, inject, signal } from '@angular/core';
import { Api } from './api';
import { monacoLoader } from './monaco-loader';

export interface SourceFile { path: string; source: string }
export interface CodeLocation { path: string; line: number; focusLine: number; code: string }
@Injectable({providedIn:'root'})
export class CodeBrowser {
  private api=inject(Api);
  visible=signal(false);
  loading=signal(false);
  filesLoading=signal(false);
  selected=signal<{path:string;line:number;column:number}|null>(null);
  files=signal<string[]>([]);
  error=signal('');
  onOpen?: (file: {path:string;line:number;column:number}|null) => void;
  onClose?: () => void;
  open(path?:string,line=1,column=1,record=true) {
    this.loading.set(!!path);this.visible.set(true);this.error.set('');
    this.selected.set(path ? {path,line,column} : null);
    if(record) this.onOpen?.(this.selected());
    if(!this.files().length && !this.filesLoading()) {
      this.filesLoading.set(true);
      this.api.request<string[]>('/code/files').then(files=>this.files.set(files)).catch(e=>this.error.set(e.message)).finally(()=>this.filesLoading.set(false));
    }
  }
  file(path:string) {return this.api.request<SourceFile>('/code/file?'+new URLSearchParams({path}));}
  request(operation:string,path:string,position:{line:number;character:number},options:{snippet?:CodeLocation}={},signal?:AbortSignal) {
    return this.api.request<any>('/code/lsp',{operation,path,position,...options},signal);
  }
  jump(uri:string,line=1,column=1) {
    const url=new URL(uri,location.origin);
    if(url.protocol==='file:') this.open(decodeURIComponent(url.pathname),Number(url.hash.match(/^#L(\d+)/)?.[1])||line,column);
    else if(url.pathname==='/code') this.open(url.searchParams.get('path')||'',Number(url.searchParams.get('line'))||line,column);
    else if(url.origin===location.origin || ['localhost','127.0.0.1'].includes(url.hostname)) location.assign(url.pathname+url.search);
  }
}

export const loadMonaco=monacoLoader({
  createScript:()=>document.createElement('script'),
  append:script=>document.head.appendChild(script as HTMLScriptElement),
  amd:()=>(window as any).require,
  monaco:()=>(window as any).monaco,
});
