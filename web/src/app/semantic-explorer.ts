import { Component, input, output, signal } from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { TypeExpression } from './type-expression';
import type { Inspection, ScopedMetric } from '../../shared/inspection';

@Component({
  selector: 'semantic-explorer', standalone: true, imports: [NgTemplateOutlet, TypeExpression],
  template: `
    @if (document().scopeGroups?.length) {
      <section class="semantic-section" aria-label="Области видимости метрик">
        <h2>Области видимости</h2>
        @if (document().scope; as scope) {
          <p>{{ scope.mode === 'editor' ? 'Контекст редактора' : 'Контекст объявления' }}@if (scope.path) { · <code>{{ scope.path }}:{{ scope.line }}</code> }</p>
        }
        <input class="semantic-search" type="search" aria-label="Поиск метрик по областям" placeholder="Имя, множество или модуль…" [value]="search()" (input)="search.set($any($event.target).value)">
        @for (group of document().scopeGroups; track group.key) {
          <details class="scope-group" [open]="group.key === 'local' || !!search()">
            <summary>{{ group.title }} <span>{{ filtered(group.metrics).length }}</span></summary>
            @if (group.key === 'available') {
              <p>Подходящие экспорты уже построенного проекта, отсутствующие в этой области. Подключите экспортированный объект из того же графа проекта. Файлы, которые проект ещё не загружал, в этот список не входят.</p>
            }
            @for (entry of shown(group.key, group.metrics); track $index) {
              <article class="scoped-metric">
                <div class="scope-metric-title"><ng-container *ngTemplateOutlet="reference; context: { $implicit: entry }" />
                  <span class="semantic-badge" [class.selected]="entry.status === 'selected'">{{ statuses[entry.status] }}</span>
                  <span>{{ relations[entry.relation] }}</span>
                </div>
                <div class="scope-signature"><ng-container *ngTemplateOutlet="reference; context: { $implicit: entry.domain }" /> → <ng-container *ngTemplateOutlet="reference; context: { $implicit: entry.result }" />
                  @if (entry.projection.length) { <code>через .{{ entry.projection.join('.') }}</code> }
                </div>
                @if (entry.description) { <p>{{ entry.description }}</p> }
                @if (entry.reason) { <p>{{ entry.reason }}</p> }
                @if (entry.distance !== undefined) { <small>{{ entry.distance === 0 ? 'Та же лексическая область' : 'Шагов к внешней области: ' + entry.distance }}</small> }
                @if (entry.scope; as scope) { <small>{{ scope.path }}:{{ scope.line }} @if (scope.first) { · область {{ scope.first }}–{{ scope.last }} }</small> }
                @if (entry.status === 'available' && entry.export; as exp) { <small>Экспорт: <code>{{ exp.path }}</code> @if (exp.module) { · модуль <code>{{ exp.module }}</code> }</small> }
              </article>
            }
            @if (filtered(group.metrics).length > limit(group.key)) { <button type="button" class="semantic-more" (click)="expand(group.key)">Показать ещё {{ filtered(group.metrics).length - limit(group.key) }}</button> }
          </details>
        }
      </section>
    }
    @if (document().interfaceError) { <p role="alert">{{ document().interfaceError }}</p> }
    @if (document().referencesTruncated) { <p>В ссылке сохранены первые 32 локальных описания. Для остальных создайте ссылку из их hover.</p> }
    <ng-template #reference let-ref>
      <type-expression [links]="[ref]" [objectUrl]="objectUrl()" (navigate)="navigate.emit($event)" />
    </ng-template>
  `,
})
export class SemanticExplorer {
  document = input.required<Inspection>();
  objectUrl = input('');
  navigate = output<string>();
  search = signal('');
  limits = signal<Record<string, number>>({});
  readonly statuses = { selected: 'Выбрана', shadowed: 'Уступает приоритет', ambiguous: 'Неоднозначность', available: 'Вне области' };
  readonly relations = { direct: 'Прямая', inherited: 'От более общего множества', partial: 'Частично применима · возможен Null' };
  filtered(entries: ScopedMetric[]) {
    const query = this.search().trim().toLocaleLowerCase();
    return query ? entries.filter(e => [e.name, e.domain.name, e.result.name, e.scope?.path, e.export?.module].join(' ').toLocaleLowerCase().includes(query)) : entries;
  }
  limit(key: string) { return this.limits()[key] || 12; }
  shown(key: string, entries: ScopedMetric[]) { return this.filtered(entries).slice(0, this.limit(key)); }
  expand(key: string) { this.limits.update(value => ({ ...value, [key]: this.limit(key) + 100 })); }
}
