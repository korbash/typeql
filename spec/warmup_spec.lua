local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
local D=require('typeql.dimensions.core')
local expect=require('spec.support')
tq.use('WarmErrorScope')
tq.use('WarmFailedFileScope')
describe('Warmup caches',function()
  local function scoped_construction_errors()
    local ns=tq.namespace('WarmErrorScope')
    ns.Row=tq.dimension(tq.Number)
    ns.Row.with_namespace(ns):declare('text',tq.String)
    local Row=ns.Row
    expect.raises('no metric missing_one',function() return Row.text.missing_one end)
    expect.raises('expected callback to fail',function()
      expect.raises(nil,function() return Row.text end)
    end)
    expect.raises('no metric missing_two',function() return Row.text.missing_two end)
    expect.raises('expected callback to fail',function()
      expect.raises(nil,function()
        expect.raises('no metric missing_three',function() return Row.text.missing_three end)
      end)
    end)
    return Row
  end
  it('matches construction errors only inside the asserted callback',function()
    scoped_construction_errors()
  end)
  it('records physical representations and one explicit decoder call without barriers',function()
    local native=require('typeql.native')
    local ns=tq.file_namespace('reverse_builder_item')
    local dimension=tq.dimension(tq.String)
    ns.Item=dimension
    local Item=dimension.with_namespace(ns)
    Item:declare('id',tq.String,{inverse=true})
    Item:declare('amount',tq.Number)
    local calls=0
    expect.transport({barriers=0},function()
      native.construction_scope(function()
        local view=dimension.with_namespace(tq.file_namespace('physical_columns'))
        view.public_id=Item.id
        view.amount_cents=Item.amount*100
        local source=view:materialized_as{database='fixture',table='reverse_builder'}
        Item:from({source=source},function(reads)
          calls=calls+1
          local raw=reads.source.with_namespace(source.columns)
          local out=reads.source.with_namespace(tq.file_namespace('reverse_builder_output'))
          out.id=raw.public_id
          out.amount=raw.amount_cents/100
          return out
        end,{identity='id'})
      end)
    end)
    expect.equal(calls,1)
  end)
  it('records conversion arguments without construction barriers',function()
    local native=require('typeql.native')
    local ns=tq.file_namespace('converted_inputs')
    ns.Row=tq.dimension(tq.Number)
    local Row=ns.Row.with_namespace(ns)
    Row:declare('id',tq.Number,{inverse=true})
    Row:declare('amount',tq.Number)
    Row:declare('text',tq.String)
    Row:declare('stamp',tq.Time)
    Row:declare('clock',tq.TimeOfDay)
    Row:declare('year',tq.Year)
    require('spec.saved_support').bind(Row,{'id','amount','text','stamp','clock','year'},'converted_inputs')
    expect.transport({barriers=0},function()
      local converted=native.construction_scope(function()
        local out=Row.with_namespace(tq.file_namespace('converted_outputs'))
        out.rounded=Row.amount:round(2)
        out.epoch=Row.amount:to_datetime{unit='millisecond'}
        out.parsed=Row.text:to_datetime{format='YYYY-MM-DD'}
        out.numeric=Row.text:to_number('999.99')
        out.has_text=Row.text:contains('needle')
        out.elapsed=Row.stamp:diff(Row.stamp,{unit='hour'})
        out.zone=Row.stamp:to_timezone('UTC')
        out.hour=Row.clock:to_hour()
        out.year_number=Row.year:to_number()
        return out
      end)
    end)
  end)
  it('publishes callable metadata without capturing Lua upvalue values',function()
    local definitions=require('typeql.runtime.definitions')
    local base=17
    local callback=function(amount) return base+amount end
    local getupvalue,getlocal=debug.getupvalue,debug.getlocal
    debug.getupvalue=function() error('runtime upvalues must not be read') end
    debug.getlocal=function(fn,index)
      assert(type(fn)=='function','runtime stack locals must not be read')
      return getlocal(fn,index)
    end
    local ok,export=pcall(definitions.declare_namespace_function,'CaptureFree','callback',callback)
    debug.getupvalue=getupvalue;debug.getlocal=getlocal
    expect.truthy(ok,tostring(export))
    local saved=export.code
    expect.equal(saved.parameters[1],'amount')
    expect.equal(saved.upvalues,nil);expect.equal(saved.captures,nil);expect.equal(saved.literals,nil)
    expect.equal(callback(3),20)
  end)
  it('keeps failed namespace expressions separate from valid file bindings',function()
    local ns=tq.namespace('WarmFailedFileScope')
    ns.CaptureRow=tq.dimension(tq.Number)
    ns.CaptureRow.with_namespace(ns):declare('capture_text',tq.String)
    local text=ns.CaptureRow.with_namespace(ns).capture_text
    expect.raises('no metric sub',function() return text.sub end)
    expect.raises('namespace exports must be dimensions, metrics or functions',function() ns.capture_broken=text.sub end)
  end)
  -- 5.1 disposition: keeps finite set identity fields inside their population.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  it('records set operators and product projections without synchronous exchanges',function()
    local records=require('typeql.runtime.declarations')
    records.flush()
    expect.transport({exchanges=0,notifications=1},function()
      local ns=tq.namespace('WarmSetSyntax')
      ns.A=tq.dimension(tq.Number)
      ns.B=tq.dimension(tq.Number)
      local A,B=ns.A,ns.B
      ns.Population=A|B
      local Population=ns.Population.with_namespace(ns)
      Population:declare('optional',tq.String| nil)
      Population:declare('pair',tq.product{number=tq.Number,text=tq.String})
      local product=A*B
      local first=product.left
      records.flush()
    end)
  end)
  it('records nested formula operators and dotted reads in one notification',function()
    local native=require('typeql.native')
    local records=require('typeql.runtime.declarations')
    local ns=tq.file_namespace('symbolic_formula')
    local dimension=tq.dimension(tq.Number)
    ns.Row=dimension
    local Row=dimension.with_namespace(ns)
    Row:declare('amount',tq.Number)
    records.flush()
    expect.transport({exchanges=0,notifications=1},function()
      local applied=native.construction_scope(function()
        Row.calculation=-(Row.amount*2+1)
        local selected=Row.calculation
        records.flush()
        return selected
      end)
    end)
  end)
  it('executes repeated constructor calls without hiding duplicate exports',function()
    local ns=tq.namespace('RepeatedConstructor')
    local function constructor(name)
      ns[name]=tq.dimension(tq.String)
      return ns[name]
    end
    constructor('Item')
    expect.raises('duplicate export RepeatedConstructor.Item',function() constructor('Item') end)
    constructor('Other')
    expect.truthy(symbolic.sets.is(ns.Other))
  end)
  it('constructs public declarations and namespace exports without synchronous exchanges',function()
    local records=require('typeql.runtime.declarations')
    records.flush()
    expect.transport({exchanges=0,notifications=7},function()
      local ns=tq.namespace('TransportDeclarations')
      for i=1,100 do
        ns['Row'..i]=tq.dimension(tq.Number)
        local row=ns['Row'..i].with_namespace(ns)
        row:declare('amount',tq.Number)
        row:declare('label',tq.String)
      end
      records.flush()
    end)
  end)
  it('constructs exact parent dimensions without synchronous exchanges',function()
    local records=require('typeql.runtime.declarations')
    records.flush()
    expect.transport({exchanges=0},function()
      local ns=tq.namespace('WarmParent')
      ns.Parent=tq.dimension(tq.String)
      ns.Child=tq.dimension(tq.String,{parent=ns.Parent})
      ns.Child.with_namespace(ns):declare('enabled',tq.Bool)
      records.flush()
    end)
  end)
  it('constructs compound exports and their named fields without a semantic read',function()
    local records=require('typeql.runtime.declarations')
    local ns=tq.namespace('WarmDisplay')
    ns.A=tq.dimension();ns.B=tq.dimension()
    local A,B=ns.A,ns.B
    records.flush()
    expect.transport({exchanges=0},function()
      ns.Alias=A|B
      ns.Nullable=ns.Alias|nil
      ns.Product=tq.product{one=A,two=B}
      local product=ns.Product.with_namespace(ns)
      product.first=product.one
      product.second=product.two
      records.flush()
    end)
  end)



end)
