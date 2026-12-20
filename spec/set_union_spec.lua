local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
local expect=require('spec.support')
local ns=tq.namespace('UnionDefined')
tq.use(ns)
describe('Set union identity', function()
  it('retains the explicit identity and its parameter when the display hides ID',function()
    local schema=tq.file_namespace('parameterized_facts')
    schema.Row=tq.dimension{key = tq.Number}
    local Row=schema.Row:with_namespace(schema)
    Row.stored_id = Row.id.key[1]
    Row:declare('label',tq.Number)
    -- with_inverse accepts literals only: the salted id is a formula over the
    -- stored id.
    Row.identifier=Row.stored_id+tq.Number:parameter('identity_salt','Offset applied to fact IDs')
    require('spec.saved_support').bind(schema.Row,Row,{'stored_id','label'},'parameterized_facts',{{stored_id=1,label=5},{stored_id=2,label=5}})
    local first=Row:filter(Row.identifier:lte(8))
    local second=Row:filter(Row.identifier:gte(8))
    local both=first | second
    local display=both:with_namespace(schema:only{'label'})
    expect.truthy(symbolic.sets.is(display))
    local count=tq.Unit:with_namespace(tq.file_namespace('hidden_id_count'))
    count.total=both:count()
  end)
  it('uses metric inputs as Defined(f), including repeated and empty populations',function()
    ns.Row=tq.dimension{key = tq.Integer};ns.Row:with_namespace(ns):declare('flag',tq.Bool|nil)
    local full=ns.Row.flag:choose(false,false) | ns.Row.flag:choose(0,0) | ns.Row.flag:choose('','')
    expect.truthy(symbolic.sets.is(full))
    local empty=tq.one_of{ns.Row.flag:choose(nil,nil),ns.Row.flag:choose(nil,nil)}
    expect.truthy(symbolic.sets.is(empty))
  end)
end)
