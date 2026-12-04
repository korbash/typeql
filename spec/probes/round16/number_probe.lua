local f = tq.use("probe_inverse_shapes").build()
return f.show(f.lookup(f.target, "scalar", f.probe.native * 1.0))
