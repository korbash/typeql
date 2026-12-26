local s = tq.namespace("inverse_roles")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, tq.file_namespace("storage"))
s.Target = tq.dimension{key = tq.product{a=tq.Integer,b=tq.Integer}}
local target = s.Target:with_namespace(s)
target.key = target.id.key
target:declare("payload",tq.Integer)
local records = tq.catalog{schema=s.Target,rows={{A=1,B=2,PAYLOAD=11},{A=2,B=2,PAYLOAD=22}}}
records.A = target.key.a
records.B = target.key.b
records.PAYLOAD = target.payload
tq.file_namespace("target_storage").Records = records
target:require_storage{from = {records}}
local Input, input = base("Input", tq.Integer, {a=tq.Integer,b=tq.Integer}, {
  {ID=1,A=1,B=2},{ID=2,A=1,B=2},{ID=3,A=1,B=2},
})
local probe = Input:case{{input.id.key[1]:eq(1),tq.tuple{a=input.a,b=input.b}},default=tq.tuple(input.a,input.b)}
local out = Input:with_namespace(tq.file_namespace("output"))
out.identifier = input.id.key[1]
out.hit = target.key:inverse(probe):with_namespace(s).payload
return out
