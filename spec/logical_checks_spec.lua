local tq=require('typeql')
local expect=require('spec.native_support')
local ns=tq.namespace('LogicalChecks')
tq.use(ns)
describe('Logical membership checks',function()
  it('keeps retired membership names out of the Lua interface',function()
    ns.Input=tq.dimension(tq.Number)
    local Input=ns.Input
    Input.with_namespace(ns):declare('value',tq.Number| nil)
    Input.with_namespace(ns):declare('flag',tq.Bool| nil)
    expect.equal(tq.contains,nil)
    local interface=Input.value:interface()
    for _,list in ipairs{interface.functions,interface.common_functions} do
      for _,item in ipairs(list) do
        for _,old in ipairs{'isin','is_null','is_not_null','in_','not_in'} do expect.truthy(item.name~=old) end
      end
    end
  end)
end)
