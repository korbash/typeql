import { navigationAddress, objectAddress } from '../../shared/address';
import { namespaceHint } from './namespace-resolution';
import { Component, computed, inject, input, output, signal } from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import type { InspectionLink } from '../../shared/inspection';
import { ExplorerState, sourcePath } from './explorer-state';

@Component({
  selector: 'type-reference', standalone: true, imports: [NgTemplateOutlet],
  template: `
    @if(resolution().known) {
      @if(compact() && resolution().candidates.length > 1 && !state.namespaces().length) {
        <span class="type-choice"><button class="type-choice-trigger" [attr.aria-expanded]="expanded()" [title]="resolution().conflict ? 'Конфликт типов: выберите объявление' : 'Выберите объявление типа'" (click)="expanded.set(!expanded())">{{link().name}}</button>
          @if(resolution().conflict) { <span role="alert" class="type-conflict">Конфликт типа: выберите объявление.</span> }
          @if(expanded()) { <span class="type-choice-panel" role="group" aria-label="Доступные объявления типа"><ng-container *ngTemplateOutlet="candidates" /></span> }
        </span>
      } @else { <ng-container *ngTemplateOutlet="candidates" /> }
    } @else if(link().saved || link().path || link().reference) {
      <a [href]="url(link())" [title]="namespaceHint(link())" (click)="follow($event,url(link()))">{{link().displayName || link().name}}</a>
    } @else { <span [title]="namespaceHint(link())">{{link().displayName || link().name}}</span> }
    <ng-template #candidates>
      @if(resolution().conflict) { <span class="type-conflict" role="alert">Конфликт типа «{{link().name}}»: разные типы в отмеченных файлах. Выберите одно объявление или отключите лишний файл.</span> }
      @for(candidate of resolution().candidates; track candidate.path) {
        <span class="type-candidate type-token" (mouseenter)="hint.set(candidate)" (mouseleave)="hint.set(null)" (focusin)="hint.set(candidate)" (focusout)="hint.set(null)"><a [href]="url(candidate)" [title]="candidate.description || candidate.path || candidate.name" (click)="follow($event,url(candidate))">{{candidate.name}}</a>
          @if(resolution().candidates.length > 1) { <small>{{candidate.path}} · {{source(candidate.definition?.path)}}</small> }
          @if(hint()===candidate) { <span class="type-hint" role="tooltip"><strong>{{candidate.name}}</strong><span>{{candidate.description || 'Dimension'}}</span>@for(alias of candidate.nameAliases || []; track $index) { <span>{{alias.namespace}}.{{alias.name}}</span> }@if(candidate.definition; as def) { <code>{{source(def.path)}}:{{def.line}}</code> }<small>Нажмите, чтобы открыть описание →</small></span> }
        </span>
      } @empty { <span class="type-unavailable" title="Объявления этого типа не подключены">{{link().name}} · не подключён</span> }
    </ng-template>
  `,
  styles: [`:host {display:inline;} .type-candidate {display:inline-flex;flex-direction:column;vertical-align:top;margin-right:.5em;} small {font-size:11px;color:var(--muted,#718096);font-weight:normal;} .type-conflict {display:block;color:#a35a16;font-size:12px;margin:4px 0;} .type-unavailable {color:var(--muted,#718096);} .type-choice {position:relative;display:inline-block;} .type-choice-trigger {border:0;background:none;padding:0;font:inherit;color:inherit;text-decoration:underline;text-decoration-style:dotted;cursor:pointer;} .type-choice-panel {position:absolute;z-index:20;top:100%;left:0;min-width:260px;padding:12px;border:1px solid #c6d8e6;border-radius:8px;background:var(--surface,#fff);box-shadow:0 8px 24px #20304022;} .type-choice-panel .type-candidate {display:flex;margin:6px 0;}`],
})
export class TypeReference {
  state = inject(ExplorerState);
  link = input.required<InspectionLink>(); objectUrl = input(''); navigate = output<string>();
  inspect = input(true);
  compact = input(false); expanded = signal(false);
  hint = signal<InspectionLink|null>(null);
  resolution = computed(() => this.state.resolveType(this.link()));
  source = sourcePath;
  namespaceHint = namespaceHint;
  url(link: InspectionLink) {
    // A graph reference identifies a node within its view, not a document.
    if (link.saved) return objectAddress({saved:link.saved}) + '?inspect=1';
    return navigationAddress(link.path,this.objectUrl(),{inspect:this.inspect()?'1':undefined,ref:link.path?undefined:link.reference});
  }
  follow(event: MouseEvent, url: string) {
    if(event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault(); event.stopPropagation(); this.navigate.emit(url);
  }
}
