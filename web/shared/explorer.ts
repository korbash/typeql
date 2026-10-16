import type { Inspection, InspectionLink, NamespaceCatalog, NamespaceEntry, NamespaceMetric } from './inspection.ts';
import type { RelationshipNode, RelationshipEdge } from './relationship-graph.ts';
export interface NamespaceCounts {graphMetricCount?:number;metricCount:number;hiddenMetricCount:number;functionCount:number;hiddenFunctionCount:number}
export interface NamespaceTreeNode extends NamespaceCounts {key:string;name:string;kind:'folder'|'file'|'export'|'metric';children:NamespaceTreeNode[];entry?:NamespaceEntry|NamespaceMetric;source?:string}
export interface GraphNode extends RelationshipNode {url?:string;componentIds?:string[];typeConflict?:boolean;declarationCount?:number}
export interface GraphEdge extends RelationshipEdge {url?:string}
export interface GraphData {nodes:GraphNode[];edges:GraphEdge[];root:string}
export interface GraphEdgeGroup {id:string;source:string;target:string;metrics:GraphEdge[]}
export interface FileConnections {incoming:number;outgoing:number}
export interface TypeCandidate extends InspectionLink {typeId:string}
export interface Resolution {known:boolean;conflict:boolean;candidates:TypeCandidate[]}
export interface Navigation {id?:string;version?:string;counts:Record<string,NamespaceCounts>;trees:Record<string,NamespaceTreeNode[]>}
export interface ExplorerScope {navigation?:Navigation;id:string;document:Inspection;resolutions:Record<string,Resolution>;declarations:Record<string,TypeCandidate[]>;identities:Record<string,string>}
export interface ExplorerSession {version:string;session:string;root:string}
export interface ExplorerResource {version:string;namespaces?:NamespaceCatalog[];navigationId?:string;navigation?:Navigation}
export interface ExplorerView {
  reset?:boolean;version:string;scopeId:string;scope?:ExplorerScope;
  root:string;focus:string;context:string;nodes:GraphNode[];layoutIds:string[];groups:GraphEdgeGroup[];edges:GraphEdge[];choices:GraphNode[];
  maxNodes:number;omitted:number;incoming:number;outgoing:number;connections:GraphEdge[];counts:Record<string,FileConnections>;containers:GraphNode[];files:string[];graphFiles:string[];
  blockedFiles:string[];blockedMetrics:number;namespaceTreeCounts:Record<string,number>;namespaceMetrics:Record<string,{visible:GraphEdge[];additions:GraphEdge[]}>;
}
export interface ViewOptions {focus?:string;context?:string;focusLink?:InspectionLink;contextLink?:InspectionLink;depth:number;direction:'in'|'out'|'both';kind:'graph'|'types';query:string;technical?:boolean}

// Wire rows are hydrated once at the client boundary; components share objects.
export interface ExplorerDictionary {id:string;offset:number;size:number;rows:(GraphNode|GraphEdge)[]}
export interface ExplorerWireView extends Omit<ExplorerView,'nodes'|'edges'|'choices'|'connections'|'containers'|'groups'|'namespaceMetrics'> {
  dictionary:ExplorerDictionary;navigationId:string;navigation?:Navigation;
  nodes:number[];edges:number[];choices:number[];connections:number[];containers:number[];
  groups:(Omit<GraphEdgeGroup,'metrics'> & {metrics:number[]})[];
  namespaceMetrics:Record<string,{visible:number[];additions:number[]}>;
}
export interface ExplorerOpened extends ExplorerSession {document:Inspection;resource:ExplorerResource;view?:ExplorerWireView}
