import { navigationAddress } from '../../shared/address';
import { namespaceHint } from './namespace-resolution';
import { Component, input, output } from '@angular/core';
import { JsonPipe, NgTemplateOutlet } from '@angular/common';
import type { Inspection, InspectionLink, RelatedModel } from '../../shared/inspection';
import { SemanticExplorer } from './semantic-explorer';
import { TypeExpression } from './type-expression';
import { TypeReference } from './type-reference';
import { LuaCode } from './lua-code';
import { LiteralVariants, variantsOf } from './literal-variants';

@Component({
  selector: 'model-inspection', standalone: true, imports: [JsonPipe, NgTemplateOutlet, SemanticExplorer, TypeExpression, TypeReference, LuaCode, LiteralVariants],
  template: `
    <section class="inspection-card" aria-label="Описание dimension или метрики">
      <header class="inspection-header">
        <div class="inspection-heading-row">
          <div class="inspection-identity"><span class="inspection-kind">{{ kindLabel() }}</span><h1>{{ title() || document().name }}</h1></div>
          <div class="inspection-heading-actions">
            <button class="inspection-open-file" (click)="openFile.emit()">Open File…</button>
          </div>
        </div>
        <div class="model-signature" aria-label="Размерность">
          @if (document().kind === 'metric' && document().source; as source) {
            <type-expression [links]="[source]" [objectUrl]="objectUrl()" (navigate)="navigate.emit($event)" /><span class="type-operator"> → </span>
          }
          @if (signaturePrefix()) { <span class="type-operator">{{ signaturePrefix() }}</span> }
          <type-expression [links]="signatureLinks()" [objectUrl]="objectUrl()" (navigate)="navigate.emit($event)" />
        </div>
      </header>
      @if (document().description) { <p class="model-description">{{ document().description }}</p> }
      @if (parentUrl()) { <a class="inspection-parent" [href]="parentUrl()" (click)="follow($event, parentUrl())">↑ {{ parentName() }}</a> }
      <ng-content />
      @if (document().saved) { <p>Логическое объявление. SQL и данные пока недоступны.</p> }
      @if (document().cellFormula; as formula) { <details><summary>Формула ячейки</summary><pre>{{ formula | json }}</pre></details> }
      @if (literalVariants().length) { <literal-variants [document]="document()" /> }
      @if (!relationshipsPending() && hasRelated()) {
        <section class="related-models" aria-label="Связанные dimensions и метрики">
          <h2>Связанные dimensions и метрики</h2>
          <div class="related-groups">
            @for (group of relatedGroups; track group.key) {
              @if (document().related?.[group.key]; as entries) {
                @if (entries.length) {
                  <div class="related-group" [attr.aria-label]="group.title">
                    <h3>{{ group.title }} <span>{{ visibleRelations(entries).length }}@if (visibleRelations(entries).length < entries.length) { / {{ entries.length }}}</span></h3>
                    <p>{{ group.description }}</p>
                    @if (group.key === 'broader' || group.key === 'narrower') { <label class="related-toggle"><input type="checkbox" [checked]="allRelations" (change)="allRelations = !allRelations"> Все уровни</label> }
                    @for (model of visibleRelations(entries); track model.path) {
                      <div class="related-model">
                        <type-reference [link]="model" [objectUrl]="objectUrl()" [inspect]="inspectOnly()" (navigate)="navigate.emit($event)" />
                        @for (access of model.access; track $index) {
                          <small> · через .{{ access.projection.join('.') }} · {{ access.applicability === 'full' ? 'метрики применимы полностью' : 'метрики применимы частично' }}</small>
                        }
                        @if (model.metrics.length) {
                          <details><summary [attr.aria-label]="'Метрики dimension ' + model.name">Метрики · {{ model.metrics.length }}</summary>
                            <div class="related-metrics">
                              @for (entry of model.metrics; track entry.path) {
                                <a [title]="namespaceHint(entry)" [href]="url(entry)" (click)="follow($event, url(entry))">{{ entry.displayName || entry.name }}</a>
                              }
                            </div>
                          </details>
                        }
                      </div>
                    }
                  </div>
                }
              }
            }
          </div>
        </section>
      }
      <div class="inspection-workspace">
      <div class="inspection-main">
      @if (mainCode(); as code) {
        <section class="computation-code" aria-label="Вычисление данных">
          <div class="code-heading"><h2>{{ document().usageCode ? 'В месте использования' : document().kind === 'metric' && document().formula ? 'Выражение' : 'Объявление' }}</h2><span>Lua</span></div>
          <lua-code [code]="code" [source]="codeSource()" [objectUrl]="objectUrl()" />
          @if (codeSource(); as source) { <div class="code-location">{{ source.path }}:{{ source.focusLine }}</div> }
        </section>
      }
      @if (!relationshipsPending() && document().metrics.length) {
        <div class="metric-list" aria-label="Метрики">
          <div class="metric-list-heading"><span>Метрика</span><span>Тип</span><span>Описание</span></div>
          @for (entry of document().metrics; track $index) {
            <div class="metric-entry">
              <div class="metric-entry-heading">
                <a class="metric-name" [title]="namespaceHint(entry)" [href]="metricUrl(entry)" (click)="follow($event, metricUrl(entry))">{{ entry.displayName || entry.name }}</a>
                <span class="metric-type"><ng-container *ngTemplateOutlet="typeLinks; context: { $implicit: entry }" /></span>
                <span class="metric-description">{{ entry.description }} @if (entry.origin) { <small>{{ entry.applicability }} · {{ entry.groupKey ? 'ключ группировки' : entry.origin }} @if (entry.projection?.length) { · .{{ entry.projection.join(".") }} }</small> } @if (entry.error) { <small role="alert">{{ entry.error }}</small> }</span>
              </div>
              <ng-container *ngTemplateOutlet="formula; context: { $implicit: entry }" />
            </div>
          }
        </div>
      }
      @if (!relationshipsPending() && document().callables?.length) {
        <div class="callable-list" aria-label="Параметризованные метрики">
          <h2>Параметризованные метрики</h2>
          @for (fn of document().callables; track fn.path) {
            <a [title]="namespaceHint(fn)" [href]="url(fn)" (click)="follow($event, url(fn))">{{ fn.displayName || fn.name }}({{ parameterNames(fn) }})</a>
          }
        </div>
      }
      @if (document().functions.length || document().commonFunctions.length) {
        <section class="semantic-section" aria-label="Методы по происхождению"><h2>Методы и операции</h2>
          @for (group of methodGroups(); track group.key) {
            <details class="scope-group"><summary>{{ group.title }} · {{ group.entries.length }} @if (group.type) { · <a [href]="'/m/types.' + group.type" (click)="follow($event, '/m/types.' + group.type)">{{ group.type }}</a> }</summary>
              <div class="function-list">@for (fn of group.entries; track fn.name) { <details><summary><code>{{ fn.kind === 'operator' ? fn.name : ':' + fn.name + '(…)' }}</code></summary><p>{{ fn.description || 'Операция доступна для этого значения.' }}</p><small>{{ fn.capability }}</small></details> }</div>
            </details>
          }
        </section>
      }
      </div>
      @if (document().scopeGroups?.length || document().interfaceError) {
        <aside class="inspection-sidebar"><semantic-explorer [document]="document()" [objectUrl]="objectUrl()" (navigate)="navigate.emit($event)" /></aside>
      }
      </div>
    </section>
    <ng-template #typeLinks let-entry>
      <type-expression [links]="entry.types" [objectUrl]="objectUrl()" (navigate)="navigate.emit($event)" />
    </ng-template>
    <ng-template #formula let-entry>
      @if (entry.formula?.code) {
        <details class="metric-code">
          <summary [attr.aria-label]="'Код метрики ' + entry.name">Код</summary>
          <div class="metric-code-content">
            @if (entry.sourceCode; as source) {
              <lua-code [code]="source.code" [source]="source" [objectUrl]="objectUrl()" />
            } @else {
              <span class="formula-label">Выражение TypeQL</span>
              <lua-code [code]="entry.formula.code" />
            }
            @if (entry.formula.dependencies.length) {
              <div class="metric-dependencies"><span>Зависит от</span>
                @for (dependency of entry.formula.dependencies; track $index) {
                  @if (dependency.path) { <a [href]="url(dependency)" (click)="follow($event, url(dependency))">{{ dependency.name }}</a> }
                  @else { <span>{{ dependency.name }}</span> }
                }
              </div>
            }
            @if (!entry.sourceCode && entry.definition; as definition) {
              <div class="source-location">{{ definition.path.replace('./', '') }}:{{ definition.line }}</div>
            }
          </div>
        </details>
      }
    </ng-template>
  `,
})
export class InspectionCard {
  namespaceHint = namespaceHint;
  openFile = output<void>();
  allRelations = false;
  visibleRelations(entries: RelatedModel[]) { return this.allRelations ? entries : entries.filter(entry=>entry.nearest!==false); }
  methodGroups() {
    const groups = new Map<string, { key: string; title: string; type?: string; entries: Inspection['functions'] }>();
    const types: Record<string, string> = { string: 'String', number: 'Number', boolean: 'Bool', datetime: 'Time', date: 'Day', hour: 'Hour', day: 'Day', week: 'Week', month: 'Month', year: 'Year' };
    const labels: Record<string, string> = { symbol: 'Описание и параметры', nullable: 'Значения и Null', aggregate_any: 'Подсчёт и уникальность', dimension: 'Итоги и ранжирование', comparable: 'Равенство и принадлежность', ordered: 'Порядок и экстремумы', dimensions: 'Операции dimensions', record: 'Метрики записей', row_transform: 'Преобразования множеств', pair: 'Проекции пар' };
    for (const [origin, entries] of [['specific', this.document().functions], ['common', this.document().commonFunctions]] as const) {
      for (const entry of entries) {
        const capability = entry.capability || 'typeql.dimensions';
        const key = origin + ':' + capability;
        const type = types[capability.replace('typeql.', '')];
        if (!groups.has(key)) groups.set(key, { key, title: origin === 'common' ? labels[capability.replace('typeql.', '')] || capability : type ? 'Операции множества ' + type : 'Операции текущего значения', type, entries: [] });
        groups.get(key)!.entries.push(entry);
      }
    }
    return [...groups.values()];
  }
  readonly relatedGroups = [
    { key: 'narrower', title: 'Более частные', description: 'Подмножества текущей размерности, компоненты произведения и их подмножества.' },
    { key: 'broader', title: 'Более общие', description: 'Более общие области метрик для текущей размерности или её компонентов.' },
    { key: 'same', title: 'Та же размерность', description: 'Метрики на том же источнике.' },
    { key: 'overlapping', title: 'Пересекающиеся', description: 'Есть общие элементы с текущей размерностью или её компонентами.' },
  ] as const;
  title = input('');
  document = input.required<Inspection>();
  relationshipsPending = input(false);
  kindLabel() { return ({ dimension: 'Dimension', metric: 'Метрика', function: 'Функция', fact: 'Факт' })[this.document().kind]; }
  signaturePrefix() {
    const d = this.document();
    if (d.kind === 'dimension' && this.literalVariants().length) return '⊆';
    return d.structure?.operation === 'refinement' && d.types.length === 1 && d.types[0].name === d.name ? '⊆' : '';
  }
  signatureLinks(): InspectionLink[] {
    const d = this.document(), structure = d.structure;
    if (d.kind === 'dimension' && this.literalVariants().length) {
      let leaf = structure;
      while (leaf?.operation === 'union') leaf = leaf.children[0];
      if (leaf?.operation === 'literal' && leaf.children[0]) return [leaf.children[0].dimension];
      const names: Record<string, string> = { string: 'String', number: 'Number', boolean: 'Bool' };
      const name = names[typeof this.literalVariants()[0].value];
      return name ? [{ name, path: 'types.' + name, kind: 'atom' }] : d.types;
    }
    if (structure && d.types.length === 1 && d.types[0].name === d.name && structure.children.length) {
      if (structure.operation === 'refinement') return [structure.children[0].dimension];
      if (['union', 'intersection', 'product', 'not'].includes(structure.operation)) return [{ name: d.typeLabel, operator: structure.operation, fieldNames: structure.children.every(child => child.field) ? structure.children.map(child => child.field!) : undefined, parts: structure.children.map(child => child.dimension) }];
    }
    return d.types;
  }
  literalVariants() { return variantsOf(this.document()); }
  codeSource() { return this.document().usageCode || this.document().sourceCode; }
  mainCode() {
    const d = this.document();
    return d.usageCode?.code || d.sourceCode?.code || d.formula?.code;
  }
  objectUrl = input('');
  navigate = output<string>();
  parameterNames(fn: Inspection) { return fn.parameters?.filter(p => !p.hasDefault && p.default === undefined).map(p => p.name).join(', ') || ''; }
  hasRelated() { return this.relatedGroups.some(group => !!this.document().related?.[group.key].length); }
  inspectOnly() { return new URLSearchParams(location.search).get('inspect') === '1'; }
  url(link: InspectionLink) { return navigationAddress(link.path,this.objectUrl(),{inspect:this.inspectOnly()?'1':undefined,ref:link.path?undefined:link.reference}); }
  metricUrl(entry: Inspection) {
    const reference=new URLSearchParams(location.search).get('ref');
    return entry.path ? this.url(entry) : navigationAddress(undefined,this.objectUrl(),{metric:entry.member || entry.name,ref:reference,inspect:reference || this.inspectOnly()?'1':undefined});
  }
  parentUrl() {
    const path = this.document().path;
    if (path && path.split('.').length > 2) return this.url({ name: '', path: path.slice(0, path.lastIndexOf('.')) });
    const reference=new URLSearchParams(location.search).get('ref');
    return this.document().member ? navigationAddress(undefined,this.objectUrl(),{ref:reference,inspect:reference || this.inspectOnly()?'1':undefined}) : '';
  }
  parentName() {
    const path = this.document().path?.split('.');
    return path && path.length > 2 ? path[path.length - 2] : 'Dimension';
  }
  follow(event: MouseEvent, url: string) {
    if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault(); this.navigate.emit(url);
  }
}
