local tq=require('typeql')
local expect=require('spec.native_support')
local ns=tq.namespace('DomainSelectionSpec')
local alias=tq.namespace('DomainSelectionAlias')
tq.use(ns)
tq.use(alias)
describe('Metric domain selection',function()
  it('selects full coverage then specificity through named receiver publications',function()
    ns.User=tq.dimension(tq.Number)
    ns.Bot=tq.dimension(tq.Number,{parent=ns.User})
    local User,Bot=ns.User,ns.Bot
    User.with_namespace(ns).value=7
    Bot.with_namespace(ns).value='bot'
    expect.equal(tq.type_of(User.value),tq.Number)
    expect.equal(tq.type_of(Bot.value),tq.String)
    User.with_namespace(alias).value=User.with_namespace(ns).value
    expect.equal(tq.type_of(User.value),tq.Number)
    Bot.with_namespace(ns).missing=nil
    expect.equal(tq.type_of(Bot.missing),tq.type_of(nil))
  end)
end)
