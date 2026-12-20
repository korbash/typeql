
local fixture = tq.use('sql_fixtures')
local schema = tq.file_namespace('schema')
local derived = tq.file_namespace('derived')
tq.use(schema, {only={'comment'}})
tq.use(derived)

local query = fixture.queries('finite_actors')
local function catalog(name, id_type, properties, rows)
  return fixture.catalog(schema, 'sql.finite_actors', name, id_type, properties, rows)
end

local Bot, bot = catalog('Bot', tq.String, {kind_key=tq.String, comment=tq.String}, {
  {id='robot',kind_key='worker',comment='Work'},
  {id='shared',kind_key='interactive',comment='Requests'},
  {id='historical',kind_key='worker',comment='Old work'},
})
local computed = Bot:with_namespace(derived)
computed.bot_type = Bot:case{{bot.kind_key:is('interactive'),'interactive'},default='worker'}
local User, user = catalog('User', tq.String, {email=tq.String}, {
  {id='human',email='human@example.test'}, {id='shared',email='shared@example.test'},
})
local Service, service = catalog('Service', tq.String, {}, {{id='service'}})
local Actor = tq.one_of{User,Bot}
local AnyActor = tq.one_of{Actor,Service}
local OtherActor = tq.one_of{Service,Bot}
local Deal, deal = catalog('Deal', tq.Integer, {actor_key=tq.String | nil, variant=tq.String | nil}, {
  {id=1,actor_key='human',variant='user'}, {id=2,actor_key='robot',variant='bot'},
  {id=3}, {id=4,actor_key='unknown',variant='bot'}, {id=5,actor_key='historical',variant='bot'},
  {id=6,actor_key='shared',variant='user'}, {id=7,actor_key='shared',variant='bot'},
})
local reference = Deal:case{
  {deal.variant:eq('user'), user.id.key[1]:inverse(deal.actor_key)},
  {deal.variant:eq('bot'), bot.id.key[1]:inverse(deal.actor_key)},
}
Actor.is_bot = Actor:is(Bot)
schema:with_fields_in(derived).Actor = Actor
Actor = schema.Actor

query('bots', Bot, {identifier=bot.id.key[1],kind=computed.bot_type})
query('actors', Actor, {identifier=Actor:case{{Actor:is(User),user.id.key[1]},{Actor:is(Bot),bot.id.key[1]}},kind=Actor.bot_type})
query('nested', AnyActor, {identifier=AnyActor:case{{AnyActor:is(User),user.id.key[1]},{AnyActor:is(Bot),bot.id.key[1]},{AnyActor:is(Service),service.id.key[1]}},kind=AnyActor.bot_type})
query('references', Deal, {identifier=deal.id.key[1],kind=reference.bot_type,comment=reference.comment})
query('projected', Bot, {kind=computed.bot_type})
-- An explicitly absent reference is null. A populated key outside the
-- selected inverse's image is a non-match from the explicit discriminator.
query('reference_flags', Deal, {identifier=deal.id.key[1],is_bot=Deal:case{
  {deal.actor_key:is_not(), reference:is(Bot)},
}})
query('bot_flags', Bot, {identifier=bot.id.key[1],is_bot=Bot.is_bot})
query('other', OtherActor, {identifier=OtherActor:case{{OtherActor:is(Bot),bot.id.key[1]},{OtherActor:is(Service),service.id.key[1]}},kind=OtherActor.bot_type})
