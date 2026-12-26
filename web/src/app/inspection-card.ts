import { metricPath } from '../../shared/project';
import { navigationAddress, objectAddress } from '../../shared/address';
import type { ViewOptions } from '../../shared/explorer';
import { namespaceHint } from './namespace-resolution';
import { Component, input, output } from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import type { Inspection, InspectionLink, RelatedModel } from '../../shared/inspection';
import { SemanticExplorer } from './semantic-explorer';
import { TypeExpression } from './type-expression';
import { TypeReference } from './type-reference';
import { LuaCode } from './lua-code';
import { LiteralVariants, variantsOf } from './literal-variants';

export function inspectionSource(document: Inspection, view: ViewOptions['formulaView']) {
  if (document.saved) return view === 'source' ? document.sourceCode : undefined;
  return document.usageCode || document.sourceCode;
}

@Component({
  selector: 'model-inspection', standalone: true, imports: [NgTemplateOutlet, SemanticExplorer, TypeExpression, TypeReference, LuaCode, LiteralVariants],
  template: `
    <section class="inspection-card" aria-label="Описание dimension или метрики">
      <header class="inspection-header">
        <div class="inspection-heading-row">
          <div class="inspection-identity"><span class="inspection-kind">{{ kindLabel() }}</span><h1>{{ title() || document().name }}</h1></div>
          <div class="inspection-heading-actions">
            <ng-content select=".open-data" />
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
                    @for (model of visibleRelations(entries); track model.path ?? model.reference ?? model) {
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
      @let expression = document().formula;
      @let snippet = codeSource();
      @if (document().saved || expression?.code || snippet?.code) {
        <section class="computation-code" aria-label="Вычисление данных">
          <div class="code-heading">
            @if (document().saved) {
              <h2>Формула</h2>
              <div class="view-tabs" role="group" aria-label="Представление формулы">
                @for (view of formulaViews; track view.key) {
                  <button type="button" [class.selected]="formulaView() === view.key" [attr.aria-pressed]="formulaView() === view.key"
                    (click)="showFormula(view.key)">{{ view.title }}</button>
                }
              </div>
            } @else {
              <h2>{{ document().usageCode ? 'В месте использования' : expression ? 'Выражение' : 'Объявление' }}</h2>
            }
            <span>{{ snippet || formulaView() === 'source' ? 'Lua' : expression?.language }}</span>
          </div>
          @if (snippet?.code) {
            <lua-code [code]="snippet.code" [source]="snippet" />
          } @else if (formulaView() === 'source') {
            <p class="formula-note" role="status">Исходный код недоступен.</p>
          } @else if (expression?.code) {
            <pre class="lua-source formula-source" tabindex="0" aria-label="Формула TypeQL"><code>{{ expression.code }}</code></pre>
            @if (expression.truncated) {
              <p class="formula-note" role="status">Формула показана частично.</p>
            }
            <ng-container *ngTemplateOutlet="dependencies; context: { $implicit: expression.dependencies }" />
          } @else {
            <p class="formula-note" role="status">Формула недоступна.</p>
          }
        </section>
      }
      @if (!relationshipsPending() && document().metrics.length) {
        <div class="metric-list" aria-label="Метрики">
          <div class="metric-list-heading"><span>Метрика</span><span>Тип</span><span>Описание</span></div>
          @for (entry of document().metrics; track $index) {
            <div class="metric-entry">
              <div class="metric-entry-heading">
                @if (metricUrl(entry); as href) {
                  <a class="metric-name" [title]="namespaceHint(entry)" [href]="href" (click)="follow($event, href)">{{ entry.displayName || entry.name }}</a>
                } @else {
                  <span class="metric-name" [title]="namespaceHint(entry)">{{ entry.displayName || entry.name }}</span>
                }
                <span class="metric-type"><ng-container *ngTemplateOutlet="typeLinks; context: { $implicit: entry }" /></span>
                <span class="metric-description">{{ entry.description }} @if (entry.origin) { <small>{{ entry.applicability }} · {{ entry.origin }} @if (entry.projection?.length) { · .{{ entry.projection.join(".") }} }</small> } @if (entry.error) { <small role="alert">{{ entry.error }}</small> }</span>
              </div>
              @if (!document().saved) { <ng-container *ngTemplateOutlet="formula; context: { $implicit: entry }" /> }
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
    <ng-template #dependencies let-links>
      @if (links.length) {
        <div class="metric-dependencies"><span>Зависит от</span>
          @for (dependency of links; track $index) {
            @if (dependency.saved || !document().saved && dependency.path) {
              <a [href]="url(dependency)" (click)="follow($event, url(dependency))">{{ dependency.displayName || dependency.name }}</a>
            } @else { <span>{{ dependency.displayName || dependency.name }}</span> }
          }
        </div>
      }
    </ng-template>
    <ng-template #formula let-entry>
      @if (entry.formula?.code) {
        <details class="metric-code">
          <summary [attr.aria-label]="'Код метрики ' + entry.name">Код</summary>
          <div class="metric-code-content">
            @if (entry.sourceCode; as source) {
              <lua-code [code]="source.code" [source]="source" />
            } @else {
              <span class="formula-label">Выражение TypeQL</span>
              <lua-code [code]="entry.formula.code" />
            }
            <ng-container *ngTemplateOutlet="dependencies; context: { $implicit: entry.formula.dependencies }" />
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
  formulaView = input<ViewOptions['formulaView']>();
  readonly formulaViews = [
    { key: 'compact', title: 'Краткая' },
    { key: 'expanded', title: 'Раскрытая' },
    { key: 'source', title: 'Исходный код' },
  ] as const;
  showFormula(view: NonNullable<ViewOptions['formulaView']>) {
    if (this.formulaView() === view) return;
    const url = new URL(location.href);
    if (view === 'compact') url.searchParams.delete('formulaView');
    else url.searchParams.set('formulaView', view);
    this.navigate.emit(url.pathname + url.search);
  }
  codeSource() { return inspectionSource(this.document(), this.formulaView()); }
  objectUrl = input('');
  navigate = output<string>();
  parameterNames(fn: Inspection) { return fn.parameters?.filter(p => !p.hasDefault && p.default === undefined).map(p => p.name).join(', ') || ''; }
  hasRelated() { return this.relatedGroups.some(group => !!this.document().related?.[group.key].length); }
  inspectOnly() { return new URLSearchParams(location.search).get('inspect') === '1'; }
  url(link: InspectionLink) {
    if (link.saved?.domain && !this.objectUrl().startsWith('/c/')) return metricPath(link.saved);
    if (link.saved) return objectAddress({ saved: link.saved }) + '?inspect=1';
    return navigationAddress(link.path,this.objectUrl(),{inspect:this.inspectOnly()?'1':undefined,ref:link.path?undefined:link.reference});
  }
  metricUrl(entry: Inspection) {
    if (entry.saved) return this.url(entry);
    if (this.document().saved) return '';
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
