
local s,dwh=tq.namespace('s'),tq.namespace('dwh')
tq.use(s)
local base=tq.use('probe_support').build(s,dwh)
local D,d=base('Rows',tq.Integer,{name=tq.String|nil},{{ID=1,NAME='a"\\b'},{ID=2}})
local R,r=base('References',tq.Integer,{label=tq.String},{{ID=2,LABEL='r'}})
R._value=r.label
s.Keys=tq.dimension{key = tq.product{a=tq.Integer,b=tq.String}}
local k=s.Keys:with_namespace(s)

local t=tq.catalog{schema=s.Keys,rows={{A=1,B='x'},{A=2,B='x'}}}
t.A=k.id.key.a;t.B=k.id.key.b
dwh.KEYS=t;k:require_storage{from = {dwh.KEYS}}
local out=D:with_namespace(tq.file_namespace('output'))
out.identifier=d.id.key[1]
out.named=tq.tuple{amount=d.id.key[1],buyer=d.name}
out.positional=tq.tuple(d.id.key[1],d.name)
out.nested=tq.tuple{key=tq.tuple(d.id.key[1],false),unit=tq.unit}
out.date=tq.tuple(d.id.key[1]:literal('2026-01-01',tq.Day),true)
out.mixed=d.id.key[1]:eq(1):choose(tq.tuple(d.id.key[1],false),d.id.key[1])
out.references=tq.tuple(d.id.key[1]:inverse(d.id.key[1]),r.id.key[1]:inverse(d.id.key[1]))
out.role=tq.tuple{actor=d.id.key[1]:eq(1):choose(d.id.key[1]:inverse(d.id.key[1]),r.id.key[1]:inverse(d.id.key[1])),flag=true}
out.fact=tq.tuple{k=k.id.key:inverse(tq.tuple{a=d.id.key[1],b='x'}),z=false}
return out
