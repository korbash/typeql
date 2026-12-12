
local fixture = tq.use('sql_fixtures')
local query = fixture.queries('products')
local schema = tq.file_namespace('schema')
tq.use(schema)
schema.Event = tq.dimension()
schema.Flag = tq.dimension()
schema.Tag = tq.dimension()
local Event = schema.Event:with_namespace(schema)
Event:declare('id', tq.Number, {inverse=true})
Event:declare('label', tq.String | nil)
Event:declare('amount', tq.Number)
local tables = 'sql.products.tables'
Event:require_storage{from = {fixture.table(schema.Event, Event, tables, 'Events', {}, {{'id'}, {'label'}, {'amount'}})}}
local Flag = schema.Flag:with_namespace(schema)
Flag:declare('enabled', tq.Bool, {inverse=true})
Flag:require_storage{from = {fixture.table(schema.Flag, Flag, tables, 'Flags', {}, {{'enabled'}})}}

local derived = tq.file_namespace('derived')
tq.use(derived)
schema.Event:with_namespace(derived).double = Event.amount * 2
local grid = tq.product{event=schema.Event,flag=schema.Flag}
schema:with_fields_in(tq.file_namespace('grid_projections')).Grid = grid
query('grid', schema.Grid, {label=grid.event.label,amount=grid.event.amount,enabled=grid.flag.enabled,double=grid.event.double})
local Tag = schema.Tag:with_namespace(schema)
Tag:declare('id', tq.String, {inverse=true})
Tag:require_storage{from = {fixture.rows(schema.Tag, Tag, tables, 'Tags', {{id='x'},{id='y'}}, {{'id'}})}}
local nested = tq.product{grid=grid,tag=schema.Tag}
schema:with_fields_in(tq.file_namespace('nested_projections')).Nested = nested
query('nested', schema.Nested, {amount=nested.grid.event.amount,flag=nested.grid.flag.enabled,tag=nested.tag.id})

local named = tq.tuple{amount=Event.amount,next_amount=Event.amount+1}:image()
query('named_tuple_projections', named, {amount=named.amount,next_amount=named.next_amount}, true)
local positional = tq.tuple(Event.amount+2, Event.amount):image{'first','second'}
query('positional_tuple_projections', positional, {first=positional.first,second=positional.second}, true)
