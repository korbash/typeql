import { Component, computed, input, inject, signal, OnChanges, OnDestroy } from '@angular/core';
import { marked } from 'marked';
import { CodeBrowser, type CodeLocation } from './code-browser';

// Render text tokens, never HTML from source code. This also handles Lua long
// strings/comments and escaped quotes without highlighting their contents.
function tokens(code: string) {
  const pattern = /--\[(=*)\[[\s\S]*?\]\1\]|--[^\n]*|\[(=*)\[[\s\S]*?\]\2\]|"(?:\\[\s\S]|[^"\\])*"|'(?:\\[\s\S]|[^'\\])*'|\b(?:0[xX][\da-fA-F]+|\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)\b|\b[A-Za-z_]\w*\b|[^\w\s]/g;
  const keywords = new Set('and break do else elseif end false for function goto if in local nil not or repeat return then true until while'.split(' '));
  const result: { text: string; kind: string; offset: number; identifier?: boolean }[] = [];
  let offset = 0;
  for (const match of code.matchAll(pattern)) {
    const text = match[0], start = match.index!;
    if (start > offset) result.push({ text: code.slice(offset, start), kind: '', offset });
    const kind = text.startsWith('--') ? 'comment' : /^['"\[]/.test(text) && text.length > 1 ? 'string'
      : /^\d/.test(text) ? 'number' : keywords.has(text) ? 'keyword'
      : /^[A-Za-z_]\w*$/.test(text) && /^\s*(?:\(|\{)/.test(code.slice(start + text.length)) ? 'call' : '';
    result.push({ text, kind, offset: start, identifier: /^[A-Za-z_]\w*$/.test(text) && !keywords.has(text) }); offset = start + text.length;
  }
  if (offset < code.length) result.push({ text: code.slice(offset), kind: '', offset });
  return result;
}
@Component({
  selector: 'lua-code', standalone: true,
  template: `
    @if(source();as location){<div class="snippet-toolbar"><span>{{location.path}}:{{location.focusLine}}</span><button type="button" (click)="open()">Open File ↗</button></div>}
    <pre class="lua-source" tabindex="0" aria-label="Код Lua"><code>@for(token of highlighted();track $index){<span [class]="token.kind ? 'lua-' + token.kind : ''" [class.code-symbol]="token.identifier && source()" [attr.tabindex]="token.identifier && source() ? 0 : null" (mouseenter)="schedule(token,$event)" (mouseleave)="leave()" (focus)="schedule(token,$event)" (blur)="leave()" (click)="inspect(token,$event)" (keydown.enter)="inspect(token,$event)">{{token.text}}</span>}</code></pre>
    @if(hovering()) {
      <div class="snippet-hover" [style.left.px]="hintLeft()" [style.top.px]="hintTop()" [style.bottom.px]="hintBottom()" [style.max-height.px]="hintHeight()" (mouseenter)="keep()" (mouseleave)="leave()" (focusin)="keep()" (focusout)="leave()" role="region" aria-label="Подсказка LSP">
        <div class="snippet-hover-actions"><strong>{{symbol()}}</strong><button type="button" (click)="definition()">К объявлению · F12</button><button type="button" aria-label="Закрыть подсказку" (click)="clear()">✕</button></div>
        @if(pending()){<p role="status">Вычисляем тип…</p>}
        @if(error()){<p role="alert">{{error()}}</p>}
        <div class="lsp-markdown" [innerHTML]="markdown()" (click)="follow($event)"></div>
      </div>
    }
  `,
})
export class LuaCode implements OnChanges, OnDestroy {
  browser=inject(CodeBrowser);
  code=input.required<string>();source=input<CodeLocation>();
  highlighted=computed(()=>tokens(this.code()));
  hintLeft=signal(16);
  hintTop=signal<number|null>(16);
  hintBottom=signal<number|null>(null);
  hintHeight=signal(370);
  hovering=signal(false);pending=signal(false);error=signal('');markdown=signal('');symbol=signal('');
  private timer?:ReturnType<typeof setTimeout>;private controller?:AbortController;private offset=0;private generation=0;
  private hideTimer?:ReturnType<typeof setTimeout>;
  ngOnChanges(){this.clear();}
  private startRequest() {
    clearTimeout(this.timer);
    this.controller?.abort();
    this.controller = new AbortController();
    return { signal: this.controller.signal, generation: ++this.generation };
  }
  open(){const source=this.source();if(source)this.browser.open(source.path,source.focusLine);}
  schedule(token:{identifier?:boolean;text:string;offset:number},event:Event){
    clearTimeout(this.timer);
    const source=this.source();
    if(!token.identifier||!source)return;
    if(this.hovering()&&token.offset!==this.offset)this.clear();
    this.keep();this.place(event);
    this.timer=setTimeout(()=>void this.inspect(token),400);
  }
  keep(){clearTimeout(this.hideTimer);}
  leave(){
    clearTimeout(this.timer);clearTimeout(this.hideTimer);
    // Allow crossing the small gap between the word and its clickable hint.
    this.hideTimer=setTimeout(()=>this.clear(),150);
  }
  private place(event?:Event) {
    const element=event?.currentTarget as HTMLElement|undefined;
    if(!element)return;
    const rect=element.getBoundingClientRect();
    const below=innerHeight-rect.bottom-24;
    const above=rect.top-24;
    const flip=below<150 && above>below;
    this.hintLeft.set(Math.max(16,Math.min(rect.left,innerWidth-640-16)));
    this.hintTop.set(flip?null:rect.bottom+8);
    this.hintBottom.set(flip?innerHeight-rect.top+8:null);
    this.hintHeight.set(Math.min(370,flip?above:below));
  }
  private position(){const source=this.source()!;const before=this.code().slice(0,this.offset).split('\n');return {line:source.line-1+before.length-1,character:before.at(-1)!.length};}
  async inspect(token:{identifier?:boolean;text:string;offset:number},event?:Event){
    const source=this.source();
    if(!token.identifier||!source)return;
    this.keep();this.place(event);
    const {signal,generation}=this.startRequest();
    this.offset=token.offset;this.symbol.set(token.text);this.hovering.set(true);this.pending.set(true);this.error.set('');this.markdown.set('');
    try{
      const result=await this.browser.request('hover',source.path,this.position(),{snippet:source},signal);
      if(generation!==this.generation)return;
      const text=result?.contents?.value||'Для этого символа нет подсказки TypeQL.';
      const links=text.replace(/\]\((file:\/\/[^)]+)\)/g,(_:string,uri:string)=>{const u=new URL(uri);return '](/code?'+new URLSearchParams({path:decodeURIComponent(u.pathname),line:u.hash.replace('#L','')||'1'})+')';});
      this.markdown.set(marked.parse(links,{async:false}));
    }catch(error:any){if(!signal.aborted&&generation===this.generation)this.error.set(error.message);}finally{if(generation===this.generation)this.pending.set(false);}
  }
  async definition(){
    const source = this.source();
    if (!source) return;
    const {signal,generation} = this.startRequest();
    this.pending.set(false);
    this.error.set('');
    try {
      const result = await this.browser.request('definition',source.path,this.position(),{snippet:source},signal);
      if (signal.aborted || generation !== this.generation) return;
      const first = Array.isArray(result) ? result[0] : result;
      if (first?.uri) this.browser.jump(first.uri,first.range.start.line+1,first.range.start.character+1);
    } catch (error:any) {
      if (!signal.aborted && generation === this.generation) this.error.set(error.message);
    }
  }
  follow(event:MouseEvent){const a=(event.target as HTMLElement).closest('a');if(!a||event.ctrlKey||event.metaKey)return;event.preventDefault();this.browser.jump(a.href);}
  clear(){++this.generation;clearTimeout(this.timer);clearTimeout(this.hideTimer);this.controller?.abort();this.hovering.set(false);}
  ngOnDestroy(){this.clear();}
}
