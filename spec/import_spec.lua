local tq=require('typeql')
local expect=require('spec.native_support')
describe('Explicit metric imports',function()
  -- 5.1 disposition: keeps imported metrics on identical finite sets isolated between projects.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  it('hides the old name from a renamed namespace view',function()
    local ns=tq.file_namespace('imported_formulas')
    ns.User=tq.dimension(tq.String)
    ns.Bot=tq.dimension(tq.String)
    local User=ns.User.with_namespace(ns)
    User:declare('id',tq.String,{inverse=true})
    require('spec.saved_support').bind(User,{'id'},'external_users')
    local provider=tq.file_namespace('label_provider')
    User.with_namespace(provider).label=User.id:lower()
    local Bot=ns.Bot.with_namespace(ns)
    Bot:declare('id',tq.String,{inverse=true})
    require('spec.saved_support').bind(Bot,{'id'},'external_bots')
    local actor=tq.one_of{ns.User,ns.Bot}
    actor.with_namespace(provider).is_bot=actor:fact():is(ns.Bot)
    local imported=User.with_namespace(provider:only{'label','is_bot'}:rename{label='labelled'})
    expect.raises('no metric label',function() return imported.label end)
  end)
end)
