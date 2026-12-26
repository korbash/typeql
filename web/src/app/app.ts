import { objectAddress, selectorFromUrl, setActiveGeneration } from '../../shared/address';
import { namespaceHint } from './namespace-resolution';
import { Component, inject, computed, signal, OnDestroy, effect, untracked, ViewChild, viewChild } from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { FormsModule } from '@angular/forms';
import { ProjectCatalog } from './catalog';
import { QueryResults } from './results';
import { preference, remember, resolveMetric, type Entry } from '../../shared/project';
import { Api } from './api';
import type { Preview, Result } from './api';
import { InspectionCard, inspectionSource } from './inspection-card';
import { RelationshipGraph } from './relationship-graph';
import type { Definition, Inspection } from '../../shared/inspection';
import { CodePanel } from './code-panel';
import { CodeBrowser } from './code-browser';
import { ExplorerState, sourcePath } from './explorer-state';
import { ExplorerSidebar } from './explorer-sidebar';
import { ConfigurationForm } from './configuration-form';

type ExplorerView = 'description'|'graph'|'types'|'code'|'data';
const locationView = (): ExplorerView => {
  const view=new URLSearchParams(location.search).get('view');
  if (location.pathname==='/code') return 'code';
  if (view==='graph'||view==='types'||view==='code'||view==='data') return view;
  return location.pathname.startsWith('/m/') && location.pathname.endsWith('.lua') ? 'data' : 'description';
};

@Component({
  selector: 'app-root', standalone: true,
  imports: [NgTemplateOutlet, FormsModule, ProjectCatalog, QueryResults, InspectionCard, RelationshipGraph, ConfigurationForm, CodePanel, ExplorerSidebar],
  templateUrl: './app.html',
})
export class AppComponent implements OnDestroy {
  explorer = inject(ExplorerState);
  @ViewChild(RelationshipGraph) graph?: RelationshipGraph;
  readonly toolbarGraph = viewChild(RelationshipGraph);
  sidebarWidth = signal(Math.max(220,Math.min(620,Number(preference('sidebar.width'))||300)));
  sidebarCollapsed = signal(preference('sidebar.collapsed') === 'true' || window.innerWidth<700);
  // Navigation selects the view immediately; fetching its content is independent.
  selectedView = signal<ExplorerView>(locationView());
  readonly mode = computed(() => this.codeBrowser.visible() ? 'code' : this.selectedView());
  graphPrepared = signal<Inspection|null>(null);
  readonly preparing = computed(() => {
    if(this.loading()) return this.mode()!=='data';
    // Descriptions can render while Explorer indices warm in the background.
    if(this.mode()==='description' || this.mode()==='data')return false;
    if(this.codeBrowser.filesLoading())return true;
    if(this.inspection() && (this.explorer.loading() || (!this.explorer.data() && !this.explorer.error()))) return true;
    if(this.mode()==='code') return this.codeBrowser.visible() && this.codeBrowser.loading();
    return (this.mode()==='graph' || this.mode()==='types') && this.graphVisible() && this.graphPrepared()!==this.inspection();
  });
  readonly preparationLabel = computed(() => this.mode()==='code' ? 'Загрузка исходника…' : this.mode()==='types' ? 'Загрузка типов и подтипов…' : this.mode()==='graph' ? 'Загрузка графа связей…' : 'Подготовка описания…');
  readonly filteredInspection = this.explorer.currentDocument;
  graphKind = signal<'graph'|'types'>(locationView()==='types'?'types':'graph');
  readonly currentSources = computed(() => {
    if(this.codeBrowser.visible() && this.codeBrowser.selected()) { const f=this.codeBrowser.selected()!; return [{path:sourcePath(f.path),line:f.line}]; }
    const item=this.graphVisible() ? this.explorer.selection() : this.filteredInspection();
    if(!item) return [];
    const dimension=this.graphVisible() ? !this.explorer.selectedMetric() : this.filteredInspection()?.kind==='dimension';
    const declarations=dimension ? this.explorer.typeDeclarations(item) : [];
    const definitions=declarations.length ? declarations.map(d=>d.definition) : [item.definition];
    const files=new Map<string,Definition>();
    for(const def of definitions) {
      if(!def) continue;
      const path=sourcePath(def.path);
      files.set(path+':'+def.line,{path,line:def.line});
    }
    return [...files.values()].sort((a,b)=>a.path.localeCompare(b.path)||a.line-b.line);
  });
  namespaceHint = namespaceHint;
  sourceLabel(path:string) { return path.replace(/^lua\/[^/]+\//,''); }
  openDeclaration(def:Definition) { this.codeBrowser.open(def.path,def.line); }
  changeMode(mode: 'description'|'graph'|'types'|'code'|'data') {
    if(mode===this.mode() && mode!=='code')return;
    if(mode==='data') {
      if(this.codeBrowser.visible() && this.codeBrowser.selected() && !this.inspection()) {
        this.navigate(objectAddress({path:this.codeBrowser.selected()!.path})); return;
      }
      const selected=this.graphVisible()?this.explorer.selection()?.url:undefined;
      const url=new URL(selected || location.href, location.origin);
      for(const key of ['direction','depth','technical','inspect','file','line','column','returnView','formulaView']) url.searchParams.delete(key);
      url.searchParams.set('view','data');
      this.navigate(url.pathname+url.search); return;
    }
    if(this.mode()==='data' && mode==='description' && !this.inspection()) { this.home();return; }
    if(mode==='code' && (this.inspection() || !this.loading())) { if(this.graphVisible() && this.explorer.selection()?.definition) this.graph?.openCode(); else this.openSourceFile(); return; }
    if(mode==='description' && this.graphVisible()) {
      const selected=this.explorer.selection();
      const root=selected && !('source' in selected) && selected.id===this.explorer.prepared()?.root && this.inspection()?.kind!=='metric';
      const url=root?this.explorer.rootAddress():selected?.url;
      if(url && !this.explorer.matchesLocation(url)){this.navigate(url);return;}
    }
    const url=new URL(location.href);
    if(url.pathname==='/code') { this.navigate('/'); return; }
    if(mode==='description') { for(const key of ['view','direction','depth','technical']) url.searchParams.delete(key); } else url.searchParams.set('view',mode);
    for(const key of ['file','line','column','returnView']) url.searchParams.delete(key);
    if(mode==='types' && this.graphKind()!=='types') url.searchParams.set('direction','both');
    url.searchParams.set('inspect','1');
    if(this.mode()==='data') {this.navigate(url.pathname+url.search);return;}
    if(this.inspection() && (mode!=='description' || this.explorer.matchesLocation(url.href))) {history.pushState({},'',url.pathname+url.search);this.restoreSessionLocation(true);}
    else this.navigate(url.pathname+url.search);
  }
  browse(name:string) {
    const url=new URL('/m/'+encodeURIComponent(name),location.origin);
    url.searchParams.set('inspect','1');
    if(this.mode()!=='description') url.searchParams.set('view',this.mode());
    if(this.graphVisible()) for(const key of ['direction','depth','technical']) { const value=new URL(location.href).searchParams.get(key); if(value) url.searchParams.set(key,value); }
    this.navigate(url.pathname+url.search);
  }
  collapseSidebar() { this.sidebarCollapsed.update(v => !v); remember('sidebar.collapsed', String(this.sidebarCollapsed())); }
  resizeSidebar(event: PointerEvent) {
    event.preventDefault(); const target=event.currentTarget as HTMLElement; target.setPointerCapture(event.pointerId);
    const move=(e:PointerEvent)=>this.setSidebarWidth(e.clientX);
    const end=()=>{target.removeEventListener('pointermove',move);target.removeEventListener('pointerup',end);target.removeEventListener('pointercancel',end);};
    target.addEventListener('pointermove',move);target.addEventListener('pointerup',end);target.addEventListener('pointercancel',end);
  }
  resizeSidebarKey(event: KeyboardEvent) { if(event.key==='ArrowLeft'||event.key==='ArrowRight'){event.preventDefault();this.setSidebarWidth(this.sidebarWidth()+(event.key==='ArrowLeft'?-20:20));} }
  setSidebarWidth(width:number) { this.sidebarWidth.set(Math.max(220,Math.min(width,620,window.innerWidth-100)));remember('sidebar.width',String(this.sidebarWidth())); }
  codeBrowser = inject(CodeBrowser);
  // Stable /open identity for loading the graph. Use filteredInspection for current metadata.
  inspection = signal<Inspection | null>(null);
  inspectionError = signal('');
  graphRequested = signal(locationView()==='graph'||locationView()==='types');
  readonly graphVisible = computed(() => this.graphRequested() && ['dimension', 'metric'].includes(this.inspection()?.kind || ''));
  setGraphView(enabled: boolean) { this.changeMode(enabled ? 'graph' : 'description'); }
  objectUrl = signal('');
  inspectionPath = signal('');
  catalog = signal<Entry[]|null>(null);
  choices = signal(false);
  preview = signal<Preview | null>(null);
  result = signal<Result | null>(null);
  values: Record<string, string> = {};
  error = signal('');
  copied = signal(false);
  private copyTimer?: ReturnType<typeof setTimeout>;
  loading = signal(true);
  running = signal(false);
  sqlVisible = signal(false);
  maxRows = signal(500);
  canRefreshConnection = signal(false);
  refreshing = signal(false);
  connectionStatus = signal('');
  connectionError = signal('');
  private controller?: AbortController;
  private generation = 0;
  private popstate = () => { if(this.restoreSessionLocation())return;this.selectedView.set(locationView()); if(this.graphVisible() && this.graph?.restoreLocation()) { this.codeBrowser.visible.set(false); return; } void this.openLocation(); };
  readonly title = computed(() => this.inspectionPath()
    ? this.inspection()?.name || this.inspectionPath().split('.').at(-1) || ''
    : this.preview()?.title.replace(/^(queries|dimensions|metrics|base|tables|types)\./, '') || 'Исследуйте dimensions и метрики');
  readonly sql = computed(() => this.result()?.executedSql || this.preview()?.sql || '');
  readonly signature = computed(() => this.preview()?.configuration?.signature || (this.inspection()?.kind === 'function' ? this.inspection() : null));
  readonly sqlLines = computed(() => this.sql().split('\n'));
  constructor(private api: Api) {
    effect(() => {
      const document = this.inspection(), context = this.objectUrl();
      untracked(() => { if(document) void this.explorer.load(document,context).catch(()=>{}); else if(!/^\/(m|c|metric)\//.test(location.pathname)) this.explorer.clear(); });
    });
    this.codeBrowser.onNavigate = url => this.navigate(url);
    this.codeBrowser.onOpen = file => {
      this.selectedView.set('code');
      const url=new URL(location.href); if(!/^\/(m|c|metric)\//.test(url.pathname)) url.pathname='/code'; if(url.searchParams.get('view')!=='code') url.searchParams.set('returnView',url.searchParams.get('view')||'description'); url.searchParams.set('view','code');
      if(file) { url.searchParams.set('file',file.path); url.searchParams.set('line',String(file.line)); url.searchParams.set('column',String(file.column)); }
      url.searchParams.set('inspect','1');
      if(url.href!==location.href) history.pushState({},'',url.pathname+url.search);
    };
    this.codeBrowser.onClose = () => { const view=new URL(location.href).searchParams.get('returnView'); this.changeMode(view==='graph'||view==='types'||view==='data'?view:'description'); };
    window.addEventListener('popstate', this.popstate);
    void this.initialize();
  }
  ngOnDestroy() { window.removeEventListener('popstate', this.popstate); this.controller?.abort(); clearTimeout(this.copyTimer); }
  async initialize() {
    try {
      const session = await this.api.session();
      this.maxRows.set(session.maxRows || 500);
      this.canRefreshConnection.set(session.canRefreshConnection === true);
      await this.openLocation();
    } catch (error) { this.error.set(this.message(error)); this.loading.set(false); }
  }
  message(error: unknown) { return error instanceof Error ? error.message : 'Не удалось загрузить данные'; }
  openSourceFile() {
    const document = this.filteredInspection() || this.preview()?.inspection;
    const source = document && inspectionSource(document, this.explorer.formulaView());
    const definition = document?.definition;
    this.codeBrowser.open(source?.path || definition?.path || this.preview()?.selector.path, source?.focusLine || definition?.line || 1);
  }
  private restoreSessionLocation(force=false):boolean {
    if(locationView()==='data' || this.selectedView()==='data')return false;
    if(!this.inspection() || !force && !this.explorer.matchesLocation())return false;
    const view=locationView();this.selectedView.set(view);
    this.graphKind.set(view==='types'?'types':'graph');this.graphRequested.set(view==='graph'||view==='types');
    if(view==='code') {
      const params=new URLSearchParams(location.search),def=this.filteredInspection()?.definition;
      this.codeBrowser.open(params.get('file')||def?.path,Number(params.get('line'))||def?.line||1,Number(params.get('column'))||1,false);
      return true;
    }
    this.codeBrowser.visible.set(false);
    if(this.graphVisible())return this.graph?.restoreLocation() || false;
    return true;
  }
  private restoreCodeLocation() {
    const params=new URLSearchParams(location.search),def=this.filteredInspection()?.definition;
    if(params.get('view')==='code' && (params.get('file') || def)) {
      this.codeBrowser.open(params.get('file')||def?.path,Number(params.get('line'))||def?.line||1,Number(params.get('column'))||1,false);
    }
  }
  navigate(url: string) { this.codeBrowser.visible.set(false); if(new URL(url,location.origin).href!==location.href) history.pushState({}, '', url); this.selectedView.set(locationView()); window.scrollTo(0, 0); if(this.mode()!=='data' && this.graphVisible() && this.graph?.restoreLocation()) return; void this.openLocation(); }
  async openLocation() {
    this.selectedView.set(locationView());
    if(location.pathname !== '/code') { this.codeBrowser.visible.set(false); this.codeBrowser.selected.set(null); }
    const routeView=new URLSearchParams(location.search).get('view');
    this.graphKind.set(routeView==='types'?'types':'graph');
    this.graphRequested.set(routeView === 'graph' || routeView === 'types');
    const oldContext=location.pathname.startsWith('/q/');
    const metric=location.pathname.startsWith('/metric/');
    const expression=location.pathname.startsWith('/c/') || metric;
    const modelPath = location.pathname.match(/^\/m\/([^/]+)$/)?.[1];
    this.controller?.abort();
    const generation = ++this.generation;
    this.result.set(null); this.error.set(''); this.copied.set(false); this.running.set(false);
    this.inspection.set(null); this.explorer.clear(); this.inspectionError.set(''); this.inspectionPath.set('');
    this.objectUrl.set(expression ? location.pathname : '');
    this.preview.set(null); this.values = {}; this.sqlVisible.set(false);
    this.catalog.set(null); this.choices.set(false);
    if (location.pathname === '/code') { const params=new URLSearchParams(location.search);this.codeBrowser.open(params.get('file')||params.get('path')||undefined,Number(params.get('line'))||1,1,false); }
    if(oldContext){this.error.set('Сохранённые ссылки больше не поддерживаются. Создайте актуальную ссылку в редакторе.');this.loading.set(false);return;}
    if (!expression && !modelPath && location.pathname!=='/') { this.loading.set(false); return; }
    const controller = new AbortController(); this.controller = controller;
    this.loading.set(true);
    try {
      let selector=selectorFromUrl(location.href);
      if(metric || location.pathname==='/') {
        if(!metric)void this.codeBrowser.refreshFiles();
        const entries=await this.api.request<Entry[]>('/explorer/catalog',undefined,controller.signal);
        if(generation!==this.generation)return;
        if(!metric){ this.catalog.set(entries);return; }
        const matches=resolveMetric(location.pathname,entries);
        if(!matches.length)throw new Error('Метрика не найдена. Откройте каталог проекта.');
        if(matches.length>1){
          this.selectedView.set('description'); this.graphRequested.set(false);
          this.choices.set(true); this.catalog.set(matches); return;
        }
        selector={saved:matches[0].saved};
      }
      const title=selector.saved ? selector.saved.namespace+'.'+selector.saved.name : selector.path || '';
      this.inspectionPath.set(title);
      if(!selector.path?.endsWith('.lua')) {
        const description=await this.explorer.open(location.pathname,controller.signal,metric?selector.saved:undefined);
        if(generation!==this.generation)return;
        this.objectUrl.set(metric?location.pathname:objectAddress(selector));
        this.inspection.set(description);
        setActiveGeneration(description.generation);
        if(routeView!=='data' || !description.saved)return;
        selector={saved:description.saved};
      } else if(this.mode()!=='data')return;
      const compiled=await this.api.request<Preview>('/compile',{selector,arguments:selector.arguments},controller.signal);
      if(generation!==this.generation)return;
      if(this.inspection()?.generation && this.inspection()!.generation!==compiled.generation)
        throw new Error('Модель изменилась. Откройте данные заново.');
      this.preview.set(compiled);
      if(!compiled.parameters.length)await this.run();
    } catch (error) { if (generation === this.generation) this.error.set(this.message(error)); }
    finally { if (generation === this.generation) {
      this.loading.set(false);
      this.restoreCodeLocation();
    } }
  }
  async configure(configuration:{arguments:Record<string,any>}) {
    const url=new URL(location.href);
    url.searchParams.set('arguments',JSON.stringify(configuration.arguments));
    url.searchParams.delete('inspect');
    history.pushState({},'',url.pathname+url.search);
    await this.openLocation();
  }
  home() { history.pushState({}, '', '/'); void this.openLocation(); }
  async refreshConnection() {
    if (!this.canRefreshConnection() || this.refreshing()) return;
    this.refreshing.set(true);
    this.connectionStatus.set('');
    this.connectionError.set('');
    try {
      await this.api.request('/connection/refresh', {});
      this.connectionStatus.set('Клиент обновлён. Доступ к БД проверится при следующем запросе.');
    } catch (error) {
      this.connectionError.set(this.message(error));
    } finally {
      this.refreshing.set(false);
    }
  }
  async run(limit?: number) {
    const preview = this.preview(); if (!preview || this.running()) return;
    this.connectionStatus.set('');
    this.connectionError.set('');
    this.error.set(''); this.copied.set(false);
    if(limit===undefined)this.result.set(null);
    this.running.set(true);
    const controller = new AbortController(); this.controller = controller;
    try {
      const result = await this.api.request<Result>('/execute', {
        limit, parameters: this.values, selector:preview.selector, arguments:preview.configuration?.arguments, generation:preview.generation,
      }, controller.signal);
      if (controller.signal.aborted) return;
      this.result.set(result);
    } catch (error) {
      if (!controller.signal.aborted) {
        this.result.set(null);
        this.error.set(this.message(error));
      }
    } finally { if (this.controller === controller) this.running.set(false); }
  }
  cancel() { this.controller?.abort(); this.running.set(false);  }
  async copySql() {
    try {
      await navigator.clipboard.writeText(this.sql());
      this.copied.set(true);
      clearTimeout(this.copyTimer);
      this.copyTimer = setTimeout(() => this.copied.set(false), 2000);
    } catch { this.error.set('Не удалось скопировать SQL. Выделите текст вручную.'); this.sqlVisible.set(true); }
  }
}
