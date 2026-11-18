local tq=require('typeql')
local schema=require('examples.dimensions.schema')
local core=tq.namespace('core')
local User,Bot,Deal=schema.User,schema.Bot,schema.Deal
local user=User.with_namespace(core)
local users_storage=tq.file_namespace('users')
local out=User.with_namespace(users_storage)
out.user_id=user.id;out.name=user.name;out.email=user.email
out.registered=user.registration_date;out.kind=user.kind;out.confirmed=user.confirmed
local Users=out:materialized_as{database='DEFAULT',table='Users'}
local deals_storage=tq.file_namespace('deals')
local deal=Deal.with_namespace(core)
local out=Deal.with_namespace(deals_storage)
out.deal_id=deal.id;out.buyer_id=deal.buyer;out.amount=deal.amount
local Deals=out:materialized_as{database='DEFAULT',table='Deals'}
local decoded_users=tq.file_namespace('decoded_users')
User.with_namespace(core:only{'id','name','email','registration_date','kind','confirmed'}):from(Users,function(read)
  local raw=read.with_namespace(Users.columns)
  local out=read.with_namespace(decoded_users)
  out.id=raw.user_id;out.name=raw.name;out.email=raw.email
  out.registration_date=raw.registered;out.kind=raw.kind;out.confirmed=raw.confirmed
  return out
end,{identity='id'})
local decoded_deals=tq.file_namespace('decoded_deals')
Deal.with_namespace(core:only{'id','buyer','amount'}):from(Deals,function(read)
  local raw=read.with_namespace(Deals.columns)
  local out=read.with_namespace(decoded_deals)
  out.id=raw.deal_id;out.buyer=raw.buyer_id;out.amount=raw.amount
  return out
end,{identity='id'})
local bot_contract=tq.file_namespace('bot_contract')
bot_contract:include(core:only{'id'});bot_contract:include(tq.namespace('bots'):only{'name'})
local decoded_bots=tq.file_namespace('decoded_bots')
Bot.with_namespace(bot_contract):from(Users,function(read)
  local raw=read.with_namespace(Users.columns)
  local bots=read:filter(raw.kind:eq('bot'))
  local out=bots.with_namespace(decoded_bots)
  out.id=raw.user_id;out.name='Automated agent'
  return out
end,{identity='id'})
return {Users=Users,Deals=Deals}
