
local fixture = tq.use('sql_fixtures')
local query = fixture.queries('set_union')
local group_keys=tq.file_namespace('group_keys')
tq.set_default_namespace(group_keys)

local function base(namespace, table_name)
  local schema = tq.namespace(namespace)
  schema.Fact = tq.dimension{key = tq.Number}
  local Fact = schema.Fact:with_namespace(schema)
  Fact.identifier = Fact.id.key[1]
  Fact:declare('amount', tq.Number)
  Fact:declare('optional', tq.Bool | nil)
  Fact:require_storage{from = {fixture.table(schema.Fact, Fact, namespace .. '.tables', 'Facts',
    {table=table_name}, {{'id'}, {'amount'}, {'optional'}})}}
  return Fact, schema.Fact
end

local A, first_base = base('sql.union.first', 'UnionFactsStorage')
local B, second_base = base('sql.union.second', 'OtherUnionFactsStorage')
local _, copied_base = base('sql.union.copy', 'UnionFactsStorage')
local low = A:filter(A.id.key[1]:lte(2))
local high = A:filter(A.id.key[1]:gte(2))
local overlap = low | high
local function count(name, dimension)
  query(name, tq.Unit, {value=dimension:count()})
end
query('overlap', overlap, {identifier=A.id.key[1],amount=A.amount,optional=A.optional})
query('projection', overlap, {amount=A.amount})
query('sum', tq.Unit, {value=overlap:with_namespace(tq.namespace('sql.set_union.overlap')).amount:sum()})
count('count', overlap)
count('repeated', first_base | first_base)
count('nested', overlap | first_base)
local distinct = tq.one_of{first_base,second_base}
query('distinct', distinct, {
  identifier=distinct:case{{distinct:is(first_base),A.id.key[1]},{distinct:is(second_base),B.id.key[1]}},
  amount=distinct:case{{distinct:is(first_base),A.amount},{distinct:is(second_base),B.amount}},
})
count('distinct_count', distinct)
count('independent_count', tq.one_of{first_base,copied_base})

local total = A.amount:sum{by=A.optional}
local grouped = A.optional:image{'key'}
local groups = grouped | grouped
query('groups', groups, {key=grouped.key, total=total})

local report = tq.use('fixture_grouped_report').build
local cube = report(A, tq.namespace('sql.union.first'), function(input) return {key=input.optional} end,
  {'key'}, {{},{'key'}},
  {value=function(input,key) return input.amount:sum{by=key} end})
count('cube_count', cube | cube)

local tags = tq.namespace('sql.union.tags')
tq.use(tags)
tags.Tag = tq.dimension{key = tq.String}
local Tag = tags.Tag:with_namespace(tags)
Tag.label = Tag.id.key[1]
Tag:require_storage{from = {fixture.rows(tags.Tag, Tag, 'sql.union.tables', 'Tags', {{label='tag'}}, {{'label'}})}}

local grid = tq.product{item=first_base,tag=tags.Tag}
tags:with_fields_in(tq.file_namespace("grid_fields")).Grid = grid
local tagged = tags.Grid:with_namespace(tq.namespace("sql.union.tagged"))
tagged.tag_label = grid.tag.label
local included = tagged.tag_label:defined()
count('product_count', included | included)
query('empty_projection', overlap, {})

tags.Letter = tq.dimension{key = tq.String}
local Letter = tags.Letter:with_namespace(tags)
Letter.identifier = Letter.id.key[1]
Letter:require_storage{from = {fixture.rows(tags.Letter, Letter, 'sql.union.tables', 'Letters', {{id='a'},{id='b'},{id='c'}}, {{'id'}})}}
local ab = Letter:filter(Letter.id.key[1]:lte('b'))
local bc = Letter:filter(Letter.id.key[1]:gte('b'))
local finite = ab | bc
query('finite_overlap', finite, {letter=Letter.id.key[1]})
count('finite_count', finite)
