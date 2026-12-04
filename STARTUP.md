# Запуск TypeQL

Короткий путь для Linux и Zed.
Нужны Rust/Cargo через rustup, C-компилятор, pkg-config и OpenSSL
с библиотеками для разработки, Node.js 22 (от 22.22.3) с npm.

Lua собран внутрь бинарника; устанавливать его отдельно не нужно. LuaRocks и
сторонние C-модули Lua не поддерживаются. Чистые Lua-модули загружаются как обычно.

## 1. Собрать

В папке TypeQL:

```sh
rustup target add wasm32-wasip2
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- zed
npm --prefix web ci
npm --prefix web run build
```

Должны появиться:

- `bin/typeql` — CLI, LSP и Lua 5.4.8 в одном файле.
- `editors/zed/extension.wasm` — расширение Zed.
- `web/dist/explorer/browser/index.html` — интерфейс Explorer.

## 2. Подключить Zed

В палитре команд Zed выбери
[`zed: install dev extension`](https://zed.dev/docs/extensions/developing-extensions)
и укажи папку `TypeQL/editors/zed`.

Открой папку TypeQL как проект, затем `examples/project.lua`.
Корень модели — `examples/`: логи и предпросмотры будут в `examples/.typeql/`.
Настройки LSP в этом репозитории уже есть. Наведи курсор на `Item.label`:
должна появиться подсказка с типом `String`.
Zed сам запускает `bin/typeql --stdio`.

## 3. Подключить свой проект

Открой папку своего проекта отдельно от SDK. Для модели в `domain/project.lua`
создай в корне проекта три файла.

`typeql.json` задаёт корень проекта. Все Lua-файлы под ним входят в модель. Для локальной разработки достаточно пустого объекта.

```json
{}
```

`typeql.local.json` — абсолютный путь к собранному SDK:

```json
{"library":"/полный/путь/к/TypeQL"}
```

`.zed/settings.json` — выбор LSP для Lua:

```json
{"languages":{"Lua":{"language_servers":["typeql-lsp"]}}}
```

Открой Lua-файл модели в Zed. LSP запустится автоматически.

Проверить выбранные папки можно из корня своего проекта:

```sh
/полный/путь/к/TypeQL/bin/typeql doctor
```

В выводе `project` должен указывать на твой проект, а `sdk` — на TypeQL.
Раздел `execution` показывает лимиты выполнения Snowflake и источник каждого
значения. Их можно задать в разделе `execution` файла `typeql.json` или
переменными `SNOWFLAKE_*` в `.env.local` (см. README, «Snowflake execution limits»).
