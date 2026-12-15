# Focus Layout

The Explorer uses [Focus Layout at commit `414abdd`](https://github.com/korbash/focus-layout/tree/414abdd),
an independent MIT-licensed project. The local archive
[korbash-focus-layout-0.1.0.tgz](korbash-focus-layout-0.1.0.tgz) includes
the source, declarations, compiled code, license and third-party notices.
Its SHA-1 is `4205bce778e23ab2c638e20b0be90283a290c104`.
[package-lock.json](../package-lock.json) pins its SHA-512 integrity.

The [relationship graph](../src/app/relationship-graph.ts) uses `createExplorer`
and `routeEdges` from the public package and its `/svg` export. Angular owns
the rendering, text measurement, model metadata, navigation and styling.
The local dependency in [package.json](../package.json) lets `npm ci` use the
archive directly.

## Updating the archive

Run the upstream checks and `npm pack` in the Focus Layout project. Copy the
resulting archive to `web/vendor/`. From the TypeQL root, adjust the filename
in the following command to the new version and verify the integration
with the [matching release SDK](../../README.md#build-from-source).

```sh
(cd web && npm install ./vendor/korbash-focus-layout-0.1.0.tgz --save-exact)
npm --prefix web ci
npm --prefix web run build
npm --prefix web test
npm --prefix web run test:e2e
```

Review the dependency path in both package files and the integrity in the
lockfile. Update the version, upstream revision and SHA-1 here together
with the archive.
