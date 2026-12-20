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
- The arbitrary waveforms of the firmware at `f159e78`, on the virtual
  device, by the tests of the library only: a table loaded, with LF and
  `;` among its bytes, and read back, the ones that are refused, `ARB1`
  selected and read back. The GUI was not run with an arbitrary waveform
  selected.
- The multimeter on a 2C72, with a battery and a resistor: `Hold`, also by
  the `Run/Stop` key of the device, `Relative`, `Reset` and the
  statistics.
- Of the firmware at `f8bfc0d`, on the virtual device only: `Interleaved
  sampling`, and the device's spectrum left for Y-T. Not tried on a device.
- The virtual device of hantek2xx2-fw, at `a57ed1d`, on Linux, through the
  MCP server: found, connected, captures, the multimeter, the generator,
  and the end of the device. The GUI was not run with it on Windows and
  macOS, nor was the search for it, which takes a port in use for a program
  that listens, tried there but by the tests in the CI. What the lines
  above say of a virtual device was run on the one this repository had.
- The write timeout of 2 s on Windows: built for Windows and checked
  with clippy on Linux only, not run on Windows. With the read timeout
  of 10 ms for writes too, the GUI lost the device at times on Windows,
  with an error of a semaphore while the port was found (seen by the
  user), most likely `ERROR_SEM_TIMEOUT` of a write.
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
   with one 2C72, and on the virtual device.
3. The MCP tools `single` and `auto` answer as done when the scope has
   stopped or `Auto` is over, after an error of the device too: the error
   is then only in the state they answer. They are to answer with the
   error. And a test of a batch of settings of which the second fails:
   the readback after it should bring the window back to the device.
4. The arbitrary waveforms in the `Generator` tab and the MCP server: to
   select `Arbitrary` and `Arb 1` to `Arb 4`, those the device has, and
   to load a table, from a file for one. The picture can show the loaded
   table, read with `SOUR:ARB:DATA?`. With the slots of item 5 a table
   that was saved in `ARB1` to `ARB4` can be shown too; the firmware has
   no command that gives the built-in shape of a slot.
5. The firmware at `d7d2382` has what this program does not use yet, as
   its `docs/scpi.md` and its commits say; none of it was run from here,
   on a device or on the virtual one. `FIRMWARE` in
   `.github/workflows/ci.yml` is at `f159e78` and has to follow for the
   tests of any of it.
   1. The slots of the arbitrary waveforms, first in the library, then
      with item 4 in the `Generator` tab and the MCP server:
      `SOUR:ARB:SAVE <1-4>` saves the loaded table in a slot, which
      `ARB1` to `ARB4` then plays, after a restart too;
      `SOUR:ARB:LOAD <1-4>` makes a saved table the loaded one, so that
      `SOUR:ARB:DATA?` reads it; `SOUR:ARB:CLE <1-4>` brings the
      built-in shape back; `SOUR:ARB:CAT?` answers the codes in each
      slot, `0` for a built-in shape. `LOAD` of such a slot gives
      `-221`, a write that the flash did not take the new `-250`. The
      firmware did not run the slots on a device.
   2. The zero calibration, which this program does not start at all:
      `CAL:ZERO` now takes about 70 s, is of both channels, wants the
      probes disconnected and not the inputs shorted, and leaves both
      channels as they were with `-340`. Its result is for the supply
      the scope is on: `CAL:ZERO:POW?` tells that of now and that of the
      calibration, `EXT,BATT,...`, by which the GUI can say that a
      calibration is of the other supply. A new firmware starts without
      one: the pages of the flash moved. `CAL:ZERO:CLE` discards it.
      The read timeout and the note of 20 s in `scpi/mod.rs` and in
      `AGENTS.md` have to follow.
   3. A line that is not executed (too long, a byte that is not UTF-8, a
      bad block) answers `NAN` for each of its queries, where it
      answered nothing: see that the library takes it for the error of
      the line and reads `SYST:ERR?`, with a test.
   4. To look at, most likely without a change: `TRIG:EDGE:LEV?` is
      exact to the step of 1/25 division, 0.4 mV at 10 mV/div, and no
      more cut to whole mV, where the GUI or a test may round;
      `ACQ:SRAT?` and `ACQ:SRAT:MAX?` have nine digits; a change of the
      generator starts a new capture; the scope drops what a program
      left of its line, a wait of `*OPC` or `*WAI` too, when the port
      is opened anew.
   5. If asked for: the factory calibration saved to a file, `CAL:FACT?`
      and `DIAG:UFM?`, which `tools/scpi.py --factory` and `--ufm` of
      the firmware do already. `SYST:STOR?` has `damaged` and `absent`
      now; the library does not ask it.
6. Later, if at all: the transitions of the connection and the capture out
   of `ScopeApp`, to be tested without a window; the emulator of OpenOSC in
   one job of the CI, at a pinned commit, which fails without it. The
   number of channels in `Capabilities` comes with the ZT702S (item 1).
