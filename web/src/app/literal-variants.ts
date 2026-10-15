import { Component, computed, input, signal } from '@angular/core';
import type { Inspection, LiteralVariant, SetStructure } from '../../shared/inspection';

export function variantsOf(document: Inspection): LiteralVariant[] {
  if (document.literalVariants?.length) return document.literalVariants;
  const variants: LiteralVariant[] = [];
  const visit = (node?: SetStructure): boolean => {
    if (!node || node.truncated) return false;
    if (node.operation === 'literal' && node.literal !== undefined) {
      variants.push({ value: node.literal, fields: {} }); return true;
    }
    return node.operation === 'union' && !!node.children.length && node.children.every(visit);
  };
  return visit(document.structure) ? variants : [];
}

@Component({
  selector: 'literal-variants', standalone: true,
  template: `
    <section class="literal-variants" aria-label="Варианты значений">
      <div class="literal-heading"><h2>Варианты</h2><span>{{ variants().length }}</span><small>Наведите на имя, чтобы увидеть поля</small></div>
      <div class="literal-options">
        @for (variant of variants(); track $index) {
          <button type="button" class="literal-option" [attr.aria-label]="label(variant)" [attr.aria-describedby]="active() === variant ? hintId : null"
            (mouseenter)="show(variant, $event)" (mouseleave)="active.set(null)" (focus)="show(variant, $event)" (blur)="active.set(null)"
            (click)="show(variant, $event)" (keydown.escape)="active.set(null)">{{ label(variant) }}</button>
        }
      </div>
      @if (active(); as variant) {
        <div class="literal-hint" role="tooltip" [id]="hintId" [style.left.px]="position().left" [style.top.px]="position().top" [style.bottom.px]="position().bottom">
          <strong>{{ label(variant) }}</strong>
          <dl>@for (field of fields(variant); track field[0]) {
            <dt>{{ field[0] }}</dt><dd>{{ format(field[1]) }}</dd>
          }</dl>
        </div>
      }
    </section>
  `,
  styles: `
    :host { display:block; margin:20px 0 26px }
    .literal-heading { display:flex; align-items:center; flex-wrap:wrap; gap:9px; margin-bottom:12px }
    h2 { margin:0; font-size:13px; color:#526b80 }
    .literal-heading>span { color:#7890a3; font-size:11px; background:#edf3f8; border-radius:5px; padding:2px 6px }
    small { margin-left:5px; font-size:11px; color:#8b9bac }
    .literal-options { display:flex; flex-wrap:wrap; gap:9px }
    .literal-option { border:1px solid #d5e3ed; border-radius:8px; padding:10px 14px; background:#f1f6fa; color:#31546e; font:600 13px/1.45 ui-monospace,monospace; cursor:help; max-width:100%; overflow-wrap:anywhere; text-align:left }
    .literal-option:hover,.literal-option:focus-visible { background:#e5f0f8; border-color:#9cbed7; outline:2px solid #dcebf7; outline-offset:2px }
    .literal-hint { position:fixed; z-index:100; width:350px; max-width:calc(100vw - 24px); max-height:65vh; overflow:auto; box-sizing:border-box; padding:16px 18px; background:white; border:1px solid #d6e3ed; border-radius:10px; box-shadow:0 8px 30px #29425b24; color:#40596e; font:12px/1.6 system-ui,sans-serif; pointer-events:none; overflow-wrap:anywhere }
    .literal-hint strong { display:block; font:600 14px/1.5 ui-monospace,monospace; color:#284c67; padding-bottom:10px; border-bottom:1px solid #e8eef3 }
    dl { display:grid; grid-template-columns:minmax(65px,auto) minmax(0,1fr); gap:8px 16px; margin:12px 0 0 }
    dt { color:#8395a7; font:11px/1.75 ui-monospace,monospace; max-width:110px }
    dd { margin:0; white-space:pre-wrap }
  `,
})
export class LiteralVariants {
  private static serial = 0;
  readonly hintId = 'literal-hint-' + ++LiteralVariants.serial;
  document = input.required<Inspection>();
  variants = computed(() => variantsOf(this.document()));
  active = signal<LiteralVariant | null>(null);
  position = signal<{ left: number; top: number | null; bottom: number | null }>({ left: 12, top: 0, bottom: null });
  label(variant: LiteralVariant) { return this.format(variant.fields['name'] ?? variant.value); }
  format(value: string | number | boolean) { return value === '' ? '(пустая строка)' : String(value); }
  fields(variant: LiteralVariant): [string, string | number | boolean][] {
    const keys = Object.keys(variant.fields).sort((a, b) => {
      const order = (key: string) => key === 'name' ? 0 : key === 'comment' ? 1 : 2;
      return order(a) - order(b) || a.localeCompare(b);
    });
    return keys.map(key => [key, variant.fields[key]]);
  }
  show(variant: LiteralVariant, event: Event) {
    if (!Object.keys(variant.fields).length) { this.active.set(null); return; }
    const box = (event.currentTarget as Element).getBoundingClientRect();
    const above = box.bottom > window.innerHeight / 2;
    this.position.set({ left: Math.max(12, Math.min(box.left, window.innerWidth - 362)), top: above ? null : box.bottom + 10, bottom: above ? window.innerHeight - box.top + 10 : null });
    this.active.set(variant);
  }
}
