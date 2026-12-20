local factory = tq.namespace("scan_variants")
local n = tq.namespace("demo")
tq.use(n)

local function item(equal)
    local p = tq.namespace("store")
    n.Item = tq.dimension{key = tq.Integer}
    local i = n.Item:with_namespace(n)

    i:declare("flag", tq.Integer)
    i:declare("score", tq.Integer)
    local t = n.Item:materialized_as{database = "fixture", table = "OBS"}
    t.ID = i.id.key[1]
    t.FLAG = i.flag
    t.SCORE = i.score
    -- The promise about flag holds only after the filter.
    t:with_inverse(function(rows)
        if equal then return rows:filter(rows.FLAG:eq(1)) end
        return rows:filter(rows.FLAG:is_not())
    end)
    p.OBS = t
    i:require_storage{from = {p.OBS}}
    return i
end

factory.item = item

function factory.lookup(equal)
    local i = item(equal)
    local p = tq.namespace("store")
    n.Query = tq.dimension{key = tq.Integer}
    local q = n.Query:with_namespace(n)

    local b = n.Query:materialized_as{database = "fixture", table = "OBS"}
    b.ID = q.id.key[1]
    b.FLAG = tq.unused
    b.SCORE = tq.unused
    p.IDS = b
    q:require_storage{from = {p.IDS}}
    local found = i.id.key[1]:inverse(q.id.key[1])
    local out = n.Query:with_namespace(tq.namespace("out"))
    out.identifier = q.id.key[1]
    out.score = found:with_namespace(n).score
    return out
end
