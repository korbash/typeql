import { Component, computed, inject, input, output, signal } from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { ExplorerState, sourcePath } from './explorer-state';
import { CodeBrowser } from './code-browser';
import type { NamespaceCatalog } from '../../shared/inspection';
import type { CatalogItem } from './api';
import { groupNamespacesByLayer, filterNamespaceTree, type NamespaceTreeNode } from './namespace-tree';

type Branch = { path: string; name: string; file: boolean; children: Branch[]; files: string[] };
type NamespaceSort = 'available'|'total'|'name'|'layer';
@Component({
  selector: 'explorer-sidebar', standalone: true, imports: [NgTemplateOutlet],
  template: `
    <div class="explorer-sidebar" [class.collapsed]="collapsed()">
      <div class="explorer-sidebar-heading"><strong>TypeQL Explorer</strong><button (click)="collapse.emit()" [attr.aria-label]="collapsed() ? 'Развернуть панель' : 'Свернуть панель'" [title]="collapsed() ? 'Развернуть панель' : 'Свернуть панель'">{{collapsed() ? '»' : '«'}}</button></div>
      <div class="explorer-tabs" role="tablist" aria-label="Представление модели" aria-orientation="vertical">
        @for (tab of tabs; track tab.id) { <button role="tab" [attr.aria-selected]="mode() === tab.id" [class.selected]="mode() === tab.id" [disabled]="(tab.id === 'graph' || tab.id === 'types') && !graphAvailable()" [title]="tab.name" (click)="modeChange.emit(tab.id)"><span aria-hidden="true">{{tab.icon}}</span><span class="tab-label">{{tab.name}}</span></button> }
      </div>
      @if (!collapsed()) {
        <div class="explorer-sidebar-body" [attr.aria-busy]="busy()">
          @if(busy()) { <div class="sidebar-loading" role="status"><span class="loading-spinner" aria-hidden="true"></span><span>Подготовка файлов…</span></div> }
        <div class="explorer-sidebar-scroll" [class.preparing]="busy()" [attr.aria-hidden]="busy() ? true : null" [attr.inert]="busy() ? '' : null">
          <section class="explorer-context" aria-label="Текущий элемент">
            <strong>{{state.selection()?.name || 'Проект'}}</strong>
            @if(state.selectedMetric()) { <small>Связи результата · {{state.context()?.name}}</small> }
            @if(state.data()) { <small class="connection-counts">{{mode() === 'types' ? '← Более узкие' : '← Входящие'}} {{incomingCount()}} · {{mode() === 'types' ? 'Более широкие' : 'Исходящие'}} {{outgoingCount()}} →</small> }
          </section>
          @if(state.namespaces().length) {
            <input class="explorer-search" type="search" aria-label="Найти неймспейс" placeholder="Неймспейс, файл или метрика…" [value]="namespaceSearch()" (input)="setNamespaceSearch($any($event.target).value)">
            <div class="explorer-file-toolbar"><strong>Неймспейсы</strong></div>
            <label class="namespace-sort">Сортировка
              <select aria-label="Сортировка неймспейсов" [value]="namespaceSort()" (change)="setNamespaceSort($any($event.target).value)">
                <option value="available">Доступные метрики ↓</option>
                <option value="total">Всего метрик ↓</option>
                <option value="name">Имя А–Я</option>
                <option value="layer">Слои данных</option>
              </select>
            </label>
            <div class="explorer-file-actions"><button (click)="state.setNamespaces(namespaceNames(),true)">Включить все</button><button (click)="state.setNamespaces(namespaceNames(),false)">Убрать все</button></div>
            @if(hasLayers()) { <button class="namespace-semantic" (click)="state.selectSemanticNamespaces()">Только semantic layer</button> }
            <p class="explorer-filter-note">@if(mode() === 'graph') { +N — добавится на граф; рядом — всего в неймспейсе. У подключённых — число видимых метрик. Учитываются фокус, глубина, направление и поиск. } @else { Скрыто / всего метрик в неймспейсе. Уже подключённые формулы не считаются скрытыми. }</p>
            <nav aria-label="Неймспейсы проекта">
              @for(layer of namespaceGroups(); track layer.id) {
              <section class="namespace-layer" [attr.data-layer]="layer.id">
              @if(hasLayers() && namespaceSort() === 'layer') { <h3>{{layer.title}}</h3><p>{{layer.description}}</p> }
              <div>
              @for(ns of layer.namespaces; track ns.name) {
                @let counts = namespaceVisibility().counts.get(ns.name)!;
                @let enabled = state.namespaceOrder().includes(ns.name);
                @let metrics = state.graphNamespaceMetrics().get(ns.name);
                @let count = mode() === 'graph' ? (enabled ? metrics?.visible?.length : metrics?.additions?.length) : counts.hiddenMetricCount;
                <section class="namespace-row" [attr.data-namespace]="ns.name">
                  <div class="explorer-tree-row">
                    <input type="checkbox" [attr.aria-label]="'Подключить ' + ns.name" [checked]="state.namespaceOrder().includes(ns.name)" (change)="state.setNamespaces([ns.name],!state.namespaceOrder().includes(ns.name))">
                    <span class="namespace-swatch" [style.background-color]="state.namespaceColor(ns.name)" aria-hidden="true"></span>
                    <button class="explorer-filename namespace-toggle" (click)="toggleNamespaceTree(ns.name)" [attr.aria-expanded]="namespaceExpanded(ns.name)" [attr.aria-label]="(namespaceExpanded(ns.name)?'Свернуть ':'Раскрыть ') + ns.name" [title]="ns.description || ns.name"><span aria-hidden="true">{{namespaceExpanded(ns.name)?'▾':'▸'}}</span>{{ns.name}}</button>
                    <small class="namespace-count" [attr.aria-label]="'Метрик в ' + ns.name + ': ' + (mode() === 'graph' ? (enabled ? 'на графе ' : 'добавится на граф ') : 'скрыто ') + (count ?? 'расчёт') + ', всего ' + counts.metricCount" [title]="(mode() === 'graph' ? (enabled ? 'Видимых метрик этого неймспейса на текущем графе: ' : 'Подключение добавит строк на текущий граф: ') : 'Скрытых формул: ') + (count ?? 'расчёт') + '. Всего собственных уникальных формул в неймспейсе: ' + counts.metricCount">@if(mode() === 'graph') { <strong>{{count === undefined ? '…' : (enabled ? '' : '+') + count}}</strong>{{enabled ? ' на графе' : ''}} · {{counts.metricCount}} всего } @else { <strong>{{count}}</strong> / {{counts.metricCount}} }</small>
                    @if(!graphMode() && state.namespaceOrder().includes(ns.name)) {
                      <button [attr.aria-label]="'Выше ' + ns.name" [disabled]="state.namespaceOrder().indexOf(ns.name)===0" (click)="state.moveNamespace(ns.name,-1)">↑</button>
                      <button [attr.aria-label]="'Ниже ' + ns.name" [disabled]="state.namespaceOrder().indexOf(ns.name)===state.namespaceOrder().length-1" (click)="state.moveNamespace(ns.name,1)">↓</button>
                    }
                  </div>
                  @if(ns.title) { <div class="namespace-caption">{{ns.title}}</div> }
                  @if(counts.functionCount) { <div class="namespace-caption namespace-functions" title="Собственные функции неймспейса">Функции: {{counts.functionCount}}</div> }
                  @if(namespaceExpanded(ns.name)) {
                    @if(ns.description) { <p class="namespace-description">{{ns.description}}</p> }
                    <ng-container *ngTemplateOutlet="namespaceBranch; context: {$implicit: namespaceTrees().get(ns.name), namespace: ns.name}" />
                  }
                </section>
              }
              </div>
              </section>
              }
            </nav>
          }
          @if(mode() === 'code' || !graphMode() && !state.namespaces().length) {
          <input class="explorer-search" type="search" aria-label="Найти файл" placeholder="Файл или объявление…" [value]="search()" (input)="setSearch($any($event.target).value)">
          <div class="explorer-file-toolbar"><strong>Файлы <small>@if(!state.namespaces().length) { {{enabledCount()}} / }{{allFiles().length}}</small></strong><button [attr.aria-pressed]="showAll()" (click)="showAll.set(!showAll())">Все файлы</button></div>
          @if(!state.namespaces().length) {
          <div class="explorer-file-actions"><button (click)="state.setFiles(allFiles(),true)">Включить все</button><button (click)="state.setFiles(allFiles(),false)">Убрать все</button></div>
          <p class="explorer-filter-note">{{ mode() === 'code' ? 'Галочки фильтруют связи и описание; код виден целиком.' : 'Галочки общие для описания и графа. Счётчики у файлов — до фильтрации.' }}</p>
          }
          @if(state.loading()) { <p role="status">Загрузка связей…</p> }
          @if(state.error()) { <p role="alert">{{state.error()}}</p> }
          <nav aria-label="Файлы проекта"><ng-container *ngTemplateOutlet="branch; context: {$implicit: tree(), depth: 0}" /></nav>
          @if(!tree().length) { <p class="explorer-filter-note">Связанных файлов нет. Включите «Все файлы» или найдите файл.</p> }
          @if(!showAll() && hiddenCount()) { <button class="explorer-more" (click)="showAll.set(true)">Другие файлы · {{hiddenCount()}}</button> }
          }
        </div>
        </div>
      }
    </div>
    <ng-template #namespaceBranch let-nodes let-namespace="namespace">
      <ul class="namespace-tree">
        @for(node of nodes; track node.key) {
          <li [attr.data-namespace-entry]="node.key">
            <div class="namespace-tree-line">
              @if(node.children.length) {
                <button class="namespace-disclosure" [attr.aria-expanded]="namespaceExpanded(node.key)" [attr.aria-label]="(namespaceExpanded(node.key)?'Свернуть ':'Раскрыть ') + node.name" (click)="toggleNamespaceTree(node.key)">{{namespaceExpanded(node.key)?'▾':'▸'}}</button>
              }
              @if(node.entry) {
                <button class="explorer-declaration" [title]="node.entry.path || node.name" (click)="chooseNamespaceEntry(namespace,node)">{{node.name}}{{node.entry.kind === 'function' ? '()' : ''}}</button>
              } @else {
                <button class="namespace-tree-name" [title]="node.source || node.name" (click)="toggleNamespaceTree(node.key)">{{node.name}}</button>
              }
              @if(node.metricCount && node.kind !== 'metric') { <small class="namespace-count" [title]="mode() === 'graph' ? (state.namespaceOrder().includes(namespace) ? 'На графе / всего уникальных формул' : 'Добавится на граф / всего уникальных формул') : 'Скрыто / всего уникальных формул'"><strong>{{mode() === 'graph' ? node.graphMetricCount : node.hiddenMetricCount}}</strong> / {{node.metricCount}}</small> }
              @if(node.functionCount) { <small class="namespace-count" title="Собственные функции">ƒ {{node.functionCount}}</small> }
              @if(node.source) { <button class="namespace-open-source" [attr.aria-label]="'Открыть файл ' + node.source" (click)="openFile(node.source)">↗</button> }
            </div>
            @if(node.children.length && namespaceExpanded(node.key)) {
              <ng-container *ngTemplateOutlet="namespaceBranch; context: {$implicit: node.children, namespace: namespace}" />
            }
          </li>
        }
      </ul>
    </ng-template>
    <ng-template #branch let-nodes let-depth="depth">
      <ul class="explorer-tree" [class.explorer-tree-nested]="depth > 0">
        @for(node of nodes; track node.path) {
          <li>
            <div class="explorer-tree-row" [class.declaration-file]="node.file && source(state.selection()?.definition?.path) === node.path" [class.current-file]="mode() === 'code' && source(code.selected()?.path) === node.path" [attr.data-file]="node.file ? node.path : null" [attr.data-folder]="!node.file ? node.path : null" [title]="node.path">
              @if(!state.namespaces().length) { <input type="checkbox" [attr.aria-label]="'Учитывать ' + node.path" [checked]="checked(node.files)" [indeterminate]="mixed(node.files)" (change)="state.setFiles(node.files,!checked(node.files))"> }
              <button class="explorer-disclosure" [attr.aria-label]="(expanded(node.path) ? 'Свернуть ' : 'Развернуть ') + node.name" [attr.aria-expanded]="expanded(node.path)" (click)="toggle(node.path)" (keydown.arrowleft)="setExpanded(node.path,false); $event.preventDefault()" (keydown.arrowright)="setExpanded(node.path,true); $event.preventDefault()">
                <svg class="explorer-tree-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                  @if(node.file) { <path [attr.d]="expanded(node.path) ? 'm4 6 4 4 4-4' : 'm6 4 4 4-4 4'" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/> }
                  @else if(expanded(node.path)) {
                    <path d="M2.5 12.5 1.5 3.5h4l1.5 2h5v2" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>
                    <path d="M4 7h10l-1.5 6H2.5L4 7Z" fill="currentColor" stroke="currentColor" stroke-linejoin="round"/>
                  } @else { <path d="M2 4a1 1 0 0 1 1-1h3l1.5 2H13a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V4Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/> }
                </svg>
              </button>
              <button class="explorer-filename" [attr.aria-label]="node.file ? node.path : node.name" [attr.aria-expanded]="!node.file ? expanded(node.path) : null" (click)="node.file ? openFile(node.path) : toggle(node.path)" (keydown.arrowleft)="setExpanded(node.path,false); $event.preventDefault()" (keydown.arrowright)="setExpanded(node.path,true); $event.preventDefault()">
                @if(node.file) {
                  <svg class="explorer-tree-icon explorer-file-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true" [style.color]="color(node.path)">
                    @if(node.path.endsWith('.lua')) {
                      <circle cx="7.5" cy="8.5" r="6" stroke="currentColor" stroke-width="1" stroke-dasharray="2 2"/>
                      <circle cx="7.5" cy="8.5" r="3.8" fill="currentColor"/><circle cx="8.8" cy="7.2" r="1.2" fill="var(--surface, #fff)"/><circle cx="12.8" cy="3.1" r="1.6" fill="currentColor"/>
                    } @else { <path d="M3 2h6l4 4v8H3V2Zm6 0v4h4M5 9h6M5 11h4" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/> }
                  </svg>
                }
                <span class="explorer-path-label">{{node.name}}</span>
              </button>
              <small class="explorer-counts" [attr.aria-label]="'Входящих: ' + count(node.files,'incoming') + ', исходящих: ' + count(node.files,'outgoing')">@if((mode() === 'graph' || mode() === 'types') && !count(node.files,'incoming') && !count(node.files,'outgoing') && node.files.some(isGraphFile)) { <span title="Метрики на следующих уровнях графа">далее</span> } @else { ←{{count(node.files,'incoming')}} · {{count(node.files,'outgoing')}}→ }</small>
            </div>
            @if(expanded(node.path)) {
              @if(!node.file) { <ng-container *ngTemplateOutlet="branch; context: {$implicit: node.children, depth: depth + 1}" /> }
              @else { <div class="explorer-declarations">@for(item of declarations(node.path); track item.name) { <button class="explorer-declaration" (click)="choose.emit(item)">{{item.title || item.name}}</button> }</div> }
            }
          </li>
        }
      </ul>
    </ng-template>
  `,
})
export class ExplorerSidebar {
  state = inject(ExplorerState); code = inject(CodeBrowser);
  busy = input(false);
  catalog = input<CatalogItem[]>([]); mode = input<'description'|'graph'|'types'|'code'>('description'); collapsed = input(false); graphAvailable = input(false);
  choose = output<CatalogItem>();
  modeChange = output<'description'|'graph'|'types'|'code'>(); collapse = output<void>();
  tabs = [{id:'description' as const,name:'Описание',icon:'≡'}, {id:'graph' as const,name:'Граф связей',icon:'⋈'}, {id:'types' as const,name:'Типы и подтипы',icon:'⊆'}, {id:'code' as const,name:'Код',icon:'‹›'}];
  search = signal(''); showAll = signal(false); closed = signal(new Set<string>()); open = signal(new Set<string>());
  namespaceSearch = signal('');
  namespaceSort = signal<NamespaceSort>('available');
  constructor() {
    try { this.setNamespaceSort(localStorage.getItem('typeql.namespaceSort') || 'available'); }
    catch { /* Storage is optional. */ }
  }
  setNamespaceSort(value:string) {
    if(!['available','total','name','layer'].includes(value)) return;
    this.namespaceSort.set(value as NamespaceSort);
    try { localStorage.setItem('typeql.namespaceSort',value); } catch { /* Storage is optional. */ }
  }
  private namespaceOpen = signal(new Set<string>());
  graphMode = computed(() => this.mode()==='graph' || this.mode()==='types');
  searchExpansion = signal(new Map<string,boolean>());
  source = sourcePath;
  namespaceNames() { return this.state.namespaces().map(n=>n.name); }
  namespaceRows = computed(() => {
    const query=this.namespaceSearch().toLowerCase(), sort=this.namespaceSort();
    const counts=this.namespaceVisibility().counts;
    const amount=(name:string)=>{
      if(sort==='name') return 0;
      if(sort==='total') return counts.get(name)?.metricCount || 0;
      const enabled=this.state.namespaceOrder().includes(name);
      if(this.mode()==='graph') {
        const metrics=this.state.graphNamespaceMetrics()?.get(name);
        return (enabled ? metrics?.visible.length : metrics?.additions.length) ?? 0;
      }
      return (enabled ? counts.get(name)?.metricCount : counts.get(name)?.hiddenMetricCount) || 0;
    };
    return [...this.state.namespaces()].filter(n=>!query || [n.name,n.title,n.description,...n.exports.flatMap(e=>[e.name,e.definition?.path,e.exportDefinition?.path,...(e.metrics || []).map(m=>m.name)])].join(' ').toLowerCase().includes(query))
      .sort((a,b)=>amount(b.name)-amount(a.name) || a.name.localeCompare(b.name));
  });
  hasLayers = computed(()=>this.state.namespaces().some(ns=>ns.layer));
  namespaceGroups = computed(()=>this.namespaceSort()!=='layer'
    ? [{id:'all',title:'',description:'',namespaces:this.namespaceRows()}]
    : groupNamespacesByLayer(this.namespaceRows()));
  namespaceVisibility = computed(()=>({counts:new Map(this.state.namespaces().map(ns=>[ns.name,this.state.navigation()?.counts[ns.name] || {metricCount:0,functionCount:0,hiddenMetricCount:0,hiddenFunctionCount:0}]))}));
  namespaceTrees=computed(()=>new Map(this.state.namespaces().map(ns=>[ns.name,filterNamespaceTree(this.state.navigation()?.trees[ns.name] || [],ns,this.namespaceSearch(),this.mode()==='graph'?this.state.prepared()?.namespaceTreeCounts:undefined)])));
  namespaceExpanded(key:string) { return this.namespaceSearch().trim() ? this.searchExpansion().get('namespace:'+key) ?? true : this.namespaceOpen().has(key); }
  toggleNamespaceTree(key:string) {
    const expanded=!this.namespaceExpanded(key);
    if(this.namespaceSearch().trim()) { this.searchExpansion.update(map=>new Map(map).set('namespace:'+key,expanded));return; }
    this.namespaceOpen.update(values=>{const next=new Set(values);expanded?next.add(key):next.delete(key);return next;});
  }
  chooseNamespaceEntry(namespace:string,node:NamespaceTreeNode) {
    if(!node.entry) return;
    if(node.kind==='export') { this.chooseExport(namespace,node.entry);return; }
    this.choose.emit({name:node.entry.path!,title:node.name,group:namespace,sourcePath:node.entry.definition?.path || ''});
  }
  chooseExport(namespace:string, item:NamespaceCatalog['exports'][number]) {
    const match=this.catalog().find(c=>c.exports?.some(e=>e.namespace===namespace && e.name===item.name));
    this.choose.emit(match || {name:item.path!,title:item.name,group:namespace,sourcePath:item.definition?.path || ''});
  }

  counts = this.state.counts;
  incomingCount = computed(()=>this.state.prepared()?.incoming || 0);
  outgoingCount = computed(()=>this.state.prepared()?.outgoing || 0);

  isGraphFile = (file: string) => this.state.graphFiles().has(file);
  allFiles = computed(() => {
    const declared = this.catalog().filter(i=>i.group!=='types').map(i=>sourcePath(i.sourcePath || '')).filter(Boolean);
    const directories = [...new Set(declared.map(file=>file.match(/^(?:lua\/)?[^/]+\//)?.[0] || ''))];
    return [...new Set([
      ...this.state.files(),
      ...(this.mode()==='types'?this.state.typeData()?.edges.map(e=>e.file)||[]:[]),
      ...this.code.files(), ...declared,
    ].map(sourcePath).filter(file=>file.endsWith('.lua') && !file.startsWith('lua/typeql/') &&
      directories.some(directory=>file.startsWith(directory))))].sort();
  });
  related(file:string) { const c=this.counts().get(file); return !!(c?.incoming || c?.outgoing) || ((this.mode()==='graph'||this.mode()==='types') && this.state.graphFiles().has(file)) || file===sourcePath(this.state.selection()?.definition?.path) || file===sourcePath(this.code.selected()?.path) && this.mode()==='code'; }
  visibleFiles = computed(() => this.allFiles().filter(file => {
    const q=this.search().trim().toLowerCase();
    return q ? (file+' '+this.declarations(file).map(i=>i.name+' '+i.title).join(' ')).toLowerCase().includes(q) : this.showAll() || !this.state.data() || this.related(file);
  }));
  enabledCount = computed(() => this.allFiles().filter(file => !this.state.disabled().has(file)).length);
  hiddenCount = computed(()=>this.allFiles().length-this.visibleFiles().length);
  projectDirectory = computed(() => {
    const prefixes = this.allFiles().map(file => file.match(/^(?:lua\/)?[^/]+\//)?.[0] || '');
    return prefixes.length && prefixes.every(prefix => prefix === prefixes[0]) ? prefixes[0] : '';
  });
  tree = computed(() => {
    const roots:Branch[]=[];
    for(const file of this.visibleFiles()) {
      const directory=this.projectDirectory();
      let children=roots,path=directory.slice(0,-1); const parts=file.slice(directory.length).split('/');
      parts.forEach((name,index)=>{path+=(path?'/':'')+name;let node=children.find(n=>n.path===path);if(!node){node={path,name,file:index===parts.length-1,children:[],files:this.allFiles().filter(f=>f===path||f.startsWith(path+'/'))};children.push(node);}children=node.children;});
    }
    const compact = (nodes:Branch[]):Branch[] => nodes
      .sort((a,b)=>Number(a.file)-Number(b.file)||a.name.localeCompare(b.name))
      .map(node => {
        // Only directories combine: a lone file keeps its own row and checkbox.
        let name=node.name;
        while(!node.file && node.children.length===1 && !node.children[0].file) {
          node=node.children[0]; name+='/'+node.name;
        }
        return {...node,name,children:compact(node.children)};
      });
    return compact(roots);
  });
  declarations(file:string) { return this.catalog().filter(i=>sourcePath(i.sourcePath || '')===file); }
  setSearch(value:string) { if(value.trim().toLowerCase()!==this.search().trim().toLowerCase()) this.searchExpansion.set(new Map()); this.search.set(value); }
  setNamespaceSearch(value:string) { if(value.trim().toLowerCase()!==this.namespaceSearch().trim().toLowerCase()) this.searchExpansion.set(new Map()); this.namespaceSearch.set(value); }
  searching(path:string) { return (this.state.namespaces().some(ns=>ns.name===path) ? this.namespaceSearch() : this.search()).trim(); }
  expanded(path:string) { if(this.searching(path)) return this.searchExpansion().get(path) ?? true; return this.allFiles().includes(path) ? this.open().has(path) : !this.closed().has(path); }
  setExpanded(path:string, expanded:boolean) {
    if(this.searching(path)) { this.searchExpansion.update(values=>new Map(values).set(path,expanded)); return; }
    const file=this.allFiles().includes(path), state=file?this.open:this.closed, next=new Set(state());
    if(file ? expanded : !expanded) next.add(path); else next.delete(path);
    state.set(next);
  }
  toggle(path:string) { this.setExpanded(path,!this.expanded(path)); }
  checked(files:string[]) { return files.every(f=>!this.state.disabled().has(f)); }
  mixed(files:string[]) { return !this.checked(files) && files.some(f=>!this.state.disabled().has(f)); }
  count(files:string[],direction:'incoming'|'outgoing') { return files.reduce((n,f)=>n+(this.counts().get(f)?.[direction] || 0),0); }
  color(file:string) { const palette=['#398dcc','#7b6cb0','#42977d','#bb873f','#b96e87','#568fa1']; let hash=0; for(const ch of file) hash=(hash*31+ch.charCodeAt(0))>>>0; return palette[hash%palette.length]; }
  openFile(path:string,line=1) { this.code.open(path,line,this.code.context(this.state.selection()?.url || '')); }
}
