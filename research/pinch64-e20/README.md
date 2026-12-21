# pinch64-e20 (research, #4)

Contract N1 host: guest CPU and OS services run as prepared C (N64Recomp output
on N64ModernRuntime's ultramodern/librecomp, adapted), and Pinch64's machine is
the exact RCP with its CPU parked in a bridge area above the game's memory.

Not a workspace member; nothing here ships. Building needs private inputs that
never enter Git:

- `E20_RUNTIME_DIR`: an N64ModernRuntime checkout (pinned `e4342ae`) with
  `N64Recomp` at `598ce20`.
- `E20_GEN_DIR`: N64Recomp output for one game (`funcs/*.c`, `lookup.cpp`).

The game image is a run argument. See checkpoint 1 on #4.

## Local edits to the pinned upstream sources

Kept outside Git with the other private inputs and counted on #4:

- N64Recomp: a load into `$zero` emits `(void)(expr)`; a backward branch that
  closes a loop which reloads the same addresses (no store, call, jump, other
  branch or write to a load base) calls `yield_self`, so a guest poll on memory
  lets events and other threads run.
- ultramodern: `wait_for_external_message` advances the machine
  (`e20_pump`); controller 1 reads come from the run's poll script.
- librecomp: a code section enters the function lookup when the DMA piece
  holding its first byte arrives; `osCreateViManager` starts the VI as
  `__osViInit` does; `osUnmapTLBAll` drops guest TLB aliases; the save buffer
  is sized by the host.

`tools/mdebug_statics.py ELF MAP ROOT` lists IDO `static` procedures, which
have no ELF symbols, as N64Recomp `manual_funcs` entries from each object's
`.mdebug` table.
