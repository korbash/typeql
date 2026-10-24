// The launch capability arrives in a fragment, so it never reaches HTTP logs.
const key='typeql-access';
export function captureAccess(): string {
  const params=new URLSearchParams(window.location.hash.slice(1));
  const token=params.get('typeql-token');
  if(token && /^[a-f0-9]{64}$/i.test(token)) {
    sessionStorage.setItem(key,token);
    history.replaceState(history.state,'',window.location.pathname+window.location.search);
  }
  return sessionStorage.getItem(key) || '';
}
