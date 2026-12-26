# Тестовая установка TypeQL Server со Snowflake

**Статус.** Профиль предназначен только для испытаний в выделенной области
Snowflake с синтетическими данными. Он не готов к эксплуатации. До
[приёмки S6](typeql-server-plan.md#s6-установка-и-сквозная-приёмка) с реальными
ролями не открывайте на нём рабочие релизы и не подключайте данные
потребителей. Ограничения публикации описаны в [отдельном документе](typeql-server-snowflake.md).
По умолчанию chart ставит SQLite по [основной инструкции](typeql-server-install.md).
Этот профиль включается только явным блоком `snowflake`. Нужен образ той
ревизии SDK, сервер которой принимает поля `snowflake_owner` и `snowflake`.
Сервер более ранней ревизии отклонит такую конфигурацию.

## Что разворачивает chart

Chart запускает одну реплику StatefulSet. Контейнер выполняет только
`/opt/typeql/sdk/bin/typeql-server --config /etc/typeql-server/config/config.json`.
В конфигурацию попадают:

- `profile: snowflake`;
- `adapter: /opt/typeql/sdk/bin/typeql-refresh-snowflake`;
- `snowflake_owner: /etc/typeql-server/owner/owner.json`
- `snowflake_queue: true`, если в Helm задано `snowflake.publishQueue=true`.
  По умолчанию работает только синхронная публикация.
- `journal: /var/lib/typeql-server/anchor`. На этом томе лежат только рабочие
  файлы моделей, авторитетное состояние хранится в БД;
- список слотов `snowflake`. У слотов общие `database`, `control` и `source`.
  `writer`, `reader` и `runs_schema` у каждого слота свои. Без `runsSchema`
  в конфигурацию записывается `null`.

`data_tests` в этом профиле нет. Для [GitHub App](typeql-server-github.md)
задайте `server.github` и отдельный том экспорта без `owner.json`.
Внешний адаптер `pull_requests` задаётся через
`server.pullRequests`, как для SQLite.

| Переменная | Источник |
|---|---|
| `TYPEQL_SERVER_SNOWFLAKE=test` | `snowflake.mode`, других значений нет |
| `TYPEQL_SERVER_LOADERS=guarded`, `TYPEQL_REFRESH_WRITERS=serialized`, `TYPEQL_REFRESH_DELIVERY=coordinated` | Значения фиксирует chart. Это [гарантии владельца области](typeql-server-snowflake.md#область-и-права): установка допустима только после их выполнения |
| `TYPEQL_REFRESH_SCOPE` | JSON из `server.scope` |
| `TYPEQL_REFRESH_BATCHES` | `<snowflake.source>.BATCHES` |
| `SNOWFLAKE_DATABASE`, `SNOWFLAKE_SCHEMA` | `snowflake.database` и служебная схема `snowflake.control` |
| `SNOWFLAKE_ROLE` | `server.scope.role` |
| `SNOWFLAKE_ACCOUNT`, `SNOWFLAKE_USER`, `SNOWFLAKE_WAREHOUSE`, `SNOWFLAKE_PRIVATE_KEY`, `SNOWFLAKE_PRIVATE_KEY_PASSPHRASE` | Только `secretKeyRef` из `snowflake.credentials`. Фраза ключа необязательна, пароль не поддерживается |

Эти переменные получают сервер и Job инициализации. Переопределить их
через `env` или `tokenEnv` нельзя: chart отклоняет такие values. Список
допустимых `env` при этом не расширяется. Chart не создаёт Secret и PVC.

## Подготовка

1. Владелец области готовит выделенную БД. Служебную схему он создаёт
   по [инструкции исполнителя](materialization-refresh-snowflake-adapter.md#подготовка-закрытой-области)
   и [описанию публикации](typeql-server-snowflake.md#область-и-права).
   Также нужны входная схема с таблицами входа и `BATCHES`, схемы слотов, роли
   сервера и читателя, процедуры загрузчиков и строки `_TQ_GUARDS`.
   Перед включением `snowflake.publishQueue` выполните
   [DDL и выдачу прав на очередь](typeql-server-batches.md#очередь-в-snowflake).
   Остановите старый экземпляр до запуска с новой настройкой. После активации
   очереди запись о ней сохраняется в журнале. Не выключайте её при обновлении.
2. Владелец области кладёт `owner.json` на внешний том. Формат файла
   определяет сервер той же ревизии. Chart файл не читает и не проверяет,
   а только монтирует его для чтения.
3. Нужны существующие PVC. Права на каталоги и файлы выдайте UID и GID 65532.

   | Значение | Каталог в поде | Содержимое и доступ |
   |---|---|---|
   | `persistence.claim` | `/var/lib/typeql-server` | Рабочие файлы моделей, запись сервером |
   | `export.claim` | `/etc/typeql-server/main` | Аттестация `main.json` и деревья по отпечатку. Доступ на запись нужен только сервису с `server.github` |
   | `snowflake.owner.claim` | `/etc/typeql-server/owner` | `owner.json`, только чтение |

   Для `owner.json` используйте отдельный PVC либо каталог
   `snowflake.owner.directory` на томе экспорта, например `owner`.
   Этот каталог должен лежать вне деревьев экспорта. Том журнала
   для `owner.json` не допускается.
4. Создайте Secret с ключами подключения. `account` содержит идентификатор
   аккаунта без схемы и домена: латинские буквы, цифры, `_`, `-` и точки.
   Ключ задаётся текстом закрытого RSA-ключа в PEM. Для зашифрованного ключа
   отдельно передаётся фраза. Токены загрузчиков храните в отдельных Secret,
   как для SQLite.
5. Экспорт защищённой `main` с аттестацией подготовьте до установки
   [тем же способом](typeql-server-install.md#экспорт-защищённой-main).
   Возьмите конфигурацию этого профиля. Сервер проверяет переменные профиля
   при чтении конфигурации любой командой.

### Проект с локальным SDK

Пусть в исходном проекте `library` указывает на `.typeql/sdk-main`.
Экспортёр копирует в новый каталог файлы проекта из проверенного коммита,
исключая локальные установки, ссылки и `typeql.local.json`. Проверьте
совпадение ревизии SDK с `typeql.lock`. До вычисления отпечатка и
аттестации задайте путь, который будет доступен процессу сервера.
Для образа с внешней библиотекой в `/opt/typeql/sdk` выполните

```sh
cd "$EXPORTS/incoming"
jq '.library = "/opt/typeql/sdk"' typeql.json > typeql.json.new &&
  mv typeql.json.new typeql.json
```

При запуске вне образа укажите абсолютный путь к отдельному каталогу
той же версии SDK. Сохраните остальные настройки проекта. Изменять дерево
после аттестации нельзя.

До загрузки проверьте [контракты релиза](data-validation.md#проверка-готовности-релиза-без-подключения-к-бд).
В одном поколении адреса из `request.targets` должны попадать в схему
`writer`, из `request.ordinary` в схему `source`. Для данных из других схем
владелец готовит представления и явно сопоставляет адреса. Согласуйте
с загрузчиком единственного писателя, порядок поставок и защиту уже
опубликованных строк.

## Values

Полный пример лежит в [tests/snowflake.yaml](../deploy/helm/tests/snowflake.yaml).
Явно задайте `server.profile: snowflake`,
`server.adapter: /opt/typeql/sdk/bin/typeql-refresh-snowflake`,
`server.dataTests: ""`, `raw.claim: ""` и блок `snowflake` с `mode: test`.
Имена БД и схем, а также роли обеих областей пишутся как идентификаторы
Snowflake без кавычек в верхнем регистре: `A-Z`, `0-9` и `_`. Служебная и
входная схемы и все схемы слотов должны различаться. Следующий слот выглядит так:

```yaml
snowflake:
  slots:
    - {writer: DATA_1, reader: READ_1}
    - {writer: DATA_2, reader: READ_2, runsSchema: RUNS_2}
```

## Порядок установки

1. Проверьте chart без кластера командой `bash deploy/helm/test.sh`.
2. Установите chart с инициализацией. Хук `pre-install` отдельно выполняет
   `--init` в Job с одной попыткой. Job получает переменные профиля,
   подключение и `owner.json`, токенов загрузчиков у него нет.

   ```sh
   helm install typeql deploy/helm/typeql-server -n typeql \
     -f snowflake-values.yaml --set initialize=true --timeout 5m
   ```

3. Закрепите аттестованную сборку командой `--check`:

   ```sh
   kubectl -n typeql exec typeql-typeql-server-0 -- \
     /opt/typeql/sdk/bin/typeql-server --config /etc/typeql-server/config/config.json --check
   ```

4. Оператор сообщает каждому загрузчику поколение его входа из `--status`.
   Загрузчики добавляют строки первых батчей и отправляют запрос
   публикации по [правилам первой выдачи](typeql-server-snowflake.md#тестовый-профиль-сервера).
5. После аттестации и загрузки откройте первый релиз той же командой
   с `--open-first` вместо `--check`.

## TLS и сеть

Для внешних загрузчиков настройте [шлюз HTTPS](typeql-server-install.md#внешний-https-для-батчей)
с серверным сертификатом. Даже если шлюз проверяет клиентский сертификат,
для публикации и опроса операции нужен токен Bearer.

Сервер и `typeql-refresh-snowflake` подключаются к
`https://<account>.snowflakecomputing.com` через rustls. Корневые
сертификаты Mozilla (`webpki-roots`) встроены в исполняемые файлы при
сборке. Поэтому образу не нужен каталог CA, а `SSL_CERT_FILE` и
`SSL_CERT_DIR` не действуют. Частный CA и прокси с перехватом TLS не
поддерживаются, chart не задаёт настройки прокси. Нужен прямой исходящий
HTTPS к аккаунту с публично доверенной цепочкой. Корни обновляются только
с новой ревизией SDK.

## Ограничения

- Профиль работает только в режиме `test`. Готовность к эксплуатации
  подтверждает лишь успешная приёмка S6.
- Используйте одну реплику и одну установку на область.
- NetworkPolicy chart не создаёт. Ограничьте доступ к HTTP и исходящий трафик
  самостоятельно.
- Новое значение Secret под получает только после перезапуска.
  Реквизиты подключения есть и у Job инициализации.
- Chart не проверяет права ролей в Snowflake и содержимое `owner.json`.
- Тайм-ауты `SNOWFLAKE_*_TIMEOUT_SECONDS`, `SNOWFLAKE_ATTEMPTS` и
  `TYPEQL_REFRESH_SOURCE_LAG_SECONDS` chart не передаёт.
- Исполнитель `typeql-refresh-snowflake` попадает в образ из пакета SDK.
  Проверка образа запускает каждый исполняемый файл пакета, но не требует
  отдельно, чтобы этот исполнитель был в пакете. Сверьте `bin/` пакета.
- `bash deploy/helm/test.sh` проверяет отрисовку без кластера. Привязку
  PVC, права, сеть и Secret проверяйте в тестовой среде.
