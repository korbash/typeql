import { selectorFromUrl } from '../../shared/address';
import { Injectable, computed, inject, signal, effect, untracked } from '@angular/core';
import { Api } from './api';
import type { Inspection, InspectionLink, RelatedModel, NamespaceCatalog, NamespaceExport } from '../../shared/inspection';
import type { GraphData, GraphNode, GraphEdge, ExplorerView, ExplorerResource, Resolution, ViewOptions, ExplorerOpened } from '../../shared/explorer';

export const sourcePath = (path = '') => path.replace(/^.*?(?=lua\/)/, '').replace(/^\.\//, '');

function formulaViewFromUrl(url: string): ViewOptions['formulaView'] {
  const address = new URL(url, location.origin);
  if (!/^\/(c|m|metric)\//.test(address.pathname)) return undefined;
  const view = address.searchParams.get('formulaView');
  return view === 'expanded' || view === 'source' ? view : 'compact';
}

@Injectable({ providedIn: 'root' })
export class ExplorerState {
  private api = inject(Api);
  data = signal<GraphData | null>(null);
  typeData = signal<GraphData | null>(null);
  focus = signal('');
  graphFiles = signal(new Set<string>());
  graphScope = signal<ViewOptions|null>(null);
  formulaView = signal<ViewOptions['formulaView']>(undefined);
  private session = signal<ExplorerOpened|null>(null);
  readonly prepared = computed(()=>this.session()?.view ?? null);
  private scope = computed(()=>this.prepared()?.scope ?? null);
  // A filter refresh can move the declaration even when the saved cell is unchanged.
  readonly currentDocument = computed(() => {
    const opened = this.session();
    if (!opened || this.error()) return null;
    const scoped = this.scope()?.document;
    return scoped ? { ...scoped, name: opened.document.name } : opened.document;
  });
  readonly navigation = computed(()=>this.scope()?.navigation ?? null);
  graphNamespaceMetrics = computed(()=>new Map(Object.entries(this.prepared()?.namespaceMetrics || {})));
  selection = signal<GraphNode | GraphEdge | null>(null);
  disabled = signal(new Set<string>());
  namespaces = signal<NamespaceCatalog[]>([]);
  private namespaceColors = computed(() => {
    const palette=['#287bb5','#9361b5','#29866b','#b57824','#bd527b','#367f8f','#a45d45','#6465b8','#657c2b','#b3464f','#49736b','#806344'];
    return new Map(this.namespaces().map(ns=>ns.name).sort().map((name,index)=>
      [name,palette[index] || `hsl(${(index*137.508)%360} 48% 40%)`]));
  });
  namespaceColor(name:string) { return this.namespaceColors().get(name) || '#7c91a6'; }
  private savedNamespaceOrder = signal<string[] | null>(null);
  readonly namespaceOrder = computed(() => {
    const available=new Set(this.namespaces().map(n=>n.name));
    return [...new Set(this.savedNamespaceOrder() ?? available)].filter(name=>available.has(name));
  },{equal:(a,b)=>a.length===b.length && a.every((name,index)=>name===b[index])});
  loading = signal(false);
  error = signal('');
  private document?: Inspection;
  private key = '';
  private pending?: Promise<GraphData>;
  private sessionAddress?: {selector:ReturnType<ExplorerState['selector']>;documentUrl:string};
  private viewRequest?: AbortController;
  private viewGeneration = 0;
  private generation = 0;
  constructor() {
    effect(()=>{this.namespaceOrder();this.disabled();untracked(()=>{
      if(this.session() && !this.graphScope() && !this.loading())void this.prepare({...this.initialOptions(),focus:this.focus(),context:this.contextId()}).catch(()=>{});
    });});
    try {
      const saved=JSON.parse(localStorage.getItem('typeql.namespaceOrder') || 'null');
      if (Array.isArray(saved)) this.savedNamespaceOrder.set(saved.filter(n=>typeof n==='string'));
    } catch { /* Storage is optional. */ }
    try {
      const saved = JSON.parse(localStorage.getItem('typeql.graph.disabledFiles') || '[]');
      if (Array.isArray(saved)) this.disabled.set(new Set(saved.filter(x => typeof x === 'string').map(sourcePath)));
    } catch { /* Storage is optional. */ }
  }
  readonly selectedMetric = computed(() => { const item = this.selection(); return item && 'source' in item ? item as GraphEdge : null; });
  readonly contextId = computed(() => this.selectedMetric()?.target || this.focus());
  readonly context = computed(() => this.data()?.nodes.find(n => n.id === this.contextId()));
  readonly counts = computed(() => new Map(Object.entries(this.prepared()?.counts || {})));
  readonly files = computed(() => this.prepared()?.files || []);
  readonly connections = computed(() => this.prepared()?.connections || []);
  readonly incoming = computed(() => this.connections().filter(e => e.target === this.contextId()));
  readonly outgoing = computed(() => this.connections().filter(e => e.source === this.contextId()));
  readonly containers = computed(() => this.prepared()?.containers || []);
  private typeId(link:InspectionLink) {
    const index=this.scope()?.identities || {};
    return (link.path && index['path:'+link.path]) || (link.reference && index['ref:'+link.reference]) || ('id' in link && index['id:'+link.id]) || undefined;
  }
  resolveType(link: InspectionLink):Resolution {
    const id=this.typeId(link);
    return id && this.scope()?.resolutions[id] || {known:false,conflict:false,candidates:[]};
  }
  typeDeclarations(link: InspectionLink) { const id=this.typeId(link);return id && this.scope()?.declarations[id] || []; }
  private installResource(resource:ExplorerResource) { this.namespaces.set(resource.namespaces ?? []); }
  setNamespaces(names: string[], enabled: boolean) {
    const order=this.namespaceOrder().filter(n=>enabled || !names.includes(n));
    if(enabled) for(const name of names) if(!order.includes(name)) order.push(name);
    this.saveNamespaceOrder(order);
  }
  selectSemanticNamespaces() {
    this.saveNamespaceOrder(this.namespaces().filter(ns=>ns.layer==='semantic').map(ns=>ns.name));
  }
  moveNamespace(name: string, delta: number) {
    const order=[...this.namespaceOrder()], index=order.indexOf(name), target=index+delta;
    if(index<0 || target<0 || target>=order.length) return;
    [order[index],order[target]]=[order[target],order[index]];this.saveNamespaceOrder(order);
  }
  private saveNamespaceOrder(order:string[]) {
    this.savedNamespaceOrder.set(order);
    try { localStorage.setItem('typeql.namespaceOrder',JSON.stringify(order)); } catch { /* Storage is optional. */ }
  }
  setFiles(files: string[], enabled: boolean) {
    const next = new Set(this.disabled());
    for (const file of files) enabled ? next.delete(sourcePath(file)) : next.add(sourcePath(file));
    this.disabled.set(next);
    try { localStorage.setItem('typeql.graph.disabledFiles', JSON.stringify([...next])); } catch { /* Storage is optional. */ }
  }
  clear() { this.graphScope.set(null);this.session.set(null);this.sessionAddress=undefined;this.namespaces.set([]);this.typeData.set(null);this.graphFiles.set(new Set());++this.generation;++this.viewGeneration;this.viewRequest?.abort();this.error.set('');this.document=undefined;this.pending=undefined;this.data.set(null);this.selection.set(null);this.focus.set('');this.loading.set(false); }
  private resolved?: {path:string; saved:NonNullable<ReturnType<typeof selectorFromUrl>['saved']>};
  private selector(url=location.href) {
    const path=new URL(url,location.origin).pathname;
    if(this.resolved?.path===path)return {saved:this.resolved.saved};
    return selectorFromUrl(url);
  }
  rootAddress(){return this.sessionAddress?.documentUrl;}
  matchesLocation(url=location.href):boolean {
    if (!this.session()) return false;
    try {
      return this.formulaView() === formulaViewFromUrl(url)
        && JSON.stringify(this.selector(url)) === JSON.stringify(this.sessionAddress?.selector);
    } catch {
      // Let openLocation clear the previous document and report the invalid address.
      return false;
    }
  }
  initialOptions():ViewOptions {
    const params=new URL(location.href).searchParams,kind=params.get('view')==='types'?'types':'graph';
    const direction=params.get('direction');
    return {kind,formulaView:this.formulaView(),direction:direction==='in'||direction==='out'||direction==='both'?direction:kind==='types'?'both':'out',
      depth:Math.max(1,Math.min(3,Number(params.get('depth'))||1)),technical:params.get('technical')==='1',query:''};
  }
  async open(objectUrl:string,signal:AbortSignal,saved?:ReturnType<typeof selectorFromUrl>['saved']):Promise<Inspection> {
    this.resolved=saved?{path:objectUrl,saved}:undefined;
    const selector=this.selector();
    this.formulaView.set(formulaViewFromUrl(location.href));
    const address=new URL(location.href);address.searchParams.delete('view');address.searchParams.set('inspect','1');
    this.sessionAddress={selector,documentUrl:address.pathname+address.search};
    const generation=++this.generation;
    ++this.viewGeneration;this.viewRequest?.abort();this.session.set(null);
    this.loading.set(true);this.error.set('');
    try {
      const opened=await this.openSession(signal,this.initialOptions());
      signal.throwIfAborted();if(generation!==this.generation)throw new DOMException('Запрос отменён','AbortError');
      this.installResource(opened.resource);this.session.set(opened);
      this.document=opened.document;
      this.key=JSON.stringify([selector,this.initialOptions()]);
      this.focus.set(opened.root);
      if(opened.view) {
        const view=this.installView(opened.view,this.initialOptions());
        this.selection.set(opened.document.kind==='metric'?view.connections.find(e=>e.source===view.root&&e.name===opened.document.name)||null:view.nodes.find(n=>n.id===view.root)||null);
        this.pending=Promise.resolve({root:view.root,nodes:view.nodes,edges:view.edges});
      }
      return opened.document;
    } finally {if(generation===this.generation)this.loading.set(false);}
  }
  load(document:Inspection,objectUrl:string,options=this.initialOptions()):Promise<GraphData> {
    const selector=this.selector(),key=JSON.stringify([selector,options]);
    if(this.document===document && this.key===key && this.pending)return this.pending;
    const session=this.session();
    if(this.document===document && session) {
      this.key=key;this.pending=this.prepare({...options,focus:this.focus() || session.root}).then(view=>({root:view.root,nodes:view.nodes,edges:view.edges}));return this.pending;
    }
    return Promise.reject(new Error('Сначала откройте объект Explorer'));
  }
  private async openSession(signal:AbortSignal,options?:ViewOptions) {
    const opened=await this.api.request<ExplorerOpened>('/explorer/open',{...this.sessionAddress!,options:options && {...options,order:this.savedNamespaceOrder() ?? (this.namespaces().length?this.namespaceOrder():undefined),disabled:[...this.disabled()]}},signal);
    signal.throwIfAborted();
    return opened;
  }
  private installView(view:ExplorerView,options:ViewOptions):ExplorerView {
    if(this.graphScope())this.graphScope.set({...options,focus:view.focus,context:view.context});
    this.data.set({root:view.root,nodes:view.nodes,edges:view.edges});
    this.graphFiles.set(new Set(view.graphFiles));if(options.kind==='types')this.typeData.set({root:view.root,nodes:view.nodes,edges:view.edges});
    return view;
  }
  async prepare(options:ViewOptions):Promise<ExplorerView> {
    const session=this.session();
    if(!session)throw new Error('Explorer не загружен');
    const generation=++this.viewGeneration;this.viewRequest?.abort();const request=this.viewRequest=new AbortController();
    const node=(id?:string)=>this.data()?.nodes.find(n=>n.id===id) || this.prepared()?.choices.find(n=>n.id===id);
    // Preserve the declaration/reference description before open replaces the generation.
    const anchor=(value?:GraphNode):InspectionLink|undefined=>value && {name:value.name,path:value.path,reference:value.reference,
      kind:value.kind,literal:value.literal,literalBase:value.literalBase,operator:value.operator,parts:value.parts,
      fieldNames:value.fieldNames,definition:value.definition};
    const rootFocus=!options.focus || options.focus===session.root;
    const rootContext=options.context===session.root;
    let requested={...options,formulaView:this.formulaView(),focusLink:options.focusLink || (!rootFocus?anchor(node(options.focus)):undefined),
      contextLink:options.contextLink || (!rootContext?anchor(node(options.context)):undefined)};
    try {
      const opened=await this.api.request<ExplorerOpened>('/explorer/view',{...this.sessionAddress!,options:{...requested,order:this.namespaces().length?this.namespaceOrder():undefined,disabled:[...this.disabled()]}},request.signal);
      request.signal.throwIfAborted();if(generation!==this.viewGeneration)throw new DOMException('Запрос отменён','AbortError');
      if(!opened.view)throw new Error('Explorer не вернул представление');
      this.installResource(opened.resource);this.session.set(opened);this.error.set('');
      return this.installView(opened.view,options);
    } catch (error) {
      if (!request.signal.aborted && generation === this.viewGeneration) {
        this.error.set(error instanceof Error ? error.message : 'Не удалось обновить описание');
      }
      throw error;
    }
  }
}
