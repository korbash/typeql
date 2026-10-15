import test from 'node:test';
import assert from 'node:assert/strict';
import { CodeWorkspace } from './testing/legacy/code.ts';

const deferred = <T>() => { let resolve!:(value:T)=>void;const promise=new Promise<T>(r=>resolve=r);return {promise,resolve}; };

test('cancelled queued Explorer work is skipped while running work survives and accepts subscribers',async()=>{
  const workspace=new CodeWorkspace('/unused');
  const running=deferred<number>(),started=deferred<void>(),calls:string[]=[];
  (workspace as any).start=async()=>{};
  (workspace as any).rpc=async(_method:string,{args}:{args:string[]})=>{
    calls.push(args[0]);
    if(args[0]==='running'){started.resolve();return running.promise;}
    if(args[0]==='cancelled')throw Error('cancelled work must never execute');
    return 2;
  };
  const owner=new AbortController(),waiting=new AbortController();
  const first=workspace.explore(['running'],owner.signal),firstCancelled=assert.rejects(first,/отменён/);
  await started.promise;
  const discarded=workspace.explore(['cancelled'],waiting.signal),discardedCancelled=assert.rejects(discarded,/отменён/);
  await Promise.resolve(); // Enqueued behind the running request.
  owner.abort();waiting.abort();await Promise.all([firstCancelled,discardedCancelled]);
  const joined=workspace.explore(['running'],new AbortController().signal);
  const next=workspace.explore(['next'],new AbortController().signal);
  running.resolve(1);
  assert.deepEqual(await Promise.all([joined,next]),[1,2]);
  assert.deepEqual(calls,['running','next']);
  workspace.close();
});

test('a remaining subscriber keeps queued work alive and cancellation before enqueue executes nothing',async()=>{
  const workspace=new CodeWorkspace('/unused');
  const head=deferred<number>(),started=deferred<void>(),calls:string[]=[];
  (workspace as any).start=async()=>{};
  (workspace as any).rpc=async(_method:string,{args}:{args:string[]})=>{
    calls.push(args[0]);if(args[0]==='head'){started.resolve();return head.promise;}return 7;
  };
  const first=workspace.explore(['head'],new AbortController().signal);await started.promise;
  const owner=new AbortController();
  const old=workspace.explore(['shared'],owner.signal),cancelled=assert.rejects(old,/отменён/);
  const other=workspace.explore(['shared'],new AbortController().signal);
  owner.abort();await cancelled;
  const early=new AbortController(),unused=workspace.explore(['early'],early.signal),earlyCancelled=assert.rejects(unused,/отменён/);
  early.abort();await earlyCancelled;
  head.resolve(1);assert.equal(await first,1);assert.equal(await other,7);
  assert.deepEqual(calls,['head','shared']);workspace.close();
});

test('discarded queue entries immediately release the pending-work limit',async()=>{
  const workspace=new CodeWorkspace('/unused');
  const head=deferred<number>(),started=deferred<void>(),calls:string[]=[];
  (workspace as any).start=async()=>{};
  (workspace as any).rpc=async(_method:string,{args}:{args:string[]})=>{
    calls.push(args[0]);if(args[0]==='head'){started.resolve();return head.promise;}return 7;
  };
  const first=workspace.explore(['head'],new AbortController().signal);await started.promise;
  for(let i=0;i<100;i++) {
    const owner=new AbortController(),request=workspace.explore(['discarded',String(i)],owner.signal);
    const cancelled=assert.rejects(request,/отменён/);await Promise.resolve();owner.abort();await cancelled;
  }
  const next=workspace.explore(['next'],new AbortController().signal);
  head.resolve(1);assert.equal(await first,1);assert.equal(await next,7);
  assert.deepEqual(calls,['head','next']);workspace.close();
});
