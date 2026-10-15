import { navigationAddress } from '../../shared/address';
import { Component, inject, input, output, signal } from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import type { InspectionLink } from '../../shared/inspection';
import { TypeReference } from './type-reference';
import { ExplorerState } from './explorer-state';

@Component({
  selector: 'type-expression', standalone: true, imports: [NgTemplateOutlet, TypeReference],
  template: `
    @for (part of resolved(); track $index) {
      @if ($index) { <span class="type-operator"> | </span> }
      <ng-container *ngTemplateOutlet="expression; context: { $implicit: part }" />
    }
    <ng-template #expression let-part>
      @if (part.parts?.length) {
        @if (part.operator === 'not') { <span class="type-operator">~</span> }
        <span class="type-operator">{{ part.fieldNames ? "{" : "(" }}</span>@for (child of part.parts; track $index) {
          @if ($index) { <span class="type-operator">{{ part.fieldNames ? ", " : separator(part.operator) }}</span> }
          @if (part.fieldNames) { <span>{{ part.fieldNames[$index] }}: </span> }
          <ng-container *ngTemplateOutlet="expression; context: { $implicit: child }" />
        }<span class="type-operator">{{ part.fieldNames ? "}" : ")" }}</span>
      } @else if (part.path || part.reference) {
        <span class="type-token" (mouseenter)="hint.set(part)" (mouseleave)="hint.set(null)" (focusin)="hint.set(part)" (focusout)="hint.set(null)"><type-reference [link]="part" [objectUrl]="objectUrl()" [compact]="true" (navigate)="navigate.emit($event)" />
          @if (hint() === part && !state.resolveType(part).known) { <span class="type-hint" role="tooltip"><strong>{{ part.name }}</strong>
            <span>{{ part.description || labels[part.kind] || 'Dimension' }}</span>
            @if (part.definition) { <code>{{ part.definition.path }}:{{ part.definition.line }}</code> }
            <small>Нажмите, чтобы открыть описание →</small>
          </span> }
        </span>
      } @else { <span>{{ part.name }}</span> }
    </ng-template>
  `,
})
export class TypeExpression {
  state = inject(ExplorerState);
  links = input<InspectionLink[]>([]);
  objectUrl = input('');
  navigate = output<string>();
  hint = signal<InspectionLink | null>(null);
  readonly labels: Record<string, string> = { atom: 'Базовое множество', refinement: 'Подмножество', union: 'Объединение', product: 'Декартово произведение', literal: 'Значение', null: 'Null', empty: 'Пустое множество' };
  resolved = this.links;
  separator(operator?: string) { return operator === 'product' ? ' × ' : operator === 'intersection' ? ' & ' : ' | '; }
  url(link: InspectionLink) { return navigationAddress(link.path,this.objectUrl(),{inspect:'1',ref:link.path?undefined:link.reference}); }
  follow(event: MouseEvent, url: string) {
    if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault(); event.stopPropagation(); this.navigate.emit(url);
  }
}
