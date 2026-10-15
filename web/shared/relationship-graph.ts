import type { InspectionLink, NamespaceCatalog } from './inspection.ts';
export interface TypeDeclaration extends InspectionLink {
  /** False for grouped result interfaces: their names do not name the key type. */
  typeAlias?: boolean;
}
export interface RelationshipNode extends InspectionLink { id: string; aliases?: string[]; declarations?: TypeDeclaration[] }
export interface RelationshipEdge extends InspectionLink {
  identityReference?: boolean;
  id: string; source: string; target: string; file: string;
  invertible?: boolean; applicability?: string; projection?: string[]; status?: string;
}
export interface RelationshipGraph {
  namespaces?: NamespaceCatalog[];
  typeEdges?: RelationshipEdge[];
  version: 1; nodes: RelationshipNode[]; edges: RelationshipEdge[];
  coverage: 'project-declarations' | 'snapshot';
}
