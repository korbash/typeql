export interface Definition { path: string; line: number }
export interface NamespaceExport { namespace: string; name: string; path?: string; definition?: Definition }
export interface NamespaceMetric { name: string; path: string; semanticId: string; definition?: Definition }
export interface NamespaceEntry extends Omit<NamespaceExport, "namespace"> { kind?: 'dimension'|'metric'|'function'; semanticId?: string; exportDefinition?: Definition; metrics?: NamespaceMetric[] }
export interface NamespaceCatalog { name: string; imports?: string[]; title?: string; description?: string; layer?: string; metricCount?: number; functionCount?: number; exports: NamespaceEntry[] }
export interface InspectionLink { namespace?: string; displayName?: string; exports?: NamespaceExport[]; nameAliases?: NamespaceExport[]; semanticId?: string; name: string; named?: boolean; kind?: string; literal?: string | number | boolean; literalBase?: string; path?: string; reference?: string; definition?: Definition; operator?: string; description?: string; parts?: InspectionLink[]; fieldNames?: string[] }
export interface FunctionParameter {
  name: string; kind: 'value' | 'metric' | 'dimension' | 'predicate'; type?: InspectionLink;
  description?: string; default?: any; optional: boolean; hasDefault?: boolean; min?: number; max?: number; choices: InspectionLink[];
}
export interface Configuration {
  path: string; arguments: Record<string, any>; signature?: Inspection; code: string;
}
export interface RelatedModel extends InspectionLink {
  access?: { projection: string[]; applicability: 'full' | 'partial' }[];
  description?: string;
  metrics: InspectionLink[];
  nearest?: boolean;
}
export interface LiteralVariant { value: string | number | boolean; fields: Record<string, string | number | boolean> }
export interface SetStructure { dimension: InspectionLink; operation: string; field?: string; literal?: string | number | boolean; children: SetStructure[]; truncated?: boolean }
export interface Construction { operation: string; name?: string; reference?: InspectionLink; expression?: string; children: Construction[]; truncated?: boolean }
export interface ScopedMetric extends InspectionLink {
  domain: InspectionLink; result: InspectionLink; relation: 'direct' | 'inherited' | 'partial';
  status: 'selected' | 'shadowed' | 'ambiguous' | 'available'; origin: string; priority: number;
  distance?: number; reason?: string;
  projection: string[]; description?: string; export?: { path: string; module?: string };
  scope?: { path: string; line: number; first?: number; last?: number };
}
export interface RelatedModels {
  same: RelatedModel[];
  broader: RelatedModel[];
  narrower: RelatedModel[];
  overlapping: RelatedModel[];
}
export interface Grouping { branches: { type: InspectionLink; flags: Record<string, number> }[] }
export interface Inspection {
  generation?: string;
  identityReference?: boolean;
  namespace?: string; displayName?: string; exports?: NamespaceExport[]; nameAliases?: NamespaceExport[]; semanticId?: string; namespaces?: NamespaceCatalog[];
  literalVariants?: LiteralVariant[];
  grouping?: Grouping;
  version: 1;
  name: string;
  kind: 'dimension' | 'metric' | 'function' | 'fact';
  description?: string;
  path?: string;
  member?: string;
  typeLabel: string;
  types: InspectionLink[];
  alternatives?: InspectionLink[];
  related?: RelatedModels;
  definition?: Definition;
  source?: InspectionLink;
  sourceFiles?: Record<string, string>;
  usageCode?: { path: string; line: number; focusLine: number; code: string };
  sourceCode?: { path: string; line: number; focusLine: number; code: string };
  formula?: { code: string; language: string; dependencies: InspectionLink[] };
  metrics: Inspection[];
  functions: { name: string; capability: string; kind: string; description?: string }[];
  commonFunctions: { name: string; capability: string; kind: string; description?: string }[];
  unused?: boolean;
  parameters?: FunctionParameter[];
  argumentStyle?: "lua";
  nullable?: boolean;
  groupKey?: boolean;
  invertible?: boolean;
  origin?: string;
  applicability?: "full" | "partial" | "ambiguous";
  error?: string;
  projection?: string[];
  components?: Record<string, InspectionLink>;
  callables?: Inspection[];
  structure?: SetStructure;
  construction?: Construction;
  scope?: { mode?: string; path?: string; line?: number; coverage: string };
  scopeGroups?: { key: string; title: string; metrics: ScopedMetric[] }[];
  interfaceError?: string;
  references?: Record<string, Inspection>;
  referencesTruncated?: boolean;
}
