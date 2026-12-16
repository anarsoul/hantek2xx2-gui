# hantek2xx2-gui: where the work stands

What was tried, where, and what is to come. How the program is built is in
[ARCHITECTURE.md](ARCHITECTURE.md); how to work on it is in
[AGENTS.md](AGENTS.md). Change this file when an item is done or a new
one is found.

## What was tried

- The GUI was run on a 2C72, without a display, through the MCP server:
  55 to 59 captures a second at 1 us/div, settings set and read back the
  same, the trigger where it was put, a capture at 100 ms/div drawn in
  parts, the roll mode on and ended by a faster time base, a single
  capture, the multimeter, the frequency of the test signal, and the
  device left as it was found. Not tried on a device: the generator,
  which a 2C72 has not, two channels, `Auto`.
- The `Generator` tab was run on the virtual device, a 2D72, through the
  MCP server: each setting set and read back the same, amplitude and
  offset changed together both ways, the state of the output as the
  device tells it, and the signal captured on CH2 of the scope.
  The user has no 2D42 or 2D72: whether it works on one is to be learned
  from reports of those who have.
- The multimeter on a 2C72, with a battery and a resistor: `Hold`, also by
  the `Run/Stop` key of the device, `Relative`, `Reset` and the
  statistics.
- OpenOSC, the scope of the ZT703S and ZT706S: run on the emulator, both
  models, through the MCP server: each setting, the roll, a single
  capture, `Auto`, the views, a preset of a Hantek, the link cut. Not
  tried on a device, nor the search for one on USB.
- OpenOSC, the multimeter: run on the emulator, both models, through the
  MCP server: each function, the overload, `Hold`, `Relative`, `Reset`,
  the scope after it. Not tried on a device.

## What is to come

1. OpenOSC: the generator, the ZT702S with its one channel, and reports
   of those who have a device. `SYST:PAR`, which `Instrument::set_mode`
   turns on, is left on when the program ends.
2. The menu next to `Connect` with two oscilloscopes, with one that
   has no serial number, and on Windows and macOS: it was run on Linux
   with one 2C72, on the virtual device and on `hantek2xx2_sim`.
3. No setting is to be written that the user did not make. Now a failed
   read is taken for a device that does not tell: if `scope_settings`
   fails on connecting, `sync` sends all the settings the window has
   (`diff(None)`), and a failed read of the generator or of the test
   signal sends those of the window too. A failed read is to leave them
   unknown, to be read again, with nothing sent until they are known.
4. The MCP tools `single` and `auto` answer as done when the scope has
   stopped or `Auto` is over, after an error of the device too: the error
   is then only in the state they answer. They are to answer with the
   error. And a test of a batch of settings of which the second fails:
   the readback after it should bring the window back to the device.
5. Later, if at all: the transitions of the connection and the capture out
   of `ScopeApp`, to be tested without a window; the emulator of OpenOSC in
   one job of the CI, at a pinned commit, which fails without it. The
   number of channels in `Capabilities` comes with the ZT702S (item 1).
