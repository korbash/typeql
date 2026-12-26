
local fixture = tq.use('sql_fixtures')
local query = fixture.queries('products')
local schema = tq.file_namespace('schema')
tq.use(schema)
schema.Event = tq.dimension{key = tq.Number}
schema.Flag = tq.dimension{key = tq.Bool}
schema.Tag = tq.dimension{key = tq.String}
local Event = schema.Event:with_namespace(schema)
Event.identifier = Event.id.key[1]
Event:declare('label', tq.String | nil)
Event:declare('amount', tq.Number)
local tables = 'sql.products.tables'
Event:require_storage{from = {fixture.table(schema.Event, Event, tables, 'Events', {}, {{'id'}, {'label'}, {'amount'}})}}
local Flag = schema.Flag:with_namespace(schema)
Flag.enabled = Flag.id.key[1]
Flag:require_storage{from = {fixture.table(schema.Flag, Flag, tables, 'Flags', {}, {{'enabled',Flag.id.key[1]}})}}

local derived = tq.file_namespace('derived')
tq.use(derived)
schema.Event:with_namespace(derived).double = Event.amount * 2
local grid = tq.product{event=schema.Event,flag=schema.Flag}
schema:with_fields_in(tq.file_namespace('grid_projections')).Grid = grid
query('grid', schema.Grid, {label=grid.event.label,amount=grid.event.amount,enabled=grid.flag.enabled,double=grid.event.double})
local Tag = schema.Tag:with_namespace(schema)
Tag.identifier = Tag.id.key[1]
Tag:require_storage{from = {fixture.rows(schema.Tag, Tag, tables, 'Tags', {{id='x'},{id='y'}}, {{'id'}})}}
local nested = tq.product{grid=grid,tag=schema.Tag}
schema:with_fields_in(tq.file_namespace('nested_projections')).Nested = nested
query('nested', schema.Nested, {amount=nested.grid.event.amount,flag=nested.grid.flag.enabled,tag=nested.tag.id.key[1]})

local named = tq.tuple{amount=Event.amount,next_amount=Event.amount+1}:image()
query('named_tuple_projections', named, {amount=named.amount,next_amount=named.next_amount}, true)
local positional = tq.tuple(Event.amount+2, Event.amount):image{'first','second'}
query('positional_tuple_projections', positional, {first=positional.first,second=positional.second}, true)
