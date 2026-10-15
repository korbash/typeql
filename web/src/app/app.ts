import { objectAddress, selectorFromUrl, setActiveGeneration } from '../../shared/address';
import { namespaceHint } from './namespace-resolution';
import { groupingColumns, groupingType } from '../../shared/grouping';
import { Component, inject, computed, signal, OnDestroy, effect, untracked, ViewChild, viewChild } from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { FormsModule } from '@angular/forms';
import { AgGridAngular } from 'ag-grid-angular';
import { AllCommunityModule, ModuleRegistry, themeQuartz } from 'ag-grid-community';
import type { ColDef, SizeColumnsToFitGridStrategy, ValueFormatterParams } from 'ag-grid-community';
import { Api } from './api';
import type { Preview, CatalogItem, Result, Parameter } from './api';
import { ChartComponent } from './chart';
import { InspectionCard } from './inspection-card';
import { RelationshipGraph } from './relationship-graph';
import type { Definition, Inspection, NamespaceCatalog } from '../../shared/inspection';
import { CodePanel } from './code-panel';
import { CodeBrowser } from './code-browser';
import { ExplorerState, sourcePath } from './explorer-state';
import { ExplorerSidebar } from './explorer-sidebar';
import { ConfigurationForm } from './configuration-form';

ModuleRegistry.registerModules([AllCommunityModule]);
type ExplorerView = 'description'|'graph'|'types'|'code';
const locationView = (): ExplorerView => {
  const view=new URLSearchParams(location.search).get('view');
  return location.pathname==='/code' ? 'code' : view==='graph'||view==='types'||view==='code' ? view : 'description';
};
const numeric = (type: string) => /Integer|Float|Decimal|Number|BigInteger/.test(type);

@Component({
  selector: 'app-root', standalone: true,
  imports: [NgTemplateOutlet, FormsModule, AgGridAngular, ChartComponent, InspectionCard, RelationshipGraph, ConfigurationForm, CodePanel, ExplorerSidebar],
  templateUrl: './app.html',
})
export class AppComponent implements OnDestroy {
  explorer = inject(ExplorerState);
  @ViewChild(RelationshipGraph) graph?: RelationshipGraph;
  readonly toolbarGraph = viewChild(RelationshipGraph);
  sidebarWidth = signal(Number(localStorage.getItem('typeql.sidebar.width')) || 300);
  sidebarCollapsed = signal(localStorage.getItem('typeql.sidebar.collapsed') === 'true');
  // Navigation selects the view immediately; fetching its content is independent.
  selectedView = signal<ExplorerView>(locationView());
  readonly mode = computed(() => this.codeBrowser.visible() ? 'code' : this.selectedView());
  graphPrepared = signal<Inspection|null>(null);
  readonly preparing = computed(() => {
    if(this.loading()) return true;
    // Descriptions can render while Explorer indices warm in the background.
    if(this.mode()==='description')return false;
    if(this.codeBrowser.filesLoading())return true;
    if(this.inspection() && (this.explorer.loading() || (!this.explorer.data() && !this.explorer.error()))) return true;
    if(this.mode()==='code') return this.codeBrowser.visible() && this.codeBrowser.loading();
    return (this.mode()==='graph' || this.mode()==='types') && this.graphVisible() && this.graphPrepared()!==this.inspection();
  });
  readonly preparationLabel = computed(() => this.mode()==='code' ? 'Загрузка исходника…' : this.mode()==='types' ? 'Загрузка типов и подтипов…' : this.mode()==='graph' ? 'Загрузка графа связей…' : 'Подготовка описания…');
  readonly filteredInspection = computed(() => { const doc = this.inspection(); return doc ? this.explorer.filter(doc) : null; });
  graphKind = signal<'graph'|'types'>(locationView()==='types'?'types':'graph');
  readonly currentSources = computed(() => {
    if(this.codeBrowser.visible() && this.codeBrowser.selected()) { const f=this.codeBrowser.selected()!; return [{path:sourcePath(f.path),line:f.line}]; }
    const item=this.graphVisible() ? this.explorer.selection() : this.inspection();
    if(!item) return [];
    const dimension=this.graphVisible() ? !this.explorer.selectedMetric() : this.inspection()?.kind==='dimension';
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
  openDeclaration(def:Definition) { this.codeBrowser.open(def.path,def.line,this.codeBrowser.context(location.pathname)); }
  changeMode(mode: 'description'|'graph'|'types'|'code') {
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
    for(const key of ['file','line','column','codeContext','returnView']) url.searchParams.delete(key);
    if(mode==='types' && this.graphKind()!=='types') url.searchParams.set('direction','both');
    url.searchParams.set('inspect','1');
    if(this.inspection() && (mode!=='description' || this.explorer.matchesLocation(url.href))) {history.pushState({},'',url.pathname+url.search);this.restoreSessionLocation(true);}
    else this.navigate(url.pathname+url.search);
  }
  browse(item:CatalogItem) {
    const url=new URL('/m/'+encodeURIComponent(item.name),location.origin);
    url.searchParams.set('inspect','1');
    if(this.mode()!=='description') url.searchParams.set('view',this.mode());
    if(this.graphVisible()) for(const key of ['direction','depth','technical']) { const value=new URL(location.href).searchParams.get(key); if(value) url.searchParams.set(key,value); }
    this.navigate(url.pathname+url.search);
  }
  collapseSidebar() { this.sidebarCollapsed.update(v => !v); localStorage.setItem('typeql.sidebar.collapsed', String(this.sidebarCollapsed())); }
  resizeSidebar(event: PointerEvent) {
    event.preventDefault(); const target=event.currentTarget as HTMLElement; target.setPointerCapture(event.pointerId);
    const move=(e:PointerEvent)=>this.setSidebarWidth(e.clientX);
    const end=()=>{target.removeEventListener('pointermove',move);target.removeEventListener('pointerup',end);target.removeEventListener('pointercancel',end);};
    target.addEventListener('pointermove',move);target.addEventListener('pointerup',end);target.addEventListener('pointercancel',end);
  }
  resizeSidebarKey(event: KeyboardEvent) { if(event.key==='ArrowLeft'||event.key==='ArrowRight'){event.preventDefault();this.setSidebarWidth(this.sidebarWidth()+(event.key==='ArrowLeft'?-20:20));} }
  setSidebarWidth(width:number) { this.sidebarWidth.set(Math.max(220,Math.min(width,620,window.innerWidth-100)));localStorage.setItem('typeql.sidebar.width',String(this.sidebarWidth())); }
  codeBrowser = inject(CodeBrowser);
  catalog = signal<CatalogItem[]>([]);
  catalogNamespaces = signal<NamespaceCatalog[]>([]);
  inspection = signal<Inspection | null>(null);
  inspectionError = signal('');
  graphRequested = signal(locationView()==='graph'||locationView()==='types');
  readonly graphVisible = computed(() => this.graphRequested() && ['dimension', 'metric'].includes(this.inspection()?.kind || ''));
  setGraphView(enabled: boolean) { this.changeMode(enabled ? 'graph' : 'description'); }
  objectUrl = signal('');
  inspectionPath = signal('');
  preview = signal<Preview | null>(null);
  result = signal<Result | null>(null);
  values: Record<string, string> = {};
  error = signal('');
  copied = signal(false);
  private copyTimer?: ReturnType<typeof setTimeout>;
  loading = signal(true);
  running = signal(false);
  sqlVisible = signal(false);
  view = signal<'table' | 'chart'>('table');
  quickFilter = signal('');
  rowEnd = signal<'first' | 'last'>('first');
  rowCount = signal(50);
  chartX = 0;
  chartY = 1;
  chartType: 'bar' | 'line' = 'bar';
  private controller?: AbortController;
  private generation = 0;
  private popstate = () => { if(this.restoreSessionLocation())return;this.selectedView.set(locationView()); if(this.graphVisible() && this.graph?.restoreLocation()) { this.codeBrowser.visible.set(false); return; } void this.openLocation(); };
  readonly title = computed(() => this.inspectionPath()
    ? this.inspection()?.name || this.inspectionPath().split('.').at(-1) || ''
    : this.preview()?.title.replace(/^(queries|dimensions|metrics|base|tables|types)\./, '') || 'Исследуйте dimensions и метрики');
  readonly sql = computed(() => this.preview()?.sql || '');
  readonly signature = computed(() => this.preview()?.configuration?.signature || (this.inspection()?.kind === 'function' ? this.inspection() : null));
  readonly sqlLines = computed(() => this.sql().split('\n'));
  readonly visibleResult = computed(() => {
    const result = this.result();
    if (!result) return null;
    const terms = this.quickFilter().trim().toLocaleUpperCase().split(/\s+/).filter(Boolean);
    const matches = result.rows.filter(row => {
      const text = row.map(value => value == null ? '' : typeof value === 'object' ? JSON.stringify(value) : String(value)).join('\n').toLocaleUpperCase();
      return terms.every(term => text.includes(term));
    });
    const rows = this.rowEnd() === 'last' ? matches.slice(-this.rowCount()) : matches.slice(0, this.rowCount());
    return { ...result, rows, rowCount: rows.length };
  });
  setRowCount(value: number | null) {
    this.rowCount.set(typeof value === 'number' && Number.isFinite(value) ? Math.max(1, Math.min(2000, Math.floor(value))) : 50);
  }
  readonly grouping = computed(() => this.preview()?.grouping || this.inspection()?.grouping);
  readonly columns = computed<ColDef[]>(() => [...(this.grouping() ? [{ field: '__dimension', headerName: 'Размерность', headerTooltip: 'Множество, которому принадлежит строка', cellDataType: false as const }] : []), ...(this.result()?.columns || []).map<ColDef>((column, index) => ({
    hide: groupingColumns(this.grouping()).has(column.name),
    field: 'c' + index, headerName: column.displayName, headerTooltip: column.type,
    type: numeric(column.type) ? 'numericColumn' : undefined,
    cellDataType: false,
    valueFormatter: ({ value }: ValueFormatterParams) => value === null ? '—' : typeof value === 'object' ? JSON.stringify(value) : String(value ?? ''),
    tooltipValueGetter: params => params.value === null ? 'NULL — значение отсутствует' : String(params.value ?? ''),
  }))]);
  readonly rows = computed(() => (this.visibleResult()?.rows || []).map(row => ({ ...Object.fromEntries(row.map((value, i) => ['c' + i, value])), __dimension: groupingType(this.grouping(), this.result()?.columns || [], row) || 'Не определена' })));
  readonly measures = computed(() => (this.result()?.columns || []).map((column, index) => ({ ...column, index })).filter(c => numeric(c.type) && !groupingColumns(this.grouping()).has(c.name)));
  readonly theme = themeQuartz.withParams({
    accentColor: '#509ee3', backgroundColor: '#ffffff', foregroundColor: '#34465a',
    headerBackgroundColor: '#f8fafc', headerTextColor: '#526479', borderColor: '#e4eaf0',
    rowHoverColor: '#f1f7fd', fontFamily: 'Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif',
    fontSize: 13, headerFontSize: 12, headerFontWeight: 600, rowHeight: 42, headerHeight: 44,
    wrapperBorder: false, wrapperBorderRadius: 0, cellHorizontalPadding: 12,
  });
  readonly defaultColDef: ColDef = { sortable: true, resizable: true, minWidth: 29, width: 145, filter: false };

  // Keep the original initial fit (at least 145px), but allow manual resizing down to 29px.
  readonly autoSizeStrategy: SizeColumnsToFitGridStrategy = { type: 'fitGridWidth', defaultMinWidth: 145 };

  constructor(private api: Api) {
    effect(() => {
      const document = this.inspection(), context = this.objectUrl(), catalog=this.catalog(), namespaces=this.catalogNamespaces();
      untracked(() => { if(document) void this.explorer.load(document,context).catch(()=>{}); else { this.explorer.clear(); if(location.pathname==='/' || location.pathname==='/code') this.explorer.showCatalog(catalog,namespaces); } });
    });
    this.codeBrowser.onOpen = file => {
      this.selectedView.set('code');
      const url=new URL(location.href); if(!/^\/(m|e)\//.test(url.pathname)) url.pathname='/code'; if(url.searchParams.get('view')!=='code') url.searchParams.set('returnView',url.searchParams.get('view')||'description'); url.searchParams.set('view','code');
      if(file) { url.searchParams.set('file',file.path); url.searchParams.set('line',String(file.line)); url.searchParams.set('column',String(file.column)); if(file.context) url.searchParams.set('codeContext',file.context); else url.searchParams.delete('codeContext'); }
      url.searchParams.set('inspect','1');
      if(url.href!==location.href) history.pushState({},'',url.pathname+url.search);
    };
    this.codeBrowser.onClose = () => { const view=new URL(location.href).searchParams.get('returnView'); this.changeMode(view==='graph'||view==='types'?view:'description'); };
    window.addEventListener('popstate', this.popstate);
    void this.initialize();
  }
  ngOnDestroy() { window.removeEventListener('popstate', this.popstate); this.controller?.abort(); clearTimeout(this.copyTimer); }
  async initialize() {
    try {
      await this.api.session();
      const location=this.openLocation();
      const [catalog,resource]=await Promise.all([this.api.request<CatalogItem[]>('/catalog'),this.explorer.loadResource()]);
      this.explorer.installResource(resource);this.catalogNamespaces.set(resource.namespaces || []);this.catalog.set(catalog);
      await location;
    } catch (error) { this.error.set(this.message(error)); this.loading.set(false); }
  }
  message(error: unknown) { return error instanceof Error ? error.message : 'Не удалось загрузить данные'; }
  openSourceFile() {
    const document = this.inspection() || this.preview()?.inspection;
    const source = document?.usageCode || document?.sourceCode;
    const definition = document?.definition;
    this.codeBrowser.open(source?.path || definition?.path, source?.focusLine || definition?.line || 1, this.codeBrowser.context(this.objectUrl()));
  }
  private restoreSessionLocation(force=false):boolean {
    if(!this.inspection() || !force && !this.explorer.matchesLocation())return false;
    const view=locationView();this.selectedView.set(view);
    this.graphKind.set(view==='types'?'types':'graph');this.graphRequested.set(view==='graph'||view==='types');
    if(view==='code') {
      const params=new URLSearchParams(location.search),def=this.inspection()?.definition;
      this.codeBrowser.open(params.get('file')||def?.path,Number(params.get('line'))||def?.line||1,params.get('codeContext')||this.codeBrowser.context(location.href),Number(params.get('column'))||1,false);
      return true;
    }
    this.codeBrowser.visible.set(false);
    if(this.graphVisible())return this.graph?.restoreLocation() || false;
    return true;
  }
  private restoreCodeLocation() {
    const params=new URLSearchParams(location.search),def=this.inspection()?.definition;
    if(params.get('view')==='code' && (params.get('file') || def)) {
      this.codeBrowser.open(params.get('file')||def?.path,Number(params.get('line'))||def?.line||1,params.get('codeContext')||this.codeBrowser.context(location.href),Number(params.get('column'))||1,false);
    }
  }
  navigate(url: string) { const current=selectorFromUrl(location.href),target=new URL(url,location.origin),provider=current.provider || current.locator?.provider;if(provider && target.pathname.startsWith('/m/')){target.searchParams.set('editor',provider);url=target.pathname+target.search;} this.codeBrowser.visible.set(false); if(new URL(url,location.origin).href!==location.href) history.pushState({}, '', url); this.selectedView.set(locationView()); window.scrollTo(0, 0); if(this.graphVisible() && this.graph?.restoreLocation()) return; void this.openLocation(); }
  async openLocation() {
    this.selectedView.set(locationView());
    if(location.pathname !== '/code') { this.codeBrowser.visible.set(false); this.codeBrowser.selected.set(null); }
    const routeView=new URLSearchParams(location.search).get('view');
    this.graphKind.set(routeView==='types'?'types':'graph');
    this.graphRequested.set(routeView === 'graph' || routeView === 'types');
    const oldContext=location.pathname.startsWith('/q/');
    const expression=location.pathname.startsWith('/e/');
    const modelPath = location.pathname.match(/^\/m\/([^/]+)$/)?.[1];
    this.controller?.abort();
    const generation = ++this.generation;
    this.result.set(null); this.error.set(''); this.copied.set(false); this.running.set(false);
    this.inspection.set(null); this.inspectionError.set(''); this.inspectionPath.set('');
    this.objectUrl.set(expression ? location.pathname : '');
    this.preview.set(null); this.values = {}; this.view.set('table'); this.sqlVisible.set(false);
    if (location.pathname === '/code') { const params=new URLSearchParams(location.search);this.codeBrowser.open(params.get('file')||params.get('path')||undefined,Number(params.get('line'))||1,params.get('context')||undefined,1,false); }
    if(oldContext){this.error.set('Сохранённые ссылки больше не поддерживаются. Откройте актуальную модель из каталога или создайте ссылку в редакторе.');this.loading.set(false);return;}
    if (!expression && !modelPath) { this.loading.set(false); return; }
    const controller = new AbortController(); this.controller = controller;
    this.loading.set(true);
    try {
      const selector=selectorFromUrl(location.href);
      const title=selector.path || selector.locator?.uri || '';
      this.inspectionPath.set(title);
      const description=await this.explorer.open(location.pathname,controller.signal);
      if(generation!==this.generation)return;
      this.objectUrl.set(objectAddress({...selector,reference:undefined,member:undefined,dimension:undefined,component:undefined}));
      this.inspection.set(description);
      setActiveGeneration(description.generation);
      const params=new URLSearchParams(location.search);
      if(selector.dimension || selector.component || params.get('inspect')==='1' || ['graph','types','code'].includes(routeView || '') || selector.path?.startsWith('types.') || description.kind==='function' && !params.has('arguments') && !params.has('defaults') || description.unused)return;
      try {
        const args=params.get('arguments')?JSON.parse(params.get('arguments')!):undefined;
        const compiled=await this.api.request<Preview>('/compile',{selector,arguments:args},controller.signal);
        if(generation!==this.generation)return;
        this.preview.set(compiled);
        if(!compiled.parameters.length)await this.run();
      } catch(error){if(generation===this.generation)this.error.set(this.message(error));}
    } catch (error) { if (generation === this.generation) this.error.set(this.message(error)); }
    finally { if (generation === this.generation) {
      this.loading.set(false);
      this.restoreCodeLocation();
    } }
  }
  async choose(item:CatalogItem,defaults=false) { this.navigate('/m/'+encodeURIComponent(item.name)+(defaults?'?defaults=1':'')); }
  async configure(configuration:{arguments:Record<string,any>}) {
    this.cancel();this.result.set(null);this.error.set('');this.loading.set(true);
    try {
      const selector=selectorFromUrl(location.href);
      const compiled=await this.api.request<Preview>('/compile',{selector,...configuration});
      const url=new URL(location.href);url.searchParams.set('arguments',JSON.stringify(compiled.configuration?.arguments || configuration.arguments));url.searchParams.delete('inspect');
      history.pushState({},'',url.pathname+url.search);
      this.preview.set(compiled);
      this.objectUrl.set(objectAddress({...selector,arguments:compiled.configuration?.arguments || configuration.arguments,reference:undefined,member:undefined,dimension:undefined,component:undefined}));
      const description=await this.explorer.open(url.pathname, new AbortController().signal);
      this.inspection.set(description);setActiveGeneration(description.generation);
      if(!compiled.parameters.length)await this.run();
    } catch(error){this.error.set(this.message(error));}finally{this.loading.set(false);}
  }
  home() { history.pushState({}, '', '/'); void this.openLocation(); }
  async run() {
    const preview = this.preview(); if (!preview || this.running()) return;
    this.error.set(''); this.copied.set(false); this.result.set(null); this.running.set(true);
    this.quickFilter.set('');
    const controller = new AbortController(); this.controller = controller;
    try {
      const result = await this.api.request<Result>('/execute', {
        parameters: this.values, selector:preview.selector, arguments:preview.configuration?.arguments, generation:preview.generation,
      }, controller.signal);
      if (controller.signal.aborted) return;
      this.result.set(result);
      this.chartY = this.measures()[0]?.index ?? 0;
      this.chartX = result.columns.findIndex((_, i) => i !== this.chartY);
      if (this.chartX < 0) this.chartX = 0;
    } catch (error) {
      if (!controller.signal.aborted) this.error.set(this.message(error));
    } finally { if (this.controller === controller) this.running.set(false); }
  }
  cancel() { this.controller?.abort(); this.running.set(false);  }
  parameterType(p: Parameter) { return p.value_type === 'Number' && p.encoding !== 'json_array' ? 'number' : 'text'; }
  async copySql() {
    try {
      await navigator.clipboard.writeText(this.sql());
      this.copied.set(true);
      clearTimeout(this.copyTimer);
      this.copyTimer = setTimeout(() => this.copied.set(false), 2000);
    } catch { this.error.set('Не удалось скопировать SQL. Выделите текст вручную.'); this.sqlVisible.set(true); }
  }
}
