import test from 'node:test';
import assert from 'node:assert/strict';
import { InFlight } from './testing/legacy/in-flight.ts';

test('concurrent subscribers share work, cancellation is independent, completed results are not cached', async () => {
  const group = new InFlight<number>();
  let calls = 0, release!: (value: number) => void, running!: AbortSignal;
  const execute = (signal: AbortSignal) => { calls++; running = signal; return new Promise<number>(resolve => release = resolve); };
  const first = new AbortController(), second = new AbortController();
  const a = group.run('same', first.signal, execute), b = group.run('same', second.signal, execute);
  const cancelled = assert.rejects(a, /отменён/);
  await Promise.resolve();
  first.abort(); await cancelled;
  assert.equal(running.aborted, false); assert.equal(calls, 1);
  release(7); assert.equal(await b, 7);
  const c = group.run('same', new AbortController().signal, execute);
  await Promise.resolve(); assert.equal(calls, 2);
  release(8); assert.equal(await c, 8);
});

test('last cancellation stops old work without removing a newer request with the same key', async () => {
  const group = new InFlight<number>();
  const owner = new AbortController();
  let oldSignal!: AbortSignal, releaseOld!: (value: number) => void;
  const old = group.run('same', owner.signal, signal => { oldSignal = signal; return new Promise(resolve => releaseOld = resolve); });
  const cancelled = assert.rejects(old, /отменён/);
  await Promise.resolve(); owner.abort(); await cancelled; assert.equal(oldSignal.aborted, true);
  let releaseNew!: (value: number) => void, calls = 0;
  const execute = () => { calls++; return new Promise<number>(resolve => releaseNew = resolve); };
  const next = group.run('same', new AbortController().signal, execute);
  releaseOld(1); await Promise.resolve(); await Promise.resolve();
  const also = group.run('same', new AbortController().signal, execute);
  assert.equal(calls, 1); releaseNew(2); assert.deepEqual(await Promise.all([next, also]), [2, 2]);
});

test('warm work survives its last subscriber and a new subscriber joins the same execution',async()=>{
  const group=new InFlight<number>(false),owner=new AbortController();
  let release!:(n:number)=>void,running!:AbortSignal,calls=0;
  const execute=(signal:AbortSignal)=>{calls++;running=signal;return new Promise<number>(resolve=>release=resolve);};
  const old=group.run('warm',owner.signal,execute);const cancelled=assert.rejects(old,/отменён/);
  await Promise.resolve();owner.abort();await cancelled;assert.equal(running.aborted,false);
  const next=group.run('warm',new AbortController().signal,execute);assert.equal(calls,1);release(9);assert.equal(await next,9);
});
