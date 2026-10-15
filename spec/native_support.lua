local old=require('spec.support')
local S=require('typeql.dimensions.set')
local M=setmetatable({},{__index=old})
function M.equal(a,b,message)
 if S.is(a) and S.is(b) then return old.truthy(S.equal(a,b),message or ('expected '..S.name(b)..', got '..S.name(a))) end
 return old.equal(a,b,message)
end
function M.one_of(actual,parts)
 local expected=S.empty;for _,v in ipairs(parts) do expected=S.union(expected,v) end
 old.truthy(S.equal(actual,expected),'expected '..S.name(expected)..', got '..S.name(actual))
end
return M
