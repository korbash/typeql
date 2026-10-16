import { Component, input, output, effect } from '@angular/core';
import { FormsModule } from '@angular/forms';
import type { FunctionParameter, Configuration, Inspection } from '../../shared/inspection';

@Component({
  selector: 'model-configuration', standalone: true, imports: [FormsModule],
  template: `
    <section class="configuration-card" aria-label="Аргументы функции">
      @if (signature(); as fn) {
        <div class="function-call-heading"><code>{{ fn.name }}<span>(</span></code></div>
        <div class="function-parameters">
          @for (p of fn.parameters || []; track p.name) {
            <div class="function-argument">
              <label [for]="'argument-' + p.name"><code>{{ p.name }}</code><span class="argument-type">: {{ p.type?.name || (p.kind === 'predicate' ? 'Boolean' : p.kind) }}</span><span> = </span></label>
              <div class="argument-value">
                @if (fn.argumentStyle === 'lua') {
                  <textarea [id]="'argument-' + p.name" [attr.aria-label]="'Аргумент ' + p.name" [(ngModel)]="args[p.name]" [placeholder]="p.name === 'options' ? '{&quot;days&quot;: 30}' : '30, &quot;text&quot; или {&quot;path&quot;: &quot;base.Item&quot;}'" [rows]="argumentRows(args[p.name])"></textarea>
                } @else if (p.kind === 'metric' || p.kind === 'dimension') {
                  <select [id]="'argument-' + p.name" [attr.aria-label]="'Аргумент ' + p.name" [ngModel]="args[p.name]?.path || ''" (ngModelChange)="args[p.name] = $event ? { path: $event } : undefined"><option value="">{{ p.optional ? 'nil' : 'Выберите ' + p.kind }}</option>@for (choice of p.choices; track choice.path) { <option [value]="choice.path">{{ choice.name }}</option> }</select>
                } @else if ((p.type?.kind === 'boolean' || p.type?.name === 'Boolean') || p.kind === 'predicate') {
                  <select [id]="'argument-' + p.name" [attr.aria-label]="'Аргумент ' + p.name" [(ngModel)]="args[p.name]"><option [ngValue]="true">true</option><option [ngValue]="false">false</option></select>
                } @else {
                  <input [id]="'argument-' + p.name" [type]="(p.type?.kind === 'number' || p.type?.name === 'Number') ? 'number' : 'text'" [attr.aria-label]="'Аргумент ' + p.name" [min]="p.min ?? null" [max]="p.max ?? null" [(ngModel)]="args[p.name]" [placeholder]="p.optional ? 'nil' : 'значение'">
                }
                <span class="argument-comma">,</span>
                @if (p.default !== undefined) {
                  <button class="argument-default" type="button" [attr.aria-label]="'По умолчанию: ' + p.name" [title]="'По умолчанию: ' + defaultLabel(p)" (click)="reset(p)">↺</button>
                }
              </div>
              <small class="argument-description">-- {{ p.description || p.name }}{{ !p.optional && p.default === undefined ? ' · обязательный' : '' }}</small>
            </div>
          }
        </div>
        <div class="function-call-footer"><code>) <span>→ {{ fn.typeLabel }}</span></code><button class="apply-configuration" [disabled]="busy()" (click)="submit()">{{ busy() ? 'Построение…' : 'Применить и выполнить' }}</button></div>
      }
      @if (formError) { <p class="inspection-error" role="alert">{{ formError }}</p> }
      @if (initial()?.code; as code) { <details class="configuration-code"><summary>Код выполненного вызова · Lua</summary><pre><code>{{ code }}</code></pre></details> }
    </section>
  `,
})
export class ConfigurationForm {
  signature = input<Inspection | null>(null);
  initial = input<Configuration | null>(null);
  busy = input(false);
  apply = output<{ arguments: Record<string, any> }>();
  args: Record<string, any> = {};
  formError = '';
  constructor() {
    effect(() => {
      this.args = Object.fromEntries((this.signature()?.parameters || []).filter(p => p.default !== undefined).map(p => [p.name, structuredClone(p.default)]));
      Object.assign(this.args, structuredClone(this.initial()?.arguments || {}));
      if (this.signature()?.argumentStyle === "lua") this.args = Object.fromEntries(Object.entries(this.args).map(([key,value]) => [key, JSON.stringify(value, null, 2)]));
    });
  }
  argumentRows(value: unknown) { return Math.min(12, Math.max(3, String(value || '').split('\n').length)); }
  reset(parameter: FunctionParameter) {
    this.args[parameter.name] = structuredClone(parameter.default);
    this.formError = '';
  }
  defaultLabel(parameter: FunctionParameter) {
    const value = parameter.default;
    return value && typeof value === 'object' && 'path' in value ? String(value.path) : JSON.stringify(value);
  }
  number(value: any, name: string) {
    if (value === '' || value == null || !Number.isFinite(Number(value))) throw new Error('Введите число: ' + name);
    return Number(value);
  }
  normalizeArguments(params: FunctionParameter[], args: Record<string, any>) {
    for (const p of params) {
      if (this.signature()?.argumentStyle === "lua") {
        if (args[p.name] === undefined || args[p.name] === "") delete args[p.name];
        else { try { args[p.name] = JSON.parse(args[p.name]); } catch { throw new Error("Некорректное значение: " + p.name); } }
        continue;
      }
      if (args[p.name] === undefined || args[p.name] === null || args[p.name] === '') {
        if (!p.optional && p.default === undefined) throw new Error('Укажите обязательный аргумент: ' + p.name);
        delete args[p.name];
      } else if (p.kind === 'value' && (p.type?.kind === 'number' || p.type?.name === 'Number')) args[p.name] = this.number(args[p.name], p.name);
    }
    return args;
  }
  submit() {
    this.formError = '';
    try {
      this.apply.emit({ arguments: this.normalizeArguments(this.signature()?.parameters || [], structuredClone(this.args)) });
    } catch (error) { this.formError = error instanceof Error ? error.message : 'Проверьте аргументы'; }
  }
}
