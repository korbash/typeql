local tq=require('typeql')
local expect=require('spec.support')
describe('Explicit metric imports',function()
  -- 5.1 disposition: keeps imported metrics on identical finite sets isolated between projects.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

  it('hides the old name from a renamed namespace view',function()
    local ns=tq.file_namespace('imported_formulas')
    ns.User=tq.dimension{key = tq.String}
    ns.Bot=tq.dimension{key = tq.String}
    local User=ns.User:with_namespace(ns)
    User.identifier = User.id.key[1]
    require('spec.saved_support').bind(ns.User,User,{'id'},'external_users')
    local provider=tq.file_namespace('label_provider')
    User:with_namespace(provider).label=User.id.key[1]:lower()
    local Bot=ns.Bot:with_namespace(ns)
    Bot.identifier = Bot.id.key[1]
    require('spec.saved_support').bind(ns.Bot,Bot,{'id'},'external_bots')
    local actor=tq.one_of{ns.User,ns.Bot}
    actor.is_bot=actor:is(ns.Bot)
    ns:with_fields_in(provider).Actor=actor
    local imported=User:with_namespace(provider:only{'label','is_bot'}:rename{label='labelled'})
    expect.raises_exact('no metric label',function() return imported.label end)
  end)
end)
