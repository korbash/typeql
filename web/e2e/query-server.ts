import {spawn} from 'node:child_process';
import {basename,dirname} from 'node:path';
import {createInterface} from 'node:readline';

const fixture = 'web::tests::browser_saved_query_server';

export async function startQueryServer(sdk: string, root: string) {
  const binary = process.env.TYPEQL_LSP_BIN;
  const profile = binary && basename(dirname(binary)) === 'debug' ? [] : ['--release'];
  const child = spawn('cargo', [
    'test', '--manifest-path', 'app/Cargo.toml', ...profile, '--features', 'sql-check',
    '--lib', fixture, '--', '--exact', '--ignored', '--nocapture', '--test-threads=1',
  ], {cwd: sdk, env: {...process.env, TYPEQL_BROWSER_QUERY_ROOT: root}, stdio: ['pipe', 'pipe', 'inherit']});
  const lines = createInterface({input: child.stdout});
  const closed = new Promise<string|null>(resolve => {
    child.once('error', error => resolve(error.message));
    child.once('close', code => resolve(code === 0 ? null : `exit status ${code}`));
  });
  try {
    for await (const line of lines) {
      const match = line.match(/TYPEQL_BROWSER_QUERY (\{.*\})$/);
      if (!match) continue;
      const launch = JSON.parse(match[1]) as {url: string; token: string};
      return {
        ...launch,
        async close() {
          child.stdin.end();
          const failure = await closed;
          if (failure) throw new Error(`Query server failed: ${failure}`);
        },
      };
    }
    throw new Error(`Query server did not start: ${await closed ?? 'no address returned'}`);
  } catch (error) {
    child.stdin.end();
    await closed;
    throw error;
  }
}
