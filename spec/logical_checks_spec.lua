local tq=require('typeql')
local expect=require('spec.native_support')
local S=require('typeql.dimensions.set')
local ns=tq.namespace('LogicalChecks')
tq.use(ns)
describe('Logical membership checks',function()
  it('returns Lua booleans for literal checks including null and false values',function()
    for _,entry in ipairs{{tq.type_of(nil),nil,true},{tq.Number,nil,false},{tq.Bool,false,true},{tq.Number,0,true},{tq.String,'',true}} do
      local result=tq.contains(entry[1],entry[2]);expect.equal(type(result),'boolean');expect.equal(result,entry[3])
    end
    expect.equal(tq.contains(tq.Number| nil,nil),true)
    local values=table.pack(nil,false,0,'')
    for i=1,values.n do local value=values[i];expect.equal(tq.contains(tq.Any,value),true);expect.equal(tq.contains(tq.Empty,value),false) end
  end)
  it('builds total boolean symbolic checks and complements without reading values',function()
    ns.Input=tq.dimension(tq.Number)
    local Input=ns.Input
    ns.value=tq.metric(Input,tq.Number| nil)
    ns.flag=tq.metric(Input,tq.Bool| nil)
    local checks={tq.contains(tq.type_of(nil),Input.value),tq.contains(tq.Number| nil,Input.value),Input.value:in_(tq.Number),Input.value:not_in(tq.Number),Input.value:is_null(),tq.contains(Input.flag,Input)}
    for _,check in ipairs(checks) do expect.truthy(S.equal(tq.type_of(check),tq.Bool)) end
    ns.at=tq.metric(Input,tq.Time| nil)
    local window=Input.at:parameter('logical_window','Logical time window')
    expect.truthy(S.equal(tq.type_of(window:contains(Input.at)),tq.Bool))
  end)
end)
