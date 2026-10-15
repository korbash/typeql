import type { NamespaceCatalog, NamespaceEntry, NamespaceMetric } from '../../shared/inspection.ts';
import type { NamespaceTreeNode } from '../../shared/namespace-navigation.ts';
export type { NamespaceCounts, NamespaceTreeNode } from '../../shared/namespace-navigation.ts';
/** Search and layer grouping affect navigation only; Rust supplies the counts. */
export function filterNamespaceTree(nodes:NamespaceTreeNode[],namespace:NamespaceCatalog,query:string,graphCounts?:Record<string,number>):NamespaceTreeNode[] {
  const decorate=(nodes:NamespaceTreeNode[]):NamespaceTreeNode[]=>nodes.map(n=>({...n,graphMetricCount:graphCounts?.[n.key],children:decorate(n.children)}));
  const prepared=decorate(nodes),needle=query.trim().toLowerCase();
  if(!needle || [namespace.name,namespace.title,namespace.description].join(' ').toLowerCase().includes(needle))return prepared;
  const filter=(nodes:NamespaceTreeNode[]):NamespaceTreeNode[]=>nodes.flatMap(n=>{if((n.name+' '+(n.source||'')).toLowerCase().includes(needle))return [n];const children=filter(n.children);return children.length?[{...n,children}]:[];});
  return filter(prepared);
}

export const namespaceLayers=[
  {id:'base',title:'Base',description:'Исходные факты, связи и постулированные значения'},
  {id:'physical',title:'Physical tables',description:'Физические таблицы и привязки хранения'},
  {id:'semantic',title:'Semantic layer',description:'Вычисляемые метрики и представления'},
  {id:'other',title:'Другие неймспейсы',description:''},
];

/** Every namespace appears in exactly one group, including custom layer names. */
export function groupNamespacesByLayer(namespaces:readonly NamespaceCatalog[]) {
  const known=new Set(namespaceLayers.map(layer=>layer.id));
  return namespaceLayers.map(layer=>({...layer,namespaces:namespaces.filter(ns=>
    (known.has(ns.layer || '') ? ns.layer : 'other')===layer.id),
  })).filter(layer=>layer.namespaces.length);
}
