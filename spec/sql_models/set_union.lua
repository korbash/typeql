local tq = require('typeql')
local fixture = require('support')
local query = fixture.queries('set_union')
local group_keys=tq.file_namespace('group_keys')
tq.set_default_namespace(group_keys)

local function base(namespace, table_name)
  local schema = tq.namespace(namespace)
  schema.Fact = tq.dimension()
  local Fact = schema.Fact:with_namespace(schema)
  Fact:declare('id', tq.Number, {inverse=true})
  Fact:declare('amount', tq.Number)
  Fact:declare('optional', tq.Bool | nil)
  local source = Fact:materialized_as{database='fixture',table=table_name}
  fixture.bind(Fact, {namespace=namespace,source=source}, function(out, raw)
    out.id = raw.id
    out.amount = raw.amount
    out.optional = raw.optional
  end)
  return Fact, schema.Fact
end

local A, first_base = base('sql.union.first', 'UnionFactsStorage')
local B, second_base = base('sql.union.second', 'OtherUnionFactsStorage')
local _, copied_base = base('sql.union.copy', 'UnionFactsStorage')
local low = A:filter(A.id:lte(2))
local high = A:filter(A.id:gte(2))
local overlap = tq.one_of{low,high}
local function count(name, dimension)
  query(name, tq.Unit, {value=dimension:count()})
end
query('overlap', overlap, {id=A.id,amount=A.amount,optional=A.optional})
query('projection', overlap, {amount=A.amount})
query('sum', tq.Unit, {value=overlap:with_namespace(tq.namespace('sql.set_union.overlap')).amount:sum()})
count('count', overlap)
count('repeated', tq.one_of{first_base,first_base})
count('nested', tq.one_of{overlap,first_base})
local distinct = tq.one_of{first_base,second_base}
query('distinct', distinct, {
  id=distinct:case{{distinct:is(first_base),A.id},{distinct:is(second_base),B.id}},
  amount=distinct:case{{distinct:is(first_base),A.amount},{distinct:is(second_base),B.amount}},
})
count('distinct_count', distinct)
count('independent_count', tq.one_of{first_base,copied_base})

local total = A.amount:sum{by=A.optional}
local grouped = A.optional:image{'key'}
local groups = tq.one_of{grouped,grouped}
query('groups', groups, {key=grouped.key, total=total})

local report = require('spec.grouped_report')
local cube = report(A, tq.namespace('sql.union.first'), function(input) return {key=input.optional} end,
  {'key'}, {{},{'key'}},
  {value=function(input,key) return input.amount:sum{by=key} end})
count('cube_count', tq.one_of{cube,cube})

local tags = tq.namespace('sql.union.tags')
tq.use(tags)
tags.Tag = tq.dimension()
local Tag = tags.Tag:with_namespace(tags)
Tag:declare('label', tq.String, {inverse=true})
local tag_source = tq.catalog{schema=Tag, rows={{label='tag'}}}
fixture.bind(Tag, {namespace='sql.union.tags',source=tag_source}, function(out, raw)
  out.label = raw.label
end, 'label')

local grid = tq.product{item=first_base,tag=tags.Tag}
tags:with_fields_in(tq.file_namespace("grid_fields")).Grid = grid
local tagged = tags.Grid:with_namespace(tq.namespace("sql.union.tagged"))
tagged.tag_label = grid.tag.label
local included = tagged.tag_label:defined()
count('product_count', tq.one_of{included,included})
query('empty_projection', overlap, {})

tags.Letter = tq.dimension()
local Letter = tags.Letter:with_namespace(tags)
Letter:declare('id', tq.String, {inverse=true})
local letters = tq.catalog{schema=Letter,rows={{id='a'},{id='b'},{id='c'}}}
fixture.bind(Letter, {namespace='sql.union.letters',source=letters}, function(out,raw)
  out.id = raw.id
end)
local ab = Letter:filter(Letter.id:lte('b'))
local bc = Letter:filter(Letter.id:gte('b'))
local finite = tq.one_of{ab,bc}
query('finite_overlap', finite, {letter=Letter.id})
count('finite_count', finite)
