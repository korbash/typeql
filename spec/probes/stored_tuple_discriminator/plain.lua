local ns = tq.use("stored_discriminator_model")
local probes = tq.use("stored_discriminator_probes")
return probes.build(ns, tq.file_namespace("storage"), tq.file_namespace("output"), function(user, other)
  return user | other | nil
end)
