local tq=require('typeql')
local expect=require('spec.native_support')
local S=require('typeql.dimensions.set')
local ns=tq.namespace('LogicalChecks')
tq.use(ns)
describe('Logical membership checks',function()
  it('keeps the private literal validator on the membership kernel',function()
    for _,entry in ipairs{{tq.type_of(nil),nil,true},{tq.Number,nil,false},{tq.Bool,false,true},{tq.Number,0,true},{tq.String,'',true}} do
      local result=require('typeql.dimensions.core').check_literal(entry[1],entry[2]);expect.equal(type(result),'boolean');expect.equal(result,entry[3])
    end
    expect.equal(require('typeql.dimensions.core').check_literal(tq.Number| nil,nil),true)
    local values=table.pack(nil,false,0,'')
    for i=1,values.n do local value=values[i];expect.equal(require('typeql.dimensions.core').check_literal(tq.Any,value),true);expect.equal(require('typeql.dimensions.core').check_literal(tq.Empty,value),false) end
  end)
  it.skip('builds total boolean symbolic checks and complements without reading values',"step 4: 4.4 retained behavior requires target declaration API",function()
    ns.Input=tq.dimension(tq.Number)
    local Input=ns.Input
    ns.value=tq.metric(Input,tq.Number| nil)
    ns.flag=tq.metric(Input,tq.Bool| nil)
    local checks={Input.value:is(),Input.value:is(tq.Number|nil),Input.value:is(tq.Number),Input.value:is_not(tq.Number),Input:is(Input.flag),Input.value:is(0,tq.Number,nil),Input.value:is({}),Input.value:is_not({}),Input.value:is(nil,{0,1})}
    for _,check in ipairs(checks) do expect.truthy(S.equal(tq.type_of(check),tq.Bool)) end
    local targets={};for i=1,300 do targets[i]=i end
    expect.truthy(S.equal(tq.type_of(Input.value:is(targets)),tq.Bool))
    expect.equal(tq.contains,nil)
    local interface=Input.value:interface()
    for _,list in ipairs{interface.functions,interface.common_functions} do
      for _,item in ipairs(list) do
        for _,old in ipairs{'isin','is_null','is_not_null','in_','not_in'} do expect.truthy(item.name~=old) end
      end
    end
  end)
end)
