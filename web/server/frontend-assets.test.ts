import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, mkdir, writeFile, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {dirname, join} from 'node:path';
import {frontendRevision, dependencyRevision} from './build-support.ts';

type Tree = {name:string; files:Record<string,string>; revision:string; dependencies:string};
const cases: Tree[] = JSON.parse(
  await readFile(new URL('../../tools/frontend-assets/fixtures.json', import.meta.url), 'utf8'),
);
for (const tree of cases) {
  test('frontend inputs match shared tree for '+tree.name, async t => {
    const root = await mkdtemp(join(tmpdir(), 'typeql-assets-'));
    t.after(() => rm(root, {recursive:true, force:true}));
    for (const [file, contents] of Object.entries(tree.files)) {
      const path = join(root, file);
      await mkdir(dirname(path), {recursive:true});
      await writeFile(path, contents);
    }
    assert.equal(frontendRevision(root), tree.revision);
    assert.equal(dependencyRevision(root), tree.dependencies);
  });
}
