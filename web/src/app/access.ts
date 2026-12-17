// The launch capability arrives in a fragment, so it never reaches HTTP logs.
// The page keeps it in memory too: a browser may block tab storage.
const key='typeql-access';
let current='';
export const accessMessages={
  token_missing:'Нет ключа доступа: ссылка без #typeql-token или хранилище вкладки заблокировано браузером. Откройте Explorer по ссылке из редактора или командой typeql --web-start',
  token_stale:'Ключ устарел — Explorer перезапущен; откройте новую ссылку',
} as const;
export function captureAccess(): string {
  const token=new URLSearchParams(window.location.hash.slice(1)).get('typeql-token');
  if(token && /^[a-f0-9]{64}$/i.test(token)) {
    current=token;
    try { sessionStorage.setItem(key,token); } catch { /* the in-memory key still serves this page */ }
    history.replaceState(history.state,'',window.location.pathname+window.location.search);
  }
  if(!current) { try { current=sessionStorage.getItem(key) || ''; } catch { /* storage blocked */ } }
  return current;
}
export function setAccess(token: string) { current=token; }
export async function apiRequest<T>(path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const token=captureAccess();
  if(!token) throw new Error(accessMessages.token_missing);
  const response = await fetch('/api' + path, {
    method: body === undefined ? 'GET' : 'POST', signal,
    headers: { ...(body === undefined ? {} : {'Content-Type':'application/json'}), 'X-TypeQL-Token':token },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const data = await response.json();
  if (!response.ok) throw new Error(accessMessages[data.reason as keyof typeof accessMessages] || data.error || 'Ошибка '+response.status);
  return data;
}
