import type { InspectionLink, NamespaceExport } from '../../shared/inspection.ts';

function exportPath(alias: NamespaceExport) { return alias.path?.replace(/^namespaces\./,'') || alias.namespace+'.'+alias.name; }
export function namespaceHint(item: InspectionLink) {
  const aliases=item.nameAliases || [];
  const qualifiedOwner=aliases[0]?.path && item.displayName===exportPath(aliases[0]);
  return aliases.map(a => qualifiedOwner || aliases.filter(b=>b.namespace===a.namespace && b.name===a.name).length>1
    ? exportPath(a) : a.namespace+'.'+a.name).join('\n');
}
