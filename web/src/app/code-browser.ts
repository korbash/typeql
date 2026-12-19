import { Injectable, inject, signal } from '@angular/core';
import { Api } from './api';
import { monacoLoader } from './monaco-loader';

export interface SourceFile { path: string; source: string; sourceHash: string }
export interface CodeLocation { path: string; line: number; focusLine: number; code: string }
export type Position = {line:number; character:number};
export type Range = {start:Position; end:Position};
interface Location {uri:string; range:Range}
interface Completion {
  label:string; kind:number; insertText?:string; insertTextFormat?:number;
  textEdit?:{newText:string;range:Range}; documentation?:string|{value:string};
}
export interface EditorResults {
  hover: {contents:{value:string}; range?:Range};
  definition: Location | Location[];
  completion: {items:Completion[];isIncomplete?:boolean};
}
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
  onNavigate?: (url:string) => void;
  private listGeneration=0;
  async refreshFiles() {
    const generation=++this.listGeneration;
    this.filesLoading.set(true);
    try {
      const files=await this.api.request<string[]>('/code/files');
      if(generation===this.listGeneration)this.files.set(files);
    } catch(error) {
      if(generation===this.listGeneration)this.error.set((error as Error).message);
    } finally { if(generation===this.listGeneration)this.filesLoading.set(false); }
  }
  open(path?:string,line=1,column=1,record=true) {
    this.loading.set(!!path);this.visible.set(true);this.error.set('');
    this.selected.set(path ? {path,line,column} : null);
    if(record) this.onOpen?.(this.selected());
    void this.refreshFiles();
  }
  file(path:string) {return this.api.request<SourceFile>('/code/file?'+new URLSearchParams({path}));}
  request<K extends keyof EditorResults>(operation:K,path:string,position:Position,options:{snippet:CodeLocation}|{sourceHash:string},signal?:AbortSignal) {
    return this.api.request<EditorResults[K] | null>('/code/lsp',{operation,path,position,...options},signal);
  }
  jump(uri:string,line=1,column=1) {
    const url=new URL(uri,location.origin);
    if(url.protocol==='file:') this.open(decodeURIComponent(url.pathname),Number(url.hash.match(/^#L(\d+)/)?.[1])||line,column);
    else if(url.pathname==='/code') this.open(url.searchParams.get('path')||'',Number(url.searchParams.get('line'))||line,column);
    else if(url.origin===location.origin || ['localhost','127.0.0.1'].includes(url.hostname)) this.onNavigate?.(url.pathname+url.search);
  }
}

export const loadMonaco=monacoLoader({
  createScript:()=>document.createElement('script'),
  append:script=>document.head.appendChild(script as HTMLScriptElement),
  amd:()=>(window as any).require,
  monaco:()=>(window as any).monaco,
});
