import { selectorFromUrl } from '../../shared/address';
import { Injectable, computed, inject, signal, effect, untracked } from '@angular/core';
import { Api, type CatalogItem } from './api';
import type { Inspection, InspectionLink, RelatedModel, NamespaceCatalog, NamespaceExport } from '../../shared/inspection';
import type { GraphData, GraphNode, GraphEdge, ExplorerView, ExplorerScope, ExplorerSession, ExplorerResource, Resolution, ViewOptions, Navigation, ExplorerWireView, ExplorerCompactViewResult, ExplorerCompactOpened } from '../../shared/explorer';

export const sourcePath = (path = '') => path.replace(/^.*?(?=lua\/)/, '').replace(/^\.\//, '');

@Injectable({ providedIn: 'root' })
export class ExplorerState {
  private api = inject(Api);
  data = signal<GraphData | null>(null);
  typeData = signal<GraphData | null>(null);
  focus = signal('');
  graphFiles = signal(new Set<string>());
  graphScope = signal<ViewOptions|null>(null);
  prepared = signal<ExplorerView|null>(null);
  private catalogNavigation = signal<Navigation|null>(null);
  readonly navigation = computed(()=>this.scope()?.navigation || this.catalogNavigation());
  private scope = signal<ExplorerScope|null>(null);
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
  private session?: ExplorerSession;
  private sessionAddress?: {selector:ReturnType<ExplorerState['selector']>;documentUrl:string};
  private resourceVersion = '';
  private resourceNamespaces:NamespaceCatalog[] = [];
  private resourcePending?:Promise<ExplorerResource>;
  private dictionaryId = '';
  private rows:(GraphNode|GraphEdge)[]=[];
  private navigationId = '';
  private wantedNavigationId = '';
  private navigationCache=new Map<string,Navigation>();
  private navigationPending=new Map<string,Promise<void>>();
  private viewRequest?: AbortController;
  private viewGeneration = 0;
  private generation = 0;
  constructor() {
    effect(()=>{this.namespaceOrder();this.disabled();untracked(()=>{
      if(!this.session && this.namespaces().length && !/^\/(m|q)\//.test(location.pathname))void this.loadNavigation().catch(()=>{});
      if(this.session && !this.graphScope() && !this.loading())void this.prepare({...this.initialOptions(),focus:this.focus(),context:this.contextId()}).catch(error=>{if(error?.name!=='AbortError')this.error.set(String(error));});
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
  async loadNavigation(expectedId='') {
    const order=this.namespaceOrder(),key=JSON.stringify([this.resourceVersion,order]);
    const pending=this.navigationPending.get(key);if(pending)return pending;
    const request=this.api.request<Navigation>('/explorer/navigation',{order}).then(navigation=>{
      if(navigation.id)this.cacheNavigation(navigation.id,navigation);
      if(JSON.stringify(order)===JSON.stringify(this.namespaceOrder()) && (!expectedId || navigation.id===expectedId)) {
        this.catalogNavigation.set(navigation);this.navigationId=navigation.id || '';
      }
    }).finally(()=>this.navigationPending.delete(key));
    this.navigationPending.set(key,request);return request;
  }
  private cacheNavigation(id:string,navigation:Navigation) {
    if(this.navigationCache.size>=32)this.navigationCache.clear();this.navigationCache.set(id,navigation);
    if(!this.wantedNavigationId || this.wantedNavigationId===id){this.navigationId=id;this.catalogNavigation.set(navigation);}
  }
  loadResource():Promise<ExplorerResource> {
    if(this.resourcePending)return this.resourcePending;
    const pending=this.api.request<ExplorerResource>('/explorer/resource?version='+encodeURIComponent(this.resourceVersion)+'&navigation='+encodeURIComponent(this.navigationId)+'&order='+encodeURIComponent(JSON.stringify(this.savedNamespaceOrder()))).then(resource=>{this.installResource(resource);return resource;});
    this.resourcePending=pending;
    void pending.finally(()=>{if(this.resourcePending===pending)this.resourcePending=undefined;}).catch(()=>{});
    return pending;
  }
  installResource(resource:ExplorerResource) {if(resource.navigation && resource.navigationId)this.cacheNavigation(resource.navigationId,resource.navigation);this.resourceVersion=resource.version;if(resource.namespaces)this.resourceNamespaces=resource.namespaces;this.namespaces.set(this.resourceNamespaces);}
  showCatalog(items: CatalogItem[], namespaces:NamespaceCatalog[] = []) {
    if(namespaces.length) { this.namespaces.set(namespaces);void this.loadNavigation().catch(()=>{});return; }
    const spaces=new Map<string,NamespaceCatalog>();
    for(const item of items) for(const exp of item.exports || []) {
      const ns=spaces.get(exp.namespace) || {name:exp.namespace,exports:[]};
      if(!ns.exports.some(e=>e.name===exp.name)) ns.exports.push({...exp,path:exp.path || item.name});
      spaces.set(ns.name,ns);
    }
    this.namespaces.set([...spaces.values()]);
  }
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
  clear() { this.graphScope.set(null);this.prepared.set(null);this.scope.set(null);this.session=undefined;this.sessionAddress=undefined;this.namespaces.set([]);this.typeData.set(null);this.graphFiles.set(new Set());++this.generation;++this.viewGeneration;this.viewRequest?.abort();this.error.set('');this.document=undefined;this.pending=undefined;this.data.set(null);this.selection.set(null);this.focus.set('');this.loading.set(false); }
  private selector(url=location.href) {
    return selectorFromUrl(url);
  }
  rootAddress(){return this.sessionAddress?.documentUrl;}
  matchesLocation(url=location.href):boolean {return !!this.session && JSON.stringify(this.selector(url))===JSON.stringify(this.sessionAddress?.selector);}
  initialOptions():ViewOptions {
    const params=new URL(location.href).searchParams,kind=params.get('view')==='types'?'types':'graph';
    const direction=params.get('direction');
    return {kind,direction:direction==='in'||direction==='out'||direction==='both'?direction:kind==='types'?'both':'out',
      depth:Math.max(1,Math.min(3,Number(params.get('depth'))||1)),technical:params.get('technical')==='1',query:''};
  }
  async open(objectUrl:string,signal:AbortSignal):Promise<Inspection> {
    const selector=this.selector();
    const address=new URL(location.href);address.searchParams.delete('view');address.searchParams.set('inspect','1');
    this.sessionAddress={selector,documentUrl:address.pathname+address.search};
    this.loading.set(true);this.error.set('');
    try {
      const opened=await this.openSession(signal,this.initialOptions());
      this.document=opened.document;
      this.key=JSON.stringify([selector,this.initialOptions()]);
      this.focus.set(opened.root);
      if(opened.view) {
        const view=this.installView(opened.view,this.initialOptions());
        this.selection.set(opened.document.kind==='metric'?view.connections.find(e=>e.source===view.root&&e.name===opened.document.name)||null:view.nodes.find(n=>n.id===view.root)||null);
        this.pending=Promise.resolve({root:view.root,nodes:view.nodes,edges:view.edges});
      }
      return opened.document;
    } finally {this.loading.set(false);}
  }
  load(document:Inspection,objectUrl:string,options=this.initialOptions()):Promise<GraphData> {
    const selector=this.selector(),key=JSON.stringify([selector,options]);
    if(this.document===document && this.key===key && this.pending)return this.pending;
    if(this.document===document && this.session) {
      this.key=key;this.pending=this.prepare({...options,focus:this.focus() || this.session.root}).then(view=>({root:view.root,nodes:view.nodes,edges:view.edges}));return this.pending;
    }
    return Promise.reject(new Error('Сначала откройте объект Explorer'));
  }
  private async openSession(signal:AbortSignal,options?:ViewOptions) {
    const opened=await this.api.request<ExplorerCompactOpened>('/explorer/open',{...this.sessionAddress!,compact:true,knownVersion:this.resourceVersion,knownNavigation:this.navigationId,
      options:options && {...options,order:this.savedNamespaceOrder() ?? (this.namespaces().length?this.namespaceOrder():undefined),disabled:[...this.disabled()]}},signal);
    signal.throwIfAborted();
    if(opened.version!==this.resourceVersion)await this.loadResource();
    signal.throwIfAborted();
    this.namespaces.set(this.resourceNamespaces);
    this.session={version:opened.version,session:opened.session,root:opened.root};this.scope.set(null);this.dictionaryId='';this.rows=[];
    return opened;
  }
  private installView(wire:ExplorerWireView,options:ViewOptions):ExplorerView {
    const dictionary=wire.dictionary;
    if(dictionary.id!==this.dictionaryId){this.dictionaryId=dictionary.id;this.rows=[];}
    if(dictionary.offset!==this.rows.length || dictionary.size!==dictionary.offset+dictionary.rows.length)throw new Error('Неполный справочник Explorer');
    this.rows.push(...dictionary.rows);
    const list=<T extends GraphNode|GraphEdge>(ids:number[])=>ids.map(id=>{const row=this.rows[id];if(!row)throw new Error('Неизвестный объект Explorer');return row as T;});
    const view:ExplorerView={...wire,nodes:list<GraphNode>(wire.nodes),edges:list<GraphEdge>(wire.edges),choices:list<GraphNode>(wire.choices),connections:list<GraphEdge>(wire.connections),containers:list<GraphNode>(wire.containers),
      groups:wire.groups.map(group=>({...group,metrics:list<GraphEdge>(group.metrics)})),
      namespaceMetrics:Object.fromEntries(Object.entries(wire.namespaceMetrics).map(([name,preview])=>[name,{visible:list<GraphEdge>(preview.visible),additions:list<GraphEdge>(preview.additions)}]))};
    this.wantedNavigationId=wire.navigationId;
    if(wire.navigation)this.cacheNavigation(wire.navigationId,wire.navigation);
    const navigation=this.navigationCache.get(wire.navigationId);
    if(navigation){this.navigationId=wire.navigationId;this.catalogNavigation.set(navigation);}
    else void this.loadNavigation(wire.navigationId).catch(()=>{});
    if(wire.scope)this.scope.set(wire.scope);
    if(this.graphScope())this.graphScope.set({...options,focus:view.focus,context:view.context});
    this.prepared.set(view);this.data.set({root:view.root,nodes:view.nodes,edges:view.edges});
    this.graphFiles.set(new Set(view.graphFiles));if(options.kind==='types')this.typeData.set({root:view.root,nodes:view.nodes,edges:view.edges});
    return view;
  }
  async prepare(options:ViewOptions):Promise<ExplorerView> {
    if(!this.session)throw new Error('Explorer не загружен');
    const generation=++this.viewGeneration;this.viewRequest?.abort();const request=this.viewRequest=new AbortController();
    const node=(id?:string)=>this.data()?.nodes.find(n=>n.id===id) || this.prepared()?.choices.find(n=>n.id===id);
    // Preserve the declaration/reference description before open replaces the generation.
    const anchor=(value?:GraphNode):InspectionLink|undefined=>value && {name:value.name,path:value.path,reference:value.reference,
      kind:value.kind,literal:value.literal,literalBase:value.literalBase,operator:value.operator,parts:value.parts,
      fieldNames:value.fieldNames,definition:value.definition};
    const rootFocus=!options.focus || options.focus===this.session.root;
    const rootContext=options.context===this.session.root;
    let requested={...options,focusLink:options.focusLink || (!rootFocus?anchor(node(options.focus)):undefined),
      contextLink:options.contextLink || (!rootContext?anchor(node(options.context)):undefined)};
    for(let attempt=0;attempt<2;attempt++) {
      const view=await this.api.request<ExplorerCompactViewResult>('/explorer/view',{...this.session,compact:true,knownScope:this.scope()?.id,dictionaryId:this.dictionaryId,knownRows:this.rows.length,knownNavigation:this.navigationId,
        options:{...requested,order:this.namespaces().length?this.namespaceOrder():undefined,disabled:[...this.disabled()]}},request.signal);
      if(generation!==this.viewGeneration)throw new Error('Запрос отменён');
      if(!('dictionary' in view)){
        await this.openSession(request.signal);
        if(rootFocus)requested={...requested,focus:this.session!.root,focusLink:undefined};
        if(rootContext)requested={...requested,context:this.session!.root,contextLink:undefined};
        continue;
      }
      return this.installView(view,options);
    }throw new Error('Модель изменилась. Повторите запрос.');
  }
  filter(document:Inspection):Inspection { const scoped=this.scope()?.document;return scoped?{...scoped,name:document.name}:document; }
}
