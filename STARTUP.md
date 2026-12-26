# Запуск TypeQL

Короткий путь для Linux и Zed. Для разработки SDK собери исходники
по шагу 1. Если в проекте уже есть `typeql.lock`, установи закреплённую
сборку из [локального хранилища SDK](README.md#local-sdk-store).
Добавь её каталог `bin` в `PATH` и переходи к настройке проекта.

## 1. Собрать

Нужны Rust и Cargo через rustup, компилятор C, pkg-config, OpenSSL
с библиотеками для разработки и Node.js с npm. Поддерживаемые версии Node.js
заданы в [web/package.json](web/package.json), например 22.22.3 в ветке 22.
Lua 5.4.8 встроен в бинарник. LuaRocks и сторонние C-модули не поддерживаются.

Из корня исходного SDK выполни команды в таком порядке.

```sh
rustup target add wasm32-wasip2
npm --prefix web ci
npm --prefix web run build
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- zed
```

Команда `zed` собирает и исполняемые файлы SDK, и расширение.
Проверь, что выбраны правильные корни и пример компилируется.

```sh
bin/typeql doctor
bin/typeql check
bin/typeql sql project.lua
```

[Корневой дескриптор](typeql.json) перенаправляет CLI в `examples/`.
В ответе `doctor` поле `project` указывает на эту папку, а `sdk` — на
корень SDK. Для генерации SQL подключение к Snowflake не требуется.
Команда `bin/typeql --web` из корня SDK запускает Explorer с собранным
интерфейсом из `web/dist/explorer/browser/`.

## 2. Подключить Zed

В палитре команд выбери
[`zed: install dev extension`](https://zed.dev/docs/extensions/developing-extensions)
и укажи [каталог `editors/zed`](editors/zed/README.md) с `extension.toml`
и `extension.wasm`.

В исходном SDK открой [examples/project.lua](examples/project.lua).
[Настройки Zed](.zed/settings.json) уже выбирают `typeql-lsp` для Lua.
При наведении на `Item.label` ожидается тип `String`. Zed запускает
`bin/typeql --stdio`. Логи и предпросмотры примера находятся в `examples/.typeql/`.

## 3. Подключить свой проект

Открой папку проекта отдельно от SDK. Для проекта с закреплённой версией
сохрани существующие `typeql.json` и `typeql.lock`. Для нового локального
примера достаточно `typeql.json` с пустым объектом в корне проекта.

```json
{}
```

Только для работы с исходным SDK укажи его путь в локальном
`typeql.local.json`. Такой выбор имеет приоритет над установленной сборкой.
Храни этот файл вне системы контроля версий.

```json
{"library":"/полный/путь/к/TypeQL"}
```

В `.zed/settings.json` проекта выбери сервер для Lua.

```json
{"languages":{"Lua":{"language_servers":["typeql-lsp"]}}}
```

Сохрани модель в `project.lua`. Для проверки типов достаточно объявить
измерение и его свойство. У этого примера нет входных данных.

```lua
local shop = tq.namespace("shop")
tq.set_default_namespace(shop)
tq.use(shop)
shop.Item = tq.dimension{key = tq.Integer}
shop.Item:declare("label", tq.String)
return shop.Item
```

В модель входят сохранённые Lua-файлы в корне и подкаталогах за исключением
служебных папок и установленного SDK. Для доступа между файлами используй
[пространства имён и `tq.use`](README.md#model-source-layout).
В файлах модели `require` недоступен.

Из корня проекта с выбранным `bin` в `PATH` выполни

```sh
typeql doctor
typeql check
typeql inspect project.lua
```

Для файла `domain/project.lua` передай `typeql inspect domain/project.lua`.
Если проект и SDK выбраны правильно, `doctor` показывает их пути в `project`
и `sdk`. Поле `execution` содержит [лимиты Snowflake](README.md#snowflake-execution-limits)
и источник каждого значения. Для генерации SQL по собственной модели
понадобятся [физические привязки](README.md#storage-and-freshness).
