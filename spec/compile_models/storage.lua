
local core=tq.namespace('core')
local dwh=tq.namespace('dwh')
local User,Bot,Deal=core.User,core.Bot,core.Deal
local user=User:with_namespace(core)
local users=User:materialized_as{database='DEFAULT',table='Users'}
users.user_id=user.id;users.name=user.name;users.email=user.email
users.registered=user.registration_date;users.kind=user.kind;users.confirmed=user.confirmed
dwh.USERS=users
local deal=Deal:with_namespace(core)
local deals=Deal:materialized_as{database='DEFAULT',table='Deals'}
deals.deal_id=deal.id;deals.buyer_id=deal.buyer:with_namespace(core).id;deals.amount=deal.amount
dwh.DEALS=deals
-- The users table also stores the bots: its other rows are not bots.
local bots=Bot:materialized_as{database='DEFAULT',table='Users'}
bots.user_id=user.id;bots.kind=user.kind
bots:with_inverse(function(rows) return rows:filter(rows.kind:eq('bot')) end)
dwh.BOTS=bots
User:with_namespace(core:only{'id','name','email','registration_date','kind','confirmed'}):require_storage{from = {dwh.USERS}}
Deal:with_namespace(core:only{'id','buyer','amount'}):require_storage{from = {dwh.DEALS}}
Bot:with_namespace(core:only{'id'}):require_storage{from = {dwh.BOTS}}
return true
