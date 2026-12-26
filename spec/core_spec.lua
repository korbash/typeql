local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
local expect=require('spec.support')
local native=require('typeql.native')
local saved=require('spec.saved_support')

describe('Canonical dimension representation',function()
  it('uses named declaration dimensions directly as nullable property types',function()
    local ns=tq.file_namespace('canonical')
    ns.User=tq.dimension{key = tq.Integer}
    ns.Event=tq.dimension{key = tq.Integer}
    local Event=ns.Event:with_namespace(ns)
    Event:declare('user',ns.User|nil)
    expect.truthy(symbolic.is_expr(Event.user))
  end)

  it('records arithmetic without synchronous exchanges',function()
    expect.transport({exchanges=0},function()
      local first,second=native.construction_scope(function()
        local ns=tq.file_namespace('arithmetic')
        ns.Item=tq.dimension{key = tq.String}
        local Item=ns.Item:with_namespace(ns)
        Item:declare('amount',tq.Number)
        return Item.amount*2,Item.amount*2
      end)
    end)
  end)

  it('keeps nested aggregate fields available through ordinary metric reads',function()
    local ns=tq.file_namespace('summary_source')
    ns.Item=tq.dimension{key = tq.Integer}
    local Item=ns.Item:with_namespace(ns)
    Item.identifier = Item.id.key[1]
    saved.bind(ns.Item,Item,{'id'},'summary_source')
    local out=tq.Unit:with_namespace(tq.file_namespace('summary'))
    local count=Item:count()
    collectgarbage('collect')
    out.summary=tq.tuple{count=count,label='summary'}
    local display=tq.Unit:with_namespace(tq.file_namespace('summary_display'))
    display.count=out.summary.count
  end)

  it('does not expose removed constructors or a compatibility entry point',function()
    for _,name in ipairs{'project','base','model','schema','types','semantic_type','semantic_relation','semantic_sum','finite_relation','bind_type','bind_relation','extend_type','register_capability','conversion','source','sources','diagnostics','type_of','is_subtype','returns','undefined','import','result','metric'} do
      expect.raises_exact('tq.'..name..' is not part of the API',function() local absent=tq[name] end)
    end
    for _,name in ipairs{'ns','intersect_types','defined','as_type','literal','second','minute','hour','day','week','month','quarter','year','is_dimension','is_metric'} do
      expect.raises_exact('tq.'..name..' is not part of the API',function() local absent=tq[name] end)
      expect.raises_exact('tq.'..name..' is not part of the API',function() tq[name]() end)
    end
    expect.equal(package.searchpath('typeql.internal',package.path),nil)
    expect.equal(type(tq.namespace),'function');expect.equal(type(tq.set_default_namespace),'function')
  end)
end)
