import type { NamespaceEntry, NamespaceMetric } from './inspection.ts';
export interface NamespaceCounts {graphMetricCount?:number;metricCount:number;hiddenMetricCount:number;functionCount:number;hiddenFunctionCount:number}
export interface NamespaceTreeNode extends NamespaceCounts {key:string;name:string;kind:'folder'|'file'|'export'|'metric';children:NamespaceTreeNode[];entry?:NamespaceEntry|NamespaceMetric;source?:string}
