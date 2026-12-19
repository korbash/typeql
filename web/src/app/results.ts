import { Component, computed, input, output, signal } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { AgGridAngular } from 'ag-grid-angular';
import { AllCommunityModule, ModuleRegistry, themeQuartz } from 'ag-grid-community';
import type { ColDef, GetRowIdParams, SizeColumnsToFitGridStrategy, ValueFormatterParams } from 'ag-grid-community';
import type { Result } from './api';
import { ChartComponent } from './chart';
import { cellText, chartable, compareNumbers, resultWindow } from '../../shared/project';

ModuleRegistry.registerModules([AllCommunityModule]);
const numeric = (type: string) => /Integer|Float|Decimal|Number/.test(type);

@Component({
  selector:'query-results', standalone:true,
  imports:[FormsModule,AgGridAngular,ChartComponent],
  templateUrl:'./results.html',
})
export class QueryResults {
  result=input.required<Result>();
  maxRows=input.required<number>();
  more=output<number>();
  view=signal<'table'|'chart'>('table');
  hidden=signal(new Set<number>());
  quickFilter=signal('');
  rowEnd=signal<'first'|'last'>('first');
  rowCount=signal(50);
  chartX=signal<number|null>(null);
  chartY=signal<number|null>(null);
  chartType:'bar'|'line'|'area'='bar';
  readonly measures=computed(()=>this.result().columns.map((column,index)=>({...column,index}))
    .filter(c=>numeric(c.type)));
  readonly restricted=computed(()=>this.measures().some(c=>this.result().rows.some(row=>!chartable(row[c.index]))));
  readonly safeMeasures=computed(()=>this.measures().filter(c=>this.result().rows.some(row=>row[c.index]!=null) && this.result().rows.every(row=>chartable(row[c.index]))));
  readonly activeView=computed(()=>this.safeMeasures().length?this.view():'table');
  readonly y=computed(()=>this.safeMeasures().find(c=>c.index===this.chartY())?.index ?? this.safeMeasures()[0]?.index ?? 0);
  readonly x=computed(()=>this.chartX() ?? this.result().columns.findIndex((column,i)=>i!==this.y() && !numeric(column.type)));
  readonly visibleResult=computed(()=>resultWindow(this.result(),this.quickFilter(),this.rowEnd(),this.rowCount()));
  readonly gridHeight=computed(()=>Math.min(600,60+this.visibleResult().rowCount*42));
  readonly nextLimit=computed(()=>Math.min(this.maxRows(),Math.max(this.rowCount(),2*this.result().rows.length,1)));
  setRowCount(value:number|null) {
    this.rowCount.set(Math.max(1,Math.min(this.maxRows(),value!==null && Number.isFinite(value)?Math.floor(value):50)));
  }
  toggle(index:number) {
    const next=new Set(this.hidden());
    if(!next.delete(index) && next.size<this.result().columns.length-1)next.add(index);
    this.hidden.set(next);
  }
  readonly columns = computed<ColDef[]>(() => (this.result()?.columns || []).map<ColDef>((column, index) => ({
    field: 'c' + index, headerName: column.displayName, headerTooltip: column.type,
    hide: this.hidden().has(index),
    comparator: numeric(column.type) ? compareNumbers : undefined,
    type: numeric(column.type) ? 'numericColumn' : undefined,
    cellDataType: false,
    valueFormatter: ({ value }: ValueFormatterParams) => value === null ? '—' : cellText(value),
    tooltipValueGetter: params => params.value === null ? 'NULL — значение отсутствует' : cellText(params.value),
  })));
  readonly rows = computed(() => {
    const result = this.result();
    const indices = new Map(result?.rows.map((row, index) => [row, index] as const));
    return (this.visibleResult()?.rows || []).map(row => {
      const index = indices.get(row)!;
      return {
        ...Object.fromEntries(row.map((value, i) => ['c' + i, value])),
        __identity: result?.rowIdentities?.[index] ?? String(index),
      };
    });
  });
  readonly rowId = ({data}: GetRowIdParams<{__identity: string}>) => data.__identity;
  readonly theme = themeQuartz.withParams({
    accentColor: '#509ee3', backgroundColor: '#ffffff', foregroundColor: '#34465a',
    headerBackgroundColor: '#f8fafc', headerTextColor: '#526479', borderColor: '#e4eaf0',
    rowHoverColor: '#f1f7fd', fontFamily: 'Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif',
    fontSize: 13, headerFontSize: 12, headerFontWeight: 600, rowHeight: 42, headerHeight: 44,
    wrapperBorder: false, wrapperBorderRadius: 0, cellHorizontalPadding: 12,
  });
  readonly defaultColDef: ColDef = { sortable: true, resizable: true, minWidth: 29, width: 145, filter: false };

  // Keep the original initial fit (at least 145px), but allow manual resizing down to 29px.
  readonly autoSizeStrategy: SizeColumnsToFitGridStrategy = { type: 'fitGridWidth', defaultMinWidth: 145 };

}
