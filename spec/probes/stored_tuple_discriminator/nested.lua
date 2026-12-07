local ns = tq.use("stored_discriminator_model")
local probes = tq.use("stored_discriminator_probes")
return probes.build(ns, tq.file_namespace("storage"), tq.file_namespace("output"), function(user, other)
  local inner = tq.product{ref = user | other, serial = tq.Integer}
  return tq.product{payload = tq.product{detail = inner, active = tq.Bool}, tag = tq.Integer} | nil
end)
