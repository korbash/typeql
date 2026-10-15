import type { CatalogItem } from './api';

export interface CatalogNode {
  path: string; label: string; kind: 'folder' | 'file' | 'entry';
  children: CatalogNode[]; item?: CatalogItem;
}

export function catalogTree(items: CatalogItem[], search: string): CatalogNode[] {
  const roots: CatalogNode[] = [];
  const query = search.trim().toLowerCase();
  for (const item of items) {
    const source = item.sourcePath || `${item.group}/Без файла`;
    if (query && !`${item.name} ${source}`.toLowerCase().includes(query)) continue;
    let children = roots, path = '';
    const parts = source.split('/');
    for (let i = 0; i < parts.length; i++) {
      path += (path ? '/' : '') + parts[i];
      let node = children.find(child => child.path === path);
      if (!node) {
        node = { path, label: parts[i], kind: i === parts.length - 1 ? 'file' : 'folder', children: [] };
        children.push(node);
      }
      children = node.children;
    }
    children.push({ path: item.name, label: item.title, kind: 'entry', item, children: [] });
  }
  const sort = (nodes: CatalogNode[]) => {
    nodes.sort((a, b) => Number(a.kind !== 'folder') - Number(b.kind !== 'folder') || a.label.localeCompare(b.label));
    nodes.forEach(node => sort(node.children));
  };
  sort(roots);
  return roots;
}
