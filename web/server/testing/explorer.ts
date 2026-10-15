// Regression fixtures call the production Rust algorithms, not browser copies.
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import type {Inspection,InspectionLink} from '../../shared/inspection.ts';
import type {RelationshipNode,RelationshipGraph} from '../../shared/relationship-graph.ts';
import type {GraphData,GraphEdge,GraphNode,GraphEdgeGroup,FileConnections,Resolution} from '../../shared/explorer.ts';
export type {GraphData,GraphEdge,GraphNode,GraphEdgeGroup,FileConnections};
export {namespaceHint} from '../../src/app/namespace-resolution.ts';
const root=fileURLToPath(new URL('../../../',import.meta.url));
export function native<T=any>(method:string,data:any):T {
 const result=spawnSync('lua5.4',['-e',`package.path='./lua/?.lua;./lua/?/init.lua;'..package.path;local j=require('typeql.json');local r=j.decode(io.read('*a'));r.operation='explorer';local ok,v=pcall(require('typeql.native').request,r);if not ok then io.stderr:write(tostring(v));os.exit(1) end;io.write(j.encode(v))`],{cwd:root,input:JSON.stringify({method,...data}),encoding:'utf8',maxBuffer:32*1024*1024});
 if(result.status!==0)throw new Error(result.stderr || String(result.error));return JSON.parse(result.stdout);
}
export function relationshipData(document:Inspection,objectUrl:string,graph?:RelationshipGraph,reference?:string|null,documentUrl?:string):GraphData{return native('merge',{document,objectUrl,graph,reference,documentUrl});}
export function typeHierarchyData(graph:GraphData,edges:GraphEdge[],document:Inspection):GraphData{return native('hierarchy',{graph,edges,document});}
export function focusFiles(graph:GraphData,focus:string):Map<string,FileConnections>{return new Map(Object.entries(native('counts',{graph,focus})));}
export function groupParallelEdges(edges:GraphEdge[]):GraphEdgeGroup[]{return native('groups',{edges});}
export function relationshipNeighborhood(graph:GraphData,focus:string,depth:number,direction:'in'|'out'|'both'):{nodes:GraphNode[];edges:GraphEdge[];distance:Map<string,unknown>}{const r=native('neighborhood',{graph,focus,depth,direction});return {...r,distance:new Map(Object.entries(r.distance))};}
export function savedDimensionComponent(document:Inspection,component:string):Inspection{return native('select',{document,component});}
export function savedMetricDimension(document:Inspection,dimension:string):Inspection{return native('select',{document,dimension});}
export function namespaceNames<T extends InspectionLink>(items:T[],order:readonly string[],identity=(item:T)=>item.semanticId||item.path||item.reference||item.name,nameScope=(_item:T)=>''):(T & InspectionLink)[]{const annotated=items.map(item=>({...item,__identity:identity(item),__scope:nameScope(item)}));return native<T[]>('names',{items:annotated,order}).map(item=>{delete (item as any).__identity;delete (item as any).__scope;return item;});}
export function resolveType(link:InspectionLink,nodes:RelationshipNode[],disabled:ReadonlySet<string>,order?:readonly string[],allDeclarations=false):Resolution{return native('resolve',{link,nodes,disabled:[...disabled],order,allDeclarations});}
export function missingTypeNamespaces(nodes:RelationshipNode[],edges:GraphEdge[],enabled:readonly string[],available:readonly string[]):string[]{return native('missing',{nodes,edges,enabled,available});}
export const graphMetricIdentity=(e:GraphEdge)=>JSON.stringify([e.source,e.target,e.semanticId || e.id]);
export function namespaceGraphEdges(edges:GraphEdge[],order:readonly string[]):GraphEdge[]{return native('namespace_edges',{edges,order});}
export interface GraphScope {data:GraphData;focus:string;depth:number;direction:'in'|'out'|'both';query:string}
export function namespaceGraphView(scope:GraphScope,order:readonly string[]){return native('drawing',{graph:scope.data,order,options:scope});}
export function graphNamespaceMetrics(scope:GraphScope,order:readonly string[],names:readonly string[]):Map<string,{visible:GraphEdge[];additions:GraphEdge[]}>{return new Map(Object.entries(native('namespace_metrics',{graph:scope.data,names,options:{...scope,order}})));}
export function graphNamespaceAdditions(scope:GraphScope,order:readonly string[],names:readonly string[]){return new Map([...graphNamespaceMetrics(scope,order,names)].map(([name,m])=>[name,m.additions]));}

export function namespaceVisibility(namespaces:import('../../shared/inspection.ts').NamespaceCatalog[],enabled:readonly string[]) {const r=native('namespace_visibility',{namespaces,enabled});return {visible:{metrics:new Set<string>(r.visible.metrics),functions:new Set<string>(r.visible.functions)},counts:new Map<string,import('../../src/app/namespace-tree.ts').NamespaceCounts>(Object.entries(r.counts))};}
export function namespaceTree(namespace:import('../../shared/inspection.ts').NamespaceCatalog,query='',visible={metrics:new Set<string>(),functions:new Set<string>()},graphMetrics?:Set<string>):import('../../src/app/namespace-tree.ts').NamespaceTreeNode[] {return native('namespace_tree',{namespace,query,visible:{metrics:[...visible.metrics],functions:[...visible.functions]},graphMetrics:graphMetrics && [...graphMetrics]});}
export {groupNamespacesByLayer} from '../../src/app/namespace-tree.ts';
