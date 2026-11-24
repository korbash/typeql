import type * as Monaco from 'monaco-editor';

/** The browser objects used to load Monaco; tests supply fakes. */
export interface LoaderScript { src: string; onload: ((...args: any[]) => unknown) | null; onerror: ((...args: any[]) => unknown) | null; remove(): void }
export interface LoaderHost {
  createScript(): LoaderScript;
  append(script: LoaderScript): void;
  /** The AMD `require` installed by loader.js. */
  amd(): any;
  monaco(): typeof Monaco;
}

/** One shared load; a failed load is forgotten so the next call retries. */
export function monacoLoader(host: LoaderHost): () => Promise<typeof Monaco> {
  let loaded: Promise<typeof Monaco> | undefined;
  return () => {
    if(loaded) return loaded;
    const script=host.createScript();script.src='/monaco/vs/loader.js';
    loaded=new Promise<typeof Monaco>((resolve,reject)=>{
      script.onload=()=>{
        try {
          const amd=host.amd();
          amd.config({paths:{vs:'/monaco/vs'}});
          amd(['vs/editor/editor.main'],()=>resolve(host.monaco()),reject);
        } catch (error) {
          reject(error);
        }
      };
      script.onerror=()=>reject(new Error('Не удалось загрузить редактор'));
      host.append(script);
    }).catch(error=>{
      loaded=undefined;
      script.remove();
      // The AMD loader also remembers failed modules until its registry is reset.
      host.amd()?.reset?.();
      throw error;
    });
    return loaded;
  };
}
