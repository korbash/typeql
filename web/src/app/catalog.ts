import {Component, computed, input, output, signal} from '@angular/core';
import {projectLinks, type Entry} from '../../shared/project';
import {objectAddress} from '../../shared/address';

@Component({
  selector:'project-catalog', standalone:true,
  template:`
    <section class="project-catalog" aria-label="Каталог проекта">
      <header>
        <div><h1>{{ choices() ? 'Выберите область метрики' : 'Каталог проекта' }}</h1>
          <p>{{ choices() ? 'Имя опубликовано на нескольких множествах.' : 'Откройте описание, граф связей или данные.' }}</p>
        </div>
        <button class="catalog-refresh" (click)="reload.emit()">↻ Обновить</button>
      </header>
      <div class="catalog-controls">
        <input type="search" aria-label="Поиск по проекту" placeholder="Имя, метрика или файл…" [value]="search()" (input)="search.set($any($event.target).value); limit.set(100)">
        @if (!choices()) {
          @for(tab of tabs; track tab) {
            <button [attr.aria-pressed]="filter()===tab" (click)="filter.set(tab);limit.set(100)">{{tab}}</button>
          }
        }
      </div>
      <div class="catalog-table">
        @for(row of matches().slice(0,limit());track row.url) {
          <div class="catalog-row">
            <span class="entry-kind" [class.measure]="row.kind==='Метрики'">{{row.label}}</span>
            <a [href]="row.url" (click)="follow($event,row.url)">{{row.name}}@if(row.receiver){<small> · {{row.receiver}}</small>}</a>
            <span class="entry-file" [title]="row.file">{{row.file}}</span>
            <a class="open-data" [href]="row.data" (click)="follow($event,row.data)" [attr.aria-label]="'Данные '+row.name">Данные ↗</a>
          </div>
        } @empty { <p class="result-placeholder">Совпадений нет</p> }
        @if(matches().length>limit()){ <button class="catalog-refresh" (click)="limit.update(more)">Показать ещё · {{matches().length-limit()}}</button> }
      </div>
    </section>
  `
})
export class ProjectCatalog {
  entries=input.required<Entry[]>();
  files=input.required<string[]>();
  choices=input(false);
  navigate=output<string>();
  reload=output<void>();
  tabs=['Все','Измерения','Метрики','Файлы'];
  search=signal('');
  filter=signal('Все');
  limit=signal(100);
  more=(value:number)=>value+100;
  rows=computed(()=>{
    const modules=new Set(this.files());
    const paths=new Map<string,string>();
    const relativeFile=(file:string|null)=>{
      if(!file)return '';
      if(!paths.has(file)){
        let path=file.replaceAll('\\','/');
        while(!modules.has(path) && path.includes('/'))path=path.slice(path.indexOf('/')+1);
        paths.set(file,path);
      }
      return paths.get(file)!;
    };
    const links=projectLinks(this.entries()).map(item=>({
      name:item.name, receiver:item.receiver || (this.choices() && item.saved.domain ? item.saved.domain.slice(0,10) : ''),
      file:relativeFile(item.file), kind:item.saved.domain?'Метрики':'Измерения',
      label:item.saved.domain?'Метрика':'Измерение',url:item.url,data:item.url+'?view=data'
    })).sort((a,b)=>a.name.localeCompare(b.name));
    if(!this.choices()) for(const file of this.files()) {
      links.push({name:file,receiver:'',file:'',kind:'Файлы',label:'Lua',
        url:'/code?path='+encodeURIComponent(file),data:objectAddress({path:file})});
    }
    return links;
  });
  matches=computed(()=>{
    const q=this.search().trim().toLowerCase(), tab=this.filter();
    return this.rows().filter(row=>(tab==='Все'||tab===row.kind) && [row.name,row.receiver,row.file].join(' ').toLowerCase().includes(q));
  });
  follow(event:MouseEvent,url:string){
    if(event.ctrlKey||event.metaKey||event.shiftKey||event.altKey)return;
    event.preventDefault();this.navigate.emit(url);
  }
}
