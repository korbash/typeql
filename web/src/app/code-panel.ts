import { Component, ElementRef, ViewChild, inject, effect, signal, input, OnDestroy, HostListener } from '@angular/core';
import type * as Monaco from 'monaco-editor';
import { CodeBrowser, loadMonaco, type EditorResults, type Range } from './code-browser';

@Component({selector:'code-panel',standalone:true,template:`
  @if(browser.visible()) {
    <section class="code-panel" role="region" aria-label="Редактор Lua">
      <header class="code-panel-header"><strong>{{ path() || 'Open File' }}</strong>@if(path()){<span>Файл проекта</span>}<button type="button" aria-label="Закрыть редактор" (click)="close()">✕</button></header>
      <div class="code-panel-body">
        <div class="code-editor-pane">
          <div class="code-editor-toolbar"><span>Hover · F12 — объявление · Ctrl+Space — метрики · Ctrl+F — поиск</span><button type="button" (click)="reload()">Обновить</button><button type="button" (click)="suggest()" [disabled]="!path()">Подсказки</button></div>
          @if(loading()) {<p class="code-status" role="status">Загрузка файла и LSP…</p>}
          @if(browser.error()) {<p class="code-status" role="alert">{{browser.error()}}</p>}
          @if(!browser.selected()) {<p class="code-status">Выберите Lua-файл в списке слева или найдите его по имени.</p>}
          <div #host class="monaco-host" aria-label="Полный файл Lua"></div>
        </div>
      </div>
    </section>
  }
`})
export class CodePanel implements OnDestroy {
  browser=inject(CodeBrowser);
  interactive=input(true);
  @ViewChild('host') host?:ElementRef<HTMLElement>;
  path=signal('');loading=this.browser.loading;
  private editor?:Monaco.editor.IStandaloneCodeEditor;
  private monaco?:typeof Monaco;
  private model?:Monaco.editor.ITextModel;
  private generation=0;
  private sourceHash='';
  private disposables:Monaco.IDisposable[]=[];
  private controllers=new Set<AbortController>();
  constructor(){
    effect(onCleanup=>{
      if(this.interactive() && this.browser.visible() && this.browser.selected()) {
        const frame=requestAnimationFrame(()=>{this.editor?.layout();this.editor?.focus();});
        onCleanup(()=>cancelAnimationFrame(frame));
      }
    });
    effect(onCleanup=>{
      const selected=this.browser.selected(),visible=this.browser.visible();
      if(visible) {const timer=setTimeout(()=>void this.show(selected),0);onCleanup(()=>clearTimeout(timer));}
      else this.dispose();
    });
  }

  private async show(selected:ReturnType<CodeBrowser['selected']>){
    const generation=++this.generation;for(const controller of this.controllers)controller.abort();this.loading.set(true);
    this.editor?.setModel(null);this.model?.dispose();this.model=undefined;this.path.set('');
    try {
      if(!selected){this.path.set('');document.querySelector<HTMLInputElement>('[aria-label="Найти файл"]')?.focus();return;}
      const m=await loadMonaco();
      if(generation!==this.generation || selected!==this.browser.selected() || !this.browser.visible() || !this.host)return;
      if(!this.editor){
        this.monaco=m;
        this.editor=m.editor.create(this.host.nativeElement,{language:'lua',theme:'vs',editContext:false,readOnly:true,automaticLayout:true,minimap:{enabled:false},fontSize:13,scrollBeyondLastLine:false,wordWrap:'on',ariaLabel:'Редактор полного файла Lua',fixedOverflowWidgets:true});
        this.disposables.push(m.languages.registerHoverProvider('lua',{provideHover:async(model,position,token)=>{
          const result=await this.lsp('hover',model,position,token);if(!result?.contents)return null;
          return {contents:[{value:result.contents.value||String(result.contents)}],range:result.range?this.range(result.range):undefined};
        }}));
        this.disposables.push(m.languages.registerCompletionItemProvider('lua',{triggerCharacters:['.',':'],provideCompletionItems:async(model,position,context,token)=>{
          const result=await this.lsp('completion',model,position,token);
          const word=model.getWordUntilPosition(position);
          return {suggestions:(result?.items||[]).map(item=>({...item,kind:({1:m.languages.CompletionItemKind.Text,2:m.languages.CompletionItemKind.Method,3:m.languages.CompletionItemKind.Function,5:m.languages.CompletionItemKind.Field,6:m.languages.CompletionItemKind.Variable,7:m.languages.CompletionItemKind.Class,9:m.languages.CompletionItemKind.Module,14:m.languages.CompletionItemKind.Keyword} as Record<number,Monaco.languages.CompletionItemKind>)[item.kind]??m.languages.CompletionItemKind.Field,insertText:item.textEdit?.newText||item.insertText||item.label,range:item.textEdit?.range?this.range(item.textEdit.range):new m.Range(position.lineNumber,word.startColumn,position.lineNumber,word.endColumn),insertTextRules:item.insertTextFormat===2?m.languages.CompletionItemInsertTextRule.InsertAsSnippet:undefined})),incomplete:!!result?.isIncomplete};
        }}));
        this.disposables.push(m.languages.registerDefinitionProvider('lua',{provideDefinition:async(model,position,token)=>{
          const result=await this.lsp('definition',model,position,token);if(!result)return null;
          return (Array.isArray(result)?result:[result]).map(entry=>({uri:m.Uri.parse(entry.uri),range:this.range(entry.range)}));
        }}));
        this.disposables.push(m.editor.registerEditorOpener({openCodeEditor:async(_editor,uri,selection)=>{
          const line=selection&&('startLineNumber'in selection?selection.startLineNumber:selection.lineNumber)||1;
          const column=selection&&('startColumn'in selection?selection.startColumn:selection.column)||1;
          this.browser.jump(uri.toString(),line,column);return true;
        }}));
        this.disposables.push(m.editor.registerLinkOpener({open:uri=>{this.browser.jump(uri.toString(),1,1);return true;}}));
      }
      const file=await this.browser.file(selected.path);
      if(generation!==this.generation || selected!==this.browser.selected() || !this.browser.visible())return;
      this.path.set(file.path);this.sourceHash=file.sourceHash;
      this.model=m.editor.createModel(file.source,'lua',m.Uri.parse('typeql-web:///'+encodeURIComponent(file.path)));
      this.editor.setModel(this.model);
      this.editor.setPosition({lineNumber:selected.line,column:selected.column});this.editor.revealLineInCenter(selected.line);this.editor.focus();
    }catch(error:any){if(generation===this.generation && selected===this.browser.selected())this.browser.error.set(error.message);}finally{if(generation===this.generation && selected===this.browser.selected() && this.browser.visible())this.loading.set(false);}
  }
  private range(range:Range){return new this.monaco!.Range(range.start.line+1,range.start.character+1,range.end.line+1,range.end.character+1);}
  private async lsp<K extends keyof EditorResults>(operation:K,model:Monaco.editor.ITextModel,position:Monaco.Position,token:Monaco.CancellationToken){
    if(model!==this.model)return null;
    const controller=new AbortController();this.controllers.add(controller);const cancel=token.onCancellationRequested(()=>controller.abort());
    try{
      const reply=await this.browser.request(operation,this.path(),{line:position.lineNumber-1,character:position.column-1},{sourceHash:this.sourceHash},controller.signal);
      return controller.signal.aborted || model!==this.model ? null : reply;
    }
    catch(error:any){if(!controller.signal.aborted)this.browser.error.set(error.message);return null;}
    finally{cancel.dispose();this.controllers.delete(controller);}
  }
  reload(){const file=this.browser.selected();this.browser.open(file?.path,file?.line,file?.column,false);}
  suggest(){this.editor?.focus();this.editor?.trigger('keyboard','editor.action.triggerSuggest',{});}
  close(){this.browser.visible.set(false);this.browser.onClose?.();}
  @HostListener('document:keydown',['$event']) key(event:KeyboardEvent){
    if(!this.browser.visible())return;
    if(event.key==='Escape'&&!event.defaultPrevented&&!document.querySelector('.suggest-widget.visible')){event.preventDefault();this.close();}
    if((event.ctrlKey||event.metaKey)&&event.key==='s'){event.preventDefault();this.browser.error.set('Здесь доступен только просмотр сохранённого файла.');}
    if((event.ctrlKey||event.metaKey)&&['p','o'].includes(event.key)){event.preventDefault();document.querySelector<HTMLInputElement>('[aria-label="Найти файл"]')?.focus();}
  }
  private dispose(){++this.generation;for(const controller of this.controllers)controller.abort();for(const d of this.disposables)d.dispose();this.disposables=[];this.editor?.dispose();this.editor=undefined;this.model?.dispose();this.model=undefined;}
  ngOnDestroy(){this.dispose();}
}
