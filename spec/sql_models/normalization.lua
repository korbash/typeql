
local fixture = tq.use('sql_fixtures')
local schema = tq.file_namespace('schema')
local derived = tq.file_namespace('derived')
tq.use(schema, {only={'name','comment'}})
tq.use(derived)

local query = fixture.queries('normalization')
local function catalog(name, id_type, properties, rows)
  return fixture.catalog(schema, 'sql.normalization', name, id_type, properties, rows)
end

local Kind, kind = catalog('Kind', tq.String, {name=tq.String, comment=tq.String}, {
  {id='interactive',name='Interactive',comment='Handles requests'},
  {id='worker',name='Worker',comment='Runs background jobs'},
})
local Flags, flags = catalog('Flags', tq.Bool, {
  label=tq.String, enabled=tq.Bool, amount=tq.Integer, note=tq.String | nil,
}, {
  {id=false,label='Off',enabled=false,amount=0,note=''},
  {id=true,label='On',enabled=true,amount=1},
})
local InputKind, input_kind = catalog('InputKind', tq.String, {}, {
  {id='interactive'}, {id='worker'}, {id='unknown'},
})
local User, user = catalog('User', tq.String, {email=tq.String}, {
  {id='human',email='human@example.test'}, {id='shared',email='shared@example.test'},
})
local Bot, bot = catalog('Bot', tq.String, {kind_key=tq.String}, {
  {id='bot',kind_key='worker'}, {id='shared',kind_key='interactive'},
})
local Service, service = catalog('Service', tq.String, {}, {{id='service'}})
Bot:with_namespace(derived).bot_type = kind.id.key[1]:inverse(bot.kind_key)
local Actor = tq.one_of{User,Bot}
local AnyActor = tq.one_of{Actor,Service}
local actor = Actor:with_namespace(derived)
local actor_id = Actor:case{{Actor:is(User),user.id.key[1]},{Actor:is(Bot),bot.id.key[1]}}
local Deal, deal = catalog('Deal', tq.Integer, {actor_key=tq.String | nil, variant=tq.String | nil}, {
  {id=1,actor_key='human',variant='user'}, {id=2,actor_key='bot',variant='bot'},
  {id=3}, {id=4,actor_key='absent',variant='bot'},
})
local reference = Deal:case{
  {deal.variant:eq('user'), user.id.key[1]:inverse(deal.actor_key)},
  {deal.variant:eq('bot'), bot.id.key[1]:inverse(deal.actor_key)},
}

query('kinds', Kind, {kind=kind.id.key[1]})
query('kind_details', Kind, {kind=kind.id.key[1],name=kind.name,comment=kind.comment})
query('flags', Flags, {value=flags.id.key[1],label=flags.label,enabled=flags.enabled,amount=flags.amount,note=flags.note})
query('partial_names', InputKind, {kind=input_kind.id.key[1],name=kind.id.key[1]:inverse(input_kind.id.key[1]).name})
query('actors', Actor, {identifier=actor_id,kind=actor.bot_type.id.key[1]})
query('nested', AnyActor, {identifier=AnyActor:case{{AnyActor:is(User),user.id.key[1]},{AnyActor:is(Bot),bot.id.key[1]},{AnyActor:is(Service),service.id.key[1]}},kind=AnyActor:with_namespace(derived).bot_type.id.key[1]})
local filtered = actor.bot_type:defined()
query('filtered', filtered, {identifier=bot.id.key[1],kind=actor.bot_type.id.key[1]})
query('references', Deal, {identifier=deal.id.key[1],kind=reference.bot_type.id.key[1]})
query('reference_details', Deal, {identifier=deal.id.key[1],name=reference.bot_type.name,comment=reference.bot_type.comment})
query('actor_names', Actor, {identifier=actor_id,name=actor.bot_type.name})
