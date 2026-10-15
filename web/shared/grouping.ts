import type { Grouping } from './inspection.ts';

export function groupingColumns(grouping?: Grouping): Set<string> {
  return new Set(grouping?.branches.flatMap(branch => Object.keys(branch.flags)) || []);
}

// GROUPING flags, never null values, determine the semantic branch.
export function groupingType(grouping: Grouping | undefined, columns: { name: string }[], row: unknown[]): string | undefined {
  if (!grouping) return undefined;
  return grouping.branches.find(branch => Object.entries(branch.flags).every(([name, flag]) => {
    const index = columns.findIndex(column => column.name === name);
    const value = index < 0 ? undefined : row[index];
    return value !== null && value !== undefined && String(value) === String(flag);
  }))?.type.name;
}
