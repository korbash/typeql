import { Component, ElementRef, input, afterRenderEffect, viewChild } from '@angular/core';
import * as echarts from 'echarts/core';
import { BarChart, LineChart } from 'echarts/charts';
import { GridComponent, TooltipComponent, DataZoomComponent } from 'echarts/components';
import { CanvasRenderer } from 'echarts/renderers';
import type { Result } from './api';

echarts.use([BarChart, LineChart, GridComponent, TooltipComponent, DataZoomComponent, CanvasRenderer]);

@Component({
  selector: 'query-chart', standalone: true,
  template: '<div #canvas class="chart" role="img" aria-label="График результата запроса"></div>',
  styles: '.chart { width: 100%; height: 430px; }',
})
export class ChartComponent {
  result = input.required<Result>();
  x = input(0);
  y = input(1);
  type = input<'bar' | 'line' | 'area'>('bar');
  canvas = viewChild.required<ElementRef<HTMLDivElement>>('canvas');
  constructor() {
    afterRenderEffect(onCleanup => {
      const data = this.result(), x = this.x(), y = this.y(), type = this.type();
      const chart = echarts.init(this.canvas().nativeElement);
      chart.setOption({
        animation: false,
        color: ['#509ee3'],
        tooltip: { trigger: 'axis', renderMode: 'richText' },
        grid: { left: 72, right: 32, top: 35, bottom: 80 },
        xAxis: { type: 'category', data: data.rows.map((row,index) => x<0 ? String(index+1) : row[x] === null ? 'NULL' : String(row[x])), axisLabel: { color: '#66788a', hideOverlap: true }, axisLine: { lineStyle: { color: '#dbe3eb' } } },
        yAxis: { type: 'value', name: data.columns[y]?.displayName, axisLabel: { color: '#66788a' }, splitLine: { lineStyle: { color: '#edf1f5' } } },
        dataZoom: [{ type: 'inside' }, { type: 'slider', height: 20, bottom: 14 }],
        series: [{ type:type==='area'?'line':type, areaStyle:type==='area'?{opacity:0.18}:undefined, name: data.columns[y]?.displayName, data: data.rows.map(row => row[y] === null ? null : Number(row[y])), connectNulls: false, barMaxWidth: 48, itemStyle: { borderRadius: type === 'bar' ? [3, 3, 0, 0] : 0 } }],
      });
      const observer = new ResizeObserver(() => chart.resize());
      observer.observe(this.canvas().nativeElement);
      onCleanup(() => { observer.disconnect(); chart.dispose(); });
    });
  }
}
