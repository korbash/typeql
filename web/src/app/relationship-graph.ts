import { AfterViewInit, Component, ElementRef, Input, NgZone, OnChanges, OnDestroy, TemplateRef, ViewChild, ViewEncapsulation, inject, output, signal, effect, untracked } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { TypeReference } from './type-reference';
import { createExplorer, type Frame, type Graph } from '@korbash/focus-layout';
import { routeEdges } from '@korbash/focus-layout/svg';
import type { Inspection } from '../../shared/inspection';
import { ExplorerState } from './explorer-state';
import { CodeBrowser } from './code-browser';
import { type GraphEdgeGroup, type GraphData, type GraphNode, type GraphEdge } from './relationship-data';

import { namespaceHint } from './namespace-resolution';

const ns = 'http://www.w3.org/2000/svg';
const make = (tag: string, attributes: Record<string, string> = {}) => {
  const el = document.createElementNS(ns, tag);
  for (const [key, value] of Object.entries(attributes)) el.setAttribute(key, value);
  return el;
};
// Unlabelled hierarchy edges run directly between the rounded node borders.
function hierarchyRoute(source: Frame['nodes'][number], target: Frame['nodes'][number]) {
  const dx=target.x-source.x, dy=target.y-source.y, distance=Math.hypot(dx,dy);
  const empty={before:'',after:'',arrow:''};
  if(distance<1) return empty;
  const ux=dx/distance, uy=dy/distance;
  const boundary=(node:Frame['nodes'][number])=>{
    const w=node.width/2, h=node.height/2, radius=Math.min(18,w,h);
    let low=0, high=Math.min(Math.abs(ux)>1e-8?w/Math.abs(ux):Infinity,Math.abs(uy)>1e-8?h/Math.abs(uy):Infinity);
    for(let i=0;i<18;i++) {
      const mid=(low+high)/2;
      const x=Math.max(0,Math.abs(ux*mid)-(w-radius)), y=Math.max(0,Math.abs(uy*mid)-(h-radius));
      if(x*x+y*y<=radius*radius) low=mid; else high=mid;
    }
    return low+2;
  };
  const from=boundary(source), to=distance-boundary(target);
  if(to-from<10) return empty;
  const x1=source.x+ux*from, y1=source.y+uy*from;
  const tipX=source.x+ux*to, tipY=source.y+uy*to;
  const baseX=tipX-ux*8, baseY=tipY-uy*8;
  return {before:`M${x1} ${y1} L${baseX} ${baseY}`,after:'',
    arrow:`M${tipX} ${tipY} L${baseX-uy*3.5} ${baseY+ux*3.5} L${baseX+uy*3.5} ${baseY-ux*3.5} Z`};
}

type Card = { width: number; height: number; content: SVGGElement };

@Component({
  selector: 'relationship-graph', standalone: true, imports: [FormsModule, TypeReference],
  templateUrl: './relationship-graph.html', styleUrl: './relationship-graph.css', encapsulation: ViewEncapsulation.None,
})
export class RelationshipGraph implements AfterViewInit, OnChanges, OnDestroy {
  @Input({ required: true }) document!: Inspection;
  @Input() objectUrl = '';
  @Input() kind: 'graph'|'types' = 'graph';
  @ViewChild('toolbar', {static:true}) toolbar!: TemplateRef<unknown>;
  @ViewChild('canvas') canvas!: ElementRef<SVGSVGElement>;
  navigate = output<string>();
  descriptionRequested = output<void>();
  preparation = output<Inspection|null>();
  state = inject(ExplorerState);
  constructor() { effect(() => { this.state.disabled(); this.state.namespaceOrder(); untracked(() => { if(this.data && this.explorer) { const selected=this.selectedEdge(); void this.refocus(this.focusId(), false, false, selected); } }); }); }
  private code = inject(CodeBrowser);
  private zone = inject(NgZone);
  metricQuery = signal('');
  technicalTypes = signal(false);
  setTechnicalTypes(value:boolean) { this.technicalTypes.set(value); this.recordLocation(location.href,true); void this.refocus(this.focusId(),false); }
  loading = signal(true); error = signal(''); moving = signal(false);
  unnamedFocus = signal(false);
  focusId = signal(''); selection = signal<GraphNode | GraphEdge | null>(null);
  blockedFiles = signal<string[]>([]); blockedMetrics = signal(0);
  depth = signal(1); direction = signal<'out' | 'in' | 'both'>('out');
  disabledFiles = this.state.disabled;
  choices = signal<GraphNode[]>([]); stats = signal(''); omitted = signal(0);
  incoming = signal(0); outgoing = signal(0); canBack = signal(false);
  private filterTimer?:ReturnType<typeof setTimeout>;
  private data?: GraphData;
  private nodes = new Map<string, GraphNode>(); private edges = new Map<string, GraphEdge>();
  private groups = new Map<string, GraphEdgeGroup>();
  private cards = new Map<string, Card>(); private nodeElements = new Map<string, Element>();
  private edgeElements = new Map<string, Element>(); private labelElements = new Map<string, Element>();
  private world!: Element; private nodeLayer!: Element; private edgeLayer!: Element; private labelLayer!: Element;
  private explorer?: ReturnType<typeof createExplorer>; private observer?: ResizeObserver;
  private request?: AbortController; private generation = 0; private focusGeneration = 0; private graphKey = '';
  private frame: Frame = { focus: '', nodes: [], edges: [], omitted: 0 };
  private zoom = 1; private pan = { x: 0, y: 0 }; private drag?: { x: number; y: number };
  ngAfterViewInit() {
    this.world = make('g', { 'data-world': '' });
    this.edgeLayer = make('g'); this.labelLayer = make('g'); this.nodeLayer = make('g');
    this.world.append(this.edgeLayer, this.labelLayer, this.nodeLayer); this.canvas.nativeElement.append(this.world);
    this.observer = new ResizeObserver(() => this.camera()); this.observer.observe(this.canvas.nativeElement);
    void this.load();
  }
  ngOnChanges() { if (this.world) void this.load(); }
  ngOnDestroy() { clearTimeout(this.filterTimer); this.state.graphScope.set(null); ++this.generation; ++this.focusGeneration; this.request?.abort(); this.explorer?.destroy(); this.observer?.disconnect(); }
  async load() {
    this.state.graphScope.set(null);
    this.preparation.emit(null);
    ++this.focusGeneration;
    this.request?.abort(); this.explorer?.destroy();
    const version = ++this.generation, request = this.request = new AbortController();
    this.loading.set(true); this.error.set(''); this.graphKey = ''; this.canBack.set(history.length>1);
    this.unnamedFocus.set(false); this.stats.set('');
    this.groups.clear(); this.cards.clear(); this.nodeElements.clear(); this.edgeElements.clear(); this.labelElements.clear();
    this.nodeLayer.replaceChildren(); this.edgeLayer.replaceChildren(); this.labelLayer.replaceChildren();
    this.zoom = 1; this.pan = { x: 0, y: 0 };
    try {
      const options={...this.state.initialOptions(),kind:this.kind};
      this.technicalTypes.set(options.technical || false);this.depth.set(options.depth);this.direction.set(options.direction);
      this.data = await this.state.load(this.document, this.objectUrl,options);
      await window.document.fonts.ready;
      if(version !== this.generation) return;

      this.nodes = new Map(this.data.nodes.map(n => [n.id, n])); this.edges = new Map(this.data.edges.map(e => [e.id, e]));
      this.unnamedFocus.set(false);
      if(this.unnamedFocus()) this.focusId.set('');
      this.choices.set([...this.data.nodes].sort((a, b) => a.name.localeCompare(b.name)));
      this.explorer = createExplorer({ nodes: [], edges: [] }, { duration: matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 450, onFrame: frame => this.draw(frame) });
      await this.refocus(this.data.root, false, true);
      if (version === this.generation && this.document.kind === 'metric') {
        const metric = this.data.edges.find(e => e.source === this.data!.root && e.name === this.document.name);
        if (metric) this.selectMetric(metric,false);
      }
    } catch (error) { if (!request.signal.aborted) this.error.set(error instanceof Error ? error.message : 'Не удалось загрузить граф'); }
    finally { if (version === this.generation) { this.loading.set(false); this.preparation.emit(this.document); } }
  }
  color(file: string) {
    const palette = ['#398dcc', '#7b6cb0', '#42977d', '#bb873f', '#b96e87', '#568fa1'];
    let hash = 0; for (const ch of file) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
    return palette[hash % palette.length];
  }
  metricColor(metric: GraphEdge) { return metric.namespace ? this.state.namespaceColor(metric.namespace) : this.color(metric.file); }
  shortFile(file: string) { return file.replace(/^.*?lua\//, 'lua/').replace(/^\.\//, ''); }
  selectedEdge() { const value = this.selection(); return value && 'source' in value ? value as GraphEdge : null; }
  selectedType() { const value=this.selection(); return value && !('source' in value) ? value : null; }
  selectMetric(metric: GraphEdge, record=true) { this.selection.set(metric); this.state.selection.set(metric); if(record && metric.url) this.recordLocation(metric.url); const options=this.state.graphScope();if(options)void this.state.prepare({...options,context:metric.target}).catch(()=>{}); }
  nodeName(id: string) { return this.nodes.get(id)?.name || id; }
  focusContainer(id: string) { this.rememberDirection('in'); void this.refocus(id); }
  describeFocus() {
    const metric = this.selectedEdge();
    if(metric?.url) { this.navigate.emit(metric.url); return; }
    const node = this.nodes.get(this.focusId());
    if(node && this.state.resolveType(node).known) {
      if(node.url) this.navigate.emit(node.url);
      else this.error.set('Выберите доступное объявление типа над графом.');
      return;
    }
    if (this.focusId() === this.data?.root) { this.descriptionRequested.emit(); return; }
    if (node?.url) this.navigate.emit(node.url);
    else this.error.set('Описание этого множества не сохранено.');
  }
  openCode() { const def = this.selection()?.definition; if (def) this.code.open(def.path, def.line, this.code.context(this.selection()?.url?.startsWith('/e/') ? this.objectUrl : '')); }
  filterMetrics(value: string) { this.metricQuery.set(value);clearTimeout(this.filterTimer);this.filterTimer=setTimeout(()=>{this.filterTimer=undefined;void this.refocus(this.focusId(),false,false,this.selectedEdge());},150); }
  enableContinuation() { if(this.state.namespaces().length) this.state.setNamespaces(this.blockedFiles(),true); else this.state.setFiles(this.blockedFiles(), true); }
  private routeDepth() { return Math.max(1,Math.min(3,Number(new URL(location.href).searchParams.get('depth'))||1)); }
  private routeKey(address:string) {
    const url=new URL(address,location.origin);
    for(const key of ['view','direction','depth','technical','inspect','file','line','column','codeContext']) url.searchParams.delete(key);
    url.searchParams.sort(); return url.pathname+'?'+url.searchParams.toString();
  }
  private recordLocation(address=location.href, replace=false) {
    const url=new URL(address,location.origin);
    url.searchParams.set('inspect','1'); url.searchParams.set('view',this.kind);
    url.searchParams.set('direction',this.direction()); url.searchParams.set('depth',String(this.depth()));
    if(this.kind==='types' && this.technicalTypes()) url.searchParams.set('technical','1'); else url.searchParams.delete('technical');
    if(url.href!==location.href) { if(replace) history.replaceState({},'',url.pathname+url.search); else history.pushState({},'',url.pathname+url.search); }
    this.canBack.set(history.length>1);
  }
  restoreLocation(): boolean {
    if(new URL(location.href).searchParams.get('view')!==this.kind || !this.explorer) return false;
    const key=this.routeKey(location.href);
    const node=[...this.nodes.values(),...this.choices()].find(n=>n.url && this.routeKey(n.url)===key);
    const metric=[...this.edges.values()].find(e=>e.url && this.routeKey(e.url)===key);
    if(!node && !metric) return false;
    this.depth.set(this.routeDepth());
    this.technicalTypes.set(new URL(location.href).searchParams.get('technical')==='1');
    const dir=new URL(location.href).searchParams.get('direction');
    this.direction.set(dir==='in'||dir==='out'||dir==='both'?dir:this.kind==='types'?'both':'out');
    void this.refocus(node?.id || metric!.source,false,false,metric || null);
    return true;
  }
  setDepth(value: number) { this.depth.set(value); this.recordLocation(location.href,true); void this.refocus(this.focusId(), false); }
  private rememberDirection(value: 'out' | 'in' | 'both') { this.direction.set(value); }
  setDirection(value: 'out' | 'in' | 'both') { this.rememberDirection(value); this.recordLocation(location.href,true); void this.refocus(this.focusId(), false); }
  back() { history.back(); }
  async refocus(id: string, remember = true, initial = false, selected: GraphEdge|null = null) {
    clearTimeout(this.filterTimer);this.filterTimer=undefined;
    if(!this.data || !this.explorer)return;
    const focusVersion=++this.focusGeneration;
    const target=selected || this.nodes.get(id) || this.state.prepared()?.choices.find(n=>n.id===id);
    if(target){this.state.selection.set(target);this.state.focus.set(id);}
    const depth=this.depth(),direction=this.direction();
    const options={focus:id,depth,direction,query:this.metricQuery(),kind:this.kind,technical:this.technicalTypes(),...(selected?{context:selected.target}:{})};
    this.state.graphScope.set(options);
    let view;
    try {view=initial?this.state.prepared()!:await this.state.prepare(options);}catch(error){if(focusVersion===this.focusGeneration && !(error instanceof DOMException&&error.name==='AbortError'))this.error.set(error instanceof Error?error.message:'Не удалось загрузить связи');return;}
    if(focusVersion!==this.focusGeneration)return;
    id=view.focus;
    this.state.graphScope.set({...options,focus:id,context:view.context});
    this.data={root:view.root,nodes:view.nodes,edges:view.edges};
    this.nodes=new Map(view.nodes.map(n=>[n.id,n]));this.edges=new Map(view.groups.flatMap(g=>g.metrics).map(e=>[e.id,e]));
    this.cards.clear();this.nodeElements.clear();this.nodeLayer.replaceChildren();
    this.choices.set(view.choices);
    this.unnamedFocus.set(this.kind==='types'&&!this.nodes.has(id));
    if(this.unnamedFocus()){this.focusId.set('');this.explorer.setGraph({nodes:[],edges:[]});this.graphKey='';return;}
    if(remember&&(this.focusId()!==id||this.selectedEdge())&&this.nodes.get(id)?.url)this.recordLocation(this.nodes.get(id)!.url!);
    this.focusId.set(id);this.canBack.set(history.length>1);this.selection.set(this.nodes.get(id)!);this.state.focus.set(id);this.state.selection.set(this.nodes.get(id)!);this.error.set('');
    this.incoming.set(view.incoming);this.outgoing.set(view.outgoing);this.blockedFiles.set(view.blockedFiles);this.blockedMetrics.set(view.blockedMetrics);this.omitted.set(view.omitted);
    const visible=view.groups;
    this.groups=new Map(visible.map(g=>[g.id,g]));
    const graph: Graph = {
      nodes: view.layoutIds.map(id => { const n=this.nodes.get(id)!; const card = this.nodeCard(n.id); return { id: n.id, width: card.width, height: card.height }; }),
      edges: visible.map(e => { if(this.kind==='types') return {id:e.id,source:e.source,target:e.target}; const card = this.edgeCard(e.id); return { id: e.id, source: e.source, target: e.target, label: { width: card.width, height: card.height } }; }),
    };
    const key = JSON.stringify(graph);
    if (key !== this.graphKey) { this.explorer.setGraph(graph); this.graphKey = key; }
    this.moving.set(true);
    try {
      await this.zone.runOutsideAngular(() => this.explorer!.focus(id, { depth, direction, maxNodes:view.maxNodes, gap: 40, linkDistance: 140, ...(initial ? {duration: 0} : {}) }));
    } catch (error) { if (focusVersion === this.focusGeneration) this.error.set(error instanceof Error ? error.message : 'Не удалось расположить граф'); }
    finally { if (focusVersion === this.focusGeneration) { if(selected){const edge=this.edges.get(selected.id);if(edge){this.selection.set(edge);this.state.selection.set(edge);}} this.moving.set(false); this.draw(this.frame); } }
  }
  private measure(key: string, kind: 'node' | 'metric', name: string, subtitle: string, file?: string): Card {
    const cached = this.cards.get(key); if (cached) return cached;
    const probe = make('g', { class: 'rg-' + kind, visibility: 'hidden' });
    const content = make('g', { class: 'rg-content' }) as SVGGElement;
    probe.append(content); this.canvas.nativeElement.append(probe);
    const wrap = (value: string, y: number, cls: string, limit: number, height: number) => {
      const text = make('text', { y: String(y), class: cls }); content.append(text);
      let line = make('tspan', { x: '0', dy: '0' }) as SVGTSpanElement, current = '';
      text.append(line);
      for (const ch of value) {
        line.textContent = current + ch;
        if (current && line.getComputedTextLength() > limit) {
          line.textContent = current; y += height;
          line = make('tspan', { x: '0', dy: String(height) }) as SVGTSpanElement;
          text.append(line); current = ch;
        } else current += ch;
        line.textContent = current;
      }
      return y;
    };
    let y = wrap(name, 0, 'rg-name', kind === 'node' ? 180 : 200, kind === 'node' ? 21 : 17);
    y = wrap(subtitle, y + 17, 'rg-caption', 200, 13);
    if (file) wrap(this.shortFile(file).split('/').slice(-2).join('/'), y + 17, 'rg-file', 200, 13);
    const bounds = content.getBBox();
    const card = { width: Math.max(kind === 'node' ? 96 : 64, Math.ceil(bounds.width + (kind === 'node' ? 40 : 30))), height: Math.max(kind === 'node' ? 62 : 48, Math.ceil(bounds.height + (kind === 'node' ? 34 : 26))), content };
    content.setAttribute('transform', `translate(${-bounds.x - bounds.width / 2},${-bounds.y - bounds.height / 2})`);
    probe.remove(); this.cards.set(key, card); return card;
  }
  private isComposite(id: string): boolean {
    const node = this.nodes.get(id);
    // A declared dimension is its own abstraction, even when defined by a union
    // or product. Expand only anonymous expressions on the graph canvas.
    return !node?.path && !!node?.componentIds?.length;
  }
  private nodeCard(id: string): Card {
    const n = this.nodes.get(id)!;
    if (!this.isComposite(id)) {
      const card=this.measure('node:' + id, 'node', n.name, n.typeConflict ? 'Конфликт типов' : (n.declarationCount || 0)>1 ? 'Объявлений: '+n.declarationCount : 'Dimension');
      if (!card.content.querySelector('title') && namespaceHint(n)) { const title=make('title'); title.textContent=namespaceHint(n); card.content.append(title); }
      return card;
    }
    const key = 'node:' + id, cached = this.cards.get(key); if (cached) return cached;
    const operators: Record<string, [string, string]> = {
      union: ['|', 'Объединение'], product: ['×', 'Произведение'], intersection: ['∩', 'Пересечение'], difference: ['\\', 'Разность'],
    };
    const [symbol, caption] = operators[n.operator || ''] || ['·', 'Составное множество'];
    const probe = make('g', { class: 'rg-node', visibility: 'hidden' });
    const content = make('g', { class: 'rg-composite-content' }) as SVGGElement;
    probe.append(content); this.canvas.nativeElement.append(probe);
    const title = make('text', { class: 'rg-composite-title', x: '16', y: '25' }) as SVGTextElement;
    title.textContent = n.path || (id === this.data?.root && n.name !== this.document.typeLabel) ? n.name : caption;
    content.append(title);
    let x = 16, y = 42, rowHeight = 0, width = Math.max(160, title.getComputedTextLength() + 32);
    n.componentIds!.forEach((componentId, index) => {
      const part = this.nodes.get(componentId)!;
      const name = n.fieldNames?.[index] ? n.fieldNames[index] + ': ' + part.name : part.name;
      const chip = make('g', { class: 'rg-component', role: 'button', tabindex: '0', 'aria-label': 'Компонент: ' + name, 'data-component': componentId });
      const label = make('text', { class: 'rg-component-name', x: '12', y: '23' }) as SVGTextElement;
      chip.append(label); content.append(chip);
      let line = make('tspan', { x: '12', dy: '0' }) as SVGTSpanElement;
      label.append(line);
      let current = '', lines = 1, textWidth = 0;
      for (const ch of name) {
        line.textContent = current + ch;
        if (current && line.getComputedTextLength() > 190) {
          line.textContent = current; textWidth = Math.max(textWidth, line.getComputedTextLength());
          line = make('tspan', { x: '12', dy: '19' }) as SVGTSpanElement;
          label.append(line); current = ch; lines++;
        } else current += ch;
        line.textContent = current;
      }
      textWidth = Math.max(textWidth, line.getComputedTextLength());
      const chipWidth = Math.ceil(textWidth + 24), chipHeight = lines * 19 + 16;
      const gap = index ? 30 : 0;
      if (x > 16 && x + gap + chipWidth > 350) {
        y += rowHeight + 12; x = 16; rowHeight = 0;
      }
      if (index) {
        const operator = make('text', { class: 'rg-component-operator', x: String(x + 15), y: String(y + 24), 'text-anchor': 'middle', 'aria-hidden': 'true' });
        operator.textContent = symbol; content.append(operator); x += 30;
      }
      chip.setAttribute('transform', `translate(${x},${y})`);
      chip.prepend(make('rect', { class: 'rg-component-surface', width: String(chipWidth), height: String(chipHeight), rx: '9' }));
      const hint = make('title'); hint.textContent = name + (part.description ? '\n' + part.description : '') + '\nПоказать связи этого множества'; chip.append(hint);
      x += chipWidth; width = Math.max(width, x + 16); rowHeight = Math.max(rowHeight, chipHeight);
    });
    const height = y + rowHeight + 16;
    // The heading is a separate focus target; components are sibling buttons,
    // not nested controls. Empty card space also focuses the whole expression.
    content.prepend(make('rect', { class: 'rg-composite-hit', width: String(width), height: '38', rx: '16', role: 'button', tabindex: '0', 'aria-label': 'Фокус: ' + n.name }));
    content.setAttribute('transform', `translate(${-width / 2},${-height / 2})`);
    const card = { width, height, content }; probe.remove(); this.cards.set(key, card); return card;
  }
  private groupCardKey(group: GraphEdgeGroup) {
    return JSON.stringify(group.metrics.map(e => [e.id, e.displayName || e.name, e.nameAliases, e.description, e.file, e.namespace, this.metricColor(e)]));
  }
  private edgeCard(id: string): Card {
    const group = this.groups.get(id)!, key = 'group:' + this.groupCardKey(group);
    const cached = this.cards.get(key); if (cached) return cached;
    const probe = make('g', { class: 'rg-metric', visibility: 'hidden' });
    const content = make('g', { class: 'rg-table' }) as SVGGElement;
    probe.append(content); this.canvas.nativeElement.append(probe);
    const textBlock = (value: string, cls: string, limit: number) => {
      const block = make('g'); content.append(block);
      const label = make('text', { class: cls }); block.append(label);
      let current = '', text = make('tspan', { x: '0', dy: '0' }) as SVGTSpanElement;
      label.append(text);
      const newline = (wordBoundary = false) => {
        text.textContent = current + (wordBoundary ? ' ' : '');
        text = make('tspan', { x: '0', dy: '15' }) as SVGTSpanElement; label.append(text); current = '';
      };
      for (const word of value.trim().split(/\s+/)) {
        text.textContent = current ? current + ' ' + word : word;
        if (current && text.getComputedTextLength() > limit) newline(true);
        if (current) current += ' ';
        for (const ch of word) {
          text.textContent = current + ch;
          if (current && text.getComputedTextLength() > limit) newline();
          current += ch; text.textContent = current;
        }
      }
      const box = (block as SVGGElement).getBBox();
      return { block, width: box.width, height: box.height, top: box.y };
    };
    const rows = group.metrics.map(metric => ({ metric, name: textBlock(metric.displayName || metric.name, 'rg-name', 140), description: textBlock(metric.description || '—', 'rg-description', 200) }));
    const nameWidth = Math.max(...rows.map(r => r.name.width));
    const descWidth = Math.max(...rows.map(r => r.description.width));
    const width = Math.ceil(nameWidth + descWidth + 54);
    let y = 0;
    for (const row of rows) {
      const height = Math.ceil(Math.max(row.name.height, row.description.height) + 22);
      const item = make('g', { class: 'rg-metric-row', role: 'button', tabindex: '0', 'aria-label': 'Метрика: ' + (row.metric.displayName || row.metric.name), 'data-metric': row.metric.id, transform: `translate(0,${y})` });
      item.setAttribute('data-namespace',row.metric.namespace || '');
      item.setAttribute('style',`--namespace-color:${this.metricColor(row.metric)}`);
      item.append(make('rect', { class: 'rg-row-hit', x: '0', y: '0', width: String(width - 24), height: String(height), rx: '4' }));
      item.append(make('rect', { class: 'rg-namespace-mark', x: '-5', y: '6', width: '3', height: String(height - 12), rx: '1.5', fill: this.metricColor(row.metric), 'aria-hidden': 'true' }));
      if (y) item.append(make('path', { class: 'rg-row-divider', d: `M0 0 H${width - 24}` }));
      const title = make('title'); title.textContent = namespaceHint(row.metric) || row.metric.file; item.append(title);
      row.name.block.setAttribute('transform', `translate(6,${11 - row.name.top})`);
      row.description.block.setAttribute('transform', `translate(${nameWidth + 24},${11 - row.description.top})`);
      item.append(row.name.block, row.description.block); content.append(item); y += height;
    }
    const card = { width, height: y + 12, content };
    content.setAttribute('transform', `translate(${-width / 2 + 12},${-card.height / 2 + 6})`);
    probe.remove(); this.cards.set(key, card); return card;
  }
  private draw(frame: Frame) {
    // Layout animation can still emit a frame for the previous prepared view.
    const nodes=frame.nodes.filter(node=>this.nodes.has(node.id));
    const ids=new Set(nodes.map(node=>node.id));
    frame={...frame,nodes,edges:frame.edges.filter(edge=>this.groups.has(edge.id)&&ids.has(edge.source)&&ids.has(edge.target))};
    this.frame = frame;
    const nodeIds = new Set(frame.nodes.map(n => n.id)), edgeIds = new Set(frame.edges.map(e => e.id));
    for (const [id, el] of this.nodeElements) if (!nodeIds.has(id)) { el.remove(); this.nodeElements.delete(id); }
    for (const collection of [this.edgeElements, this.labelElements]) for (const [id, el] of collection) if (!edgeIds.has(id)) { el.remove(); collection.delete(id); }
    const routes = this.kind==='types' ? null : routeEdges(frame.nodes, frame.edges);
    const positions = new Map(frame.nodes.map(node=>[node.id,node]));
    for (const node of frame.nodes) {
      let el = this.nodeElements.get(node.id);
      if (!el) {
        const composite = this.isComposite(node.id);
        el = make('g', { class: 'rg-node', role: composite ? 'group' : 'button', ...(composite ? {} : { tabindex: '0' }), 'aria-label': (composite ? 'Составное множество: ' : 'Фокус: ') + this.nodeName(node.id), 'data-node': node.id });
        el.append(make('rect', { class: 'rg-node-surface', x: String(-node.width / 2), y: String(-node.height / 2), width: String(node.width), height: String(node.height), rx: '18' }), this.nodeCard(node.id).content.cloneNode(true));
        const focus = (event: Event) => {
          if (event instanceof MouseEvent && window.getSelection()?.isCollapsed === false) return;
          const component = (event.target as Element).closest('[data-component]')?.getAttribute('data-component');
          void this.refocus(component || node.id);
        };
        el.addEventListener('click', focus);
        el.addEventListener('keydown', event => { const e = event as KeyboardEvent; if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); focus(e); } });
        this.nodeLayer.append(el); this.nodeElements.set(node.id, el);
      }
      el.setAttribute('class', 'rg-node' + (node.id === frame.focus ? ' rg-focused' : ''));
      el.setAttribute('transform', `translate(${node.x},${node.y})`); el.setAttribute('opacity', String(node.opacity));
    }
    for (const edge of frame.edges) {
      const group = this.groups.get(edge.id)!;
      const route = this.kind==='types' ? hierarchyRoute(positions.get(edge.source)!,positions.get(edge.target)!) : routes!.get(edge.id)!;
      const colors = new Set(group.metrics.map(e => this.metricColor(e)));
      const color = colors.size === 1 ? this.metricColor(group.metrics[0]) : '#7c91a6';
      let el = this.edgeElements.get(edge.id), label = this.labelElements.get(edge.id);
      if (!el) {
        el = make('g', { 'data-edge': edge.id });
        el.append(make('path', { class: 'rg-line', stroke: color }), make('path', { class: 'rg-line', stroke: color }), make('path', { fill: color, class: 'rg-arrow' }));
        this.edgeLayer.append(el); this.edgeElements.set(edge.id, el);
      }
      el.children[0].setAttribute('d', route.before); el.children[1].setAttribute('d', route.after); el.children[2].setAttribute('d', route.arrow); el.setAttribute('opacity', String(edge.opacity));
      el.children[0].setAttribute('stroke', color); el.children[1].setAttribute('stroke', color); el.children[2].setAttribute('fill', color);
      if(this.kind==='types') continue;
      if (!label) {
        label = make('g', { class: 'rg-metric', role: 'group', 'aria-label': 'Метрики: ' + this.nodeName(group.source) + ' → ' + this.nodeName(group.target), 'data-connection': edge.id });
        label.append(make('path', { class: 'rg-surface' }), make('g'));
        const select = (event: Event) => {
          if (event instanceof MouseEvent && window.getSelection()?.isCollapsed === false) return;
          const metricId = (event.target as Element).closest('[data-metric]')?.getAttribute('data-metric');
          const metric = metricId && this.edges.get(metricId); if (metric) { if(this.kind==='types') void this.refocus(metric.source); else this.selectMetric(metric); }
        };
        label.addEventListener('click', select);
        label.addEventListener('keydown', event => { const e = event as KeyboardEvent; if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); select(e); } });
        this.labelLayer.append(label); this.labelElements.set(edge.id, label);
      }
      const cardKey = this.groupCardKey(group);
      if (label.getAttribute('data-content-key') !== cardKey) {
        label.children[1].replaceWith(this.edgeCard(edge.id).content.cloneNode(true));
        label.setAttribute('data-content-key', cardKey);
      }
      el.children[0].setAttribute('stroke', color); el.children[1].setAttribute('stroke', color); el.children[2].setAttribute('fill', color);
      label.children[0].setAttribute('stroke', color);
      label.children[0].setAttribute('d', routes!.get(edge.id)!.surface);
      label.setAttribute('transform', `translate(${edge.labelPosition!.x},${edge.labelPosition!.y})`); label.setAttribute('opacity', String(edge.opacity));
    }
    const summary=`${frame.nodes.filter(n => n.opacity > .5).length} множеств · ${frame.edges.filter(e => e.opacity > .5).length} связей`;
    this.stats.set(this.kind==='types' ? summary : `${summary} · ${frame.edges.filter(e => e.opacity > .5).reduce((sum, e) => sum + (this.groups.get(e.id)?.metrics.length || 0), 0)} метрик`);
    this.camera();
  }
  private camera() {
    if (!this.world) return;
    const { width, height } = this.canvas.nativeElement.getBoundingClientRect();
    const boxes = [...this.frame.nodes, ...this.frame.edges.filter(e => e.labelPosition).map(e => ({ ...e.label!, ...e.labelPosition! }))];
    const w = Math.max(240, ...boxes.map(n => Math.abs(n.x) + n.width / 2 + 35)) * 2;
    const h = Math.max(180, ...boxes.map(n => Math.abs(n.y) + n.height / 2 + 35)) * 2;
    const fit = Math.min(1.15, (width - 40) / w, (height - 80) / h);
    this.world.setAttribute('transform', `translate(${width / 2 + this.pan.x},${height / 2 + this.pan.y}) scale(${fit * this.zoom})`);
  }
  zoomBy(factor: number) { this.zoom = Math.max(.3, Math.min(4, this.zoom * factor)); this.camera(); }
  fit() { this.zoom = 1; this.pan = { x: 0, y: 0 }; this.camera(); }
  wheel(e: WheelEvent) {
    e.preventDefault(); const b = this.canvas.nativeElement.getBoundingClientRect();
    const delta = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? b.height : 1);
    const next = Math.max(.3, Math.min(4, this.zoom * Math.exp(-delta * .001))), ratio = next / this.zoom;
    const x = e.clientX - b.left - b.width / 2, y = e.clientY - b.top - b.height / 2;
    this.pan = { x: x - (x - this.pan.x) * ratio, y: y - (y - this.pan.y) * ratio }; this.zoom = next; this.camera();
  }
  pointerDown(e: PointerEvent) {
    if (e.button !== 0) return;
    const target = e.target as Element;
    if (!target.closest('text')) window.getSelection()?.removeAllRanges();
    if (target.closest('.rg-node,.rg-metric')) return;
    e.preventDefault();
    this.drag = { x: e.clientX, y: e.clientY }; this.canvas.nativeElement.setPointerCapture(e.pointerId);
  }
  pointerMove(e: PointerEvent) { if (!this.drag) return; this.pan.x += e.clientX - this.drag.x; this.pan.y += e.clientY - this.drag.y; this.drag = { x: e.clientX, y: e.clientY }; this.camera(); }
  pointerUp() { this.drag = undefined; }
}
