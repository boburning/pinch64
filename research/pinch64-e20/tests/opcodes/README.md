# E20 interpreter opcode tests

Each function in `ops.s` runs as N64Recomp generated code and in the N1
interpreter (`cpp/e20_interp.cpp`) from the same machine state, 16 rounds
each. Registers r1-r30, FPU registers, FCSR and the data and stack buffers
must match. Mode `interp` interprets callees; mode `mixed` has the
interpreter call generated callees. Mode `bind` checks that an interpreted
call to a bound address reaches the service and not the guest code.

Not compared: `$ra` (generated calls do not write it), hi/lo after return
(locals in generated functions; `mfhi`/`mflo` results are compared), and
odd FPU registers in single ops (generated code asserts on them with FR=0).

Run: `run.sh WORKDIR`, with the patched upstream trees from E20 (#4) in
`/tmp/ext` or `E20_RUNTIME_DIR`/`E20_RECOMP` set. Needs clang with the MIPS
target and ld.lld. No game data is used.
