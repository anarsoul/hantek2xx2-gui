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
  The user has no 2D42 or 2D72. Somebody else tested the program on a
  2D42, with its generator; which of the settings and of the arbitrary
  waveforms were tried there is not recorded.
- The arbitrary waveforms and their slots, of the firmware at `278d62e`,
  which answers the built-in shape of a slot as a table,
  on the virtual device: the tests of the library (a table loaded, with
  LF and `;` among its bytes, and read back, the ones that are refused,
  the slots saved, recalled and cleared) and of the worker, and the GUI
  through the MCP server: each of them selected, a table loaded, saved,
  recalled and cleared, the built-in shapes and the saved ones drawn,
  one saved before the GUI connected too.
  The dialogs of `Open…` and `Save as…` were not run. Not tried on a
  device.
- Of the firmware at `87e18b4`, which answers as OpenOSC Panel's
  `COMMANDS.md` asks, on the virtual device only: the tests of the
  library and of the worker, with the amplitude of the generator as the
  peak-to-peak voltage, the parts of a capture at 100 ms/div and of the
  roll under one number, and a capture without a trigger placed where
  it was before. And the GUI through the MCP server, with a DC level
  on CH1 and so no trigger: a capture at 1 ms/div and one at
  100 ms/div from the left edge of the screen, the latter drawn in
  parts, the roll mode, and the amplitude of the generator set, read
  back and refused where it does not fit the offset. Not tried on a
  device.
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
- `Remote mode` of `Settings` turned off: run on the virtual device,
  through the MCP server and in the window: captures come, the settings
  are asked for every second, the change takes effect while it captures.
  On a 2C72, CH1 at 200 us/div with the test signal, through the MCP
  server: 45 captures a second with the remote mode and 21 without,
  turned off and on while it captured and before `Run`, the settings as
  they were afterwards. The user ran it in the window too. Not tried
  from here: the keys of the device while the program reads frames.
- The scope stopped at the device while the program captures without
  the remote mode: the worker, on the virtual device, with `STOP` and
  `RUN` sent in place of the key: `Event::Halted` both ways, and `Run`
  asked for again starts the scope. On a 2C72 with its `Run/Stop` key,
  CH1 at 500 us/div with the test signal, 22 captures a second, through
  the MCP server: `stopped_at_device` 0.6 s after the last capture,
  gone 70 ms after the first capture when the key started the scope,
  there again after the next press; `STOP`, `Run` and the hint in the
  window, `wait_for_capture` answers why, `acquire` with `run` starts
  the scope, the settings as they were afterwards. `Single` and the
  button of the window while it is stopped so, and OpenOSC, are in the
  items below.
- Following the scope after `Connect`: the worker on the virtual
  device, a scope that runs and one that is stopped, which is not put
  into the remote mode before it runs. On a 2C72 through the MCP
  server, CH1 at 500 us/div. Without the remote mode: connected while
  it ran, captures at once, 22 a second; stopped with its `Run/Stop`
  key, `stopped_at_device`. With the remote mode: connected to the
  stopped scope, `stopped_at_device` and no capture; its key started
  it, so it was not locked, and captures came, 31 a second, as the
  remote mode gives; connected while it ran, captures at once. Not
  tried: the trigger mode `Single` at connecting. OpenOSC is below.
  `stopped_at_device` was in the state of the MCP server then: now
  its `acquiring` is `stop`.
- `Stop` that stops the scope, `Command::Halt`: the worker on the
  virtual device: the scope stopped and out of the remote mode, started
  by `Run` and by `RUN` sent in place of the key, in the remote mode
  again. So after a single capture. On a 2C72 through the MCP server,
  CH1 at 200 us/div with the test signal, with the remote mode (45
  captures a second) and without (21 to 22): `stop` and `single`, also
  `single` while it captured, each left the scope stopped, as a new
  connection found it; `run` started it again; `stop` ended a `single`
  that waited for a trigger in `Normal`, the scope stopped. One or two
  captures more came after `stop`: the frame that was being read, and
  the capture the scope holds. Connecting to the stopped scope answers
  `acquiring` `stop`. The settings as they were afterwards. The user
  tried the buttons of the window on the 2C72. Not tried: the keys of
  the window, and what the screen of the device shows after `Stop` and
  `Single`.
- The same with OpenOSC: run on the emulator, the ZT703S, through the
  MCP server, 21 captures a second: connected while it ran, captures at
  once; `stop`, `single`, `single` while it captured, and `stop` of a
  `single` that waited for a trigger in `Normal` with no signal, each
  left the scope stopped, as a new connection found it, with
  `acquiring` `stop`; `run` started it. Not tried: the scope stopped
  and started at the device while the program captures. The emulator
  has no key for it, and a second connection takes the link from the
  first. Not tried on a device.
- A trigger on a channel that is off, which stopped capturing on a 2C72
  with `Data out of range (-222)`: the MCP tool `set` sent the level in
  volts of CH2, which was off, and the firmware applied it to CH1, on
  which it triggers then. The level is now sent in volts of the channel
  the device triggers on, and `set` refuses `trigger_source` of a
  channel that stays off, as the window does. Tried on the virtual
  device, with a test and through the MCP server; not on a device.

- The errors of `single` and `auto` in the MCP server, and a batch of
  settings of which the second fails: on the virtual device of the firmware
  `v0.1.0-rc1`, with tests of the worker and, for the MCP server, with a
  proxy that spoils `AUT` and `RUN`. Not tried on a device.
- Two channels with different x origins, as the firmware tells them, for
  `Math`, `XY` and the CSV file: `v0.1.0-rc1` on the virtual device of the
  firmware `v0.1.0-rc1`, through the MCP server, with the same sine at both
  inputs and `CH1 - CH2`. Channel 2 is 5 ns earlier from 200 ns/div to
  5 us/div and 50 ns from 10 us/div to 100 us/div; in the CSV 0.3 ns and
  2 ns at the most are left of it, with the trigger on either channel, and
  `XY` is a straight line. Not run on a device.
- `v0.1.0-rc1` as released was run by the user on Linux, on macOS on
  ARM64, and on Windows from the MSI.

## What is to come

1. OpenOSC: the generator, the ZT702S with its one channel, and reports
   of those who have a device. `SYST:PAR`, which `Instrument::set_mode`
   turns on, is left on when the program ends.
2. The menu next to `Connect` with two oscilloscopes, with one that
   has no serial number, and on Windows and macOS: it was run on Linux
   with one 2C72, and on the virtual device.
3. The firmware at `d7d2382` has what this program does not use yet, as
   its `docs/scpi.md` and its commits say; none of it was run from here,
   on a device or on the virtual one but the slots. `FIRMWARE` in
   `.github/workflows/ci.yml` is at `66385b9`, `v0.1.1`.
   1. The zero calibration, which this program does not start at all:
      `CAL:ZERO` now takes about 70 s, is of both channels, wants the
      probes disconnected and not the inputs shorted, and leaves both
      channels as they were with `-340`. Its result is for the supply
      the scope is on: `CAL:ZERO:POW?` tells that of now and that of the
      calibration, `EXT,BATT,...`, by which the GUI can say that a
      calibration is of the other supply. A new firmware starts without
      one: the pages of the flash moved. `CAL:ZERO:CLE` discards it.
      The read timeout has to follow.
   2. A line that is not executed (too long, a byte that is not UTF-8, a
      bad block) answers `NAN` for each of its queries, where it
      answered nothing: see that the library takes it for the error of
      the line and reads `SYST:ERR?`, with a test.
   3. To look at, most likely without a change: `TRIG:EDGE:LEV?` is
      exact to the step of 1/25 division, 0.4 mV at 10 mV/div, and no
      more cut to whole mV, where the GUI or a test may round;
      `ACQ:SRAT?` and `ACQ:SRAT:MAX?` have nine digits; a change of the
      generator starts a new capture; the scope drops what a program
      left of its line, a wait of `*OPC` or `*WAI` too, when the port
      is opened anew.
   4. `DIAG:UFM?` is saved to a file from `Settings`, on the virtual
      device only so far: to be run on a device, the file compared with
      that of `tools/scpi.py --ufm`. If asked for: the same for the copy
      of the factory calibration, `CAL:FACT?`, which `tools/scpi.py
      --factory` of the firmware does already. `SYST:STOR?` has `damaged` and `absent`
      now; the library does not ask it.
4. The firmware has no query that tells how many points the capture it
   holds has, without reading a channel: from 100 ms/div on the library
   asks `WAV:SEQ?`, `CHAN1:DISP?` and `WAV:PRE?` before each frame for
   it (`Instrument::held`), every 50 ms at the most
   (`Instrument::held_pause`), because `WAV:PRE?` has the device copy a
   channel. Seen on a 2C72 at 100 and 500 ms/div, in the scan and in
   the roll mode: four parts a second with 20 questions a second. A
   query of the number and the points together, in the
   firmware, would be one line. Nor does the firmware tell what a
   capture was taken with: one without a trigger that was taken before
   the roll mode or the horizontal position changed, and is read only
   after, is placed by the new settings (`Instrument::placement`). And what
   `Instrument::frame` does with a capture without a trigger relies on
   how many samples the firmware takes before the trigger (`PRE`,
   `SCAN_MARGIN`, `SCAN_PRE_LEAST` in `instrument.rs`): to be seen on a
   device, in the auto sweep without a signal and in the roll mode.
5. Later, if at all: the transitions of the connection and the capture out
   of `ScopeApp`, to be tested without a window; the emulator of OpenOSC in
   one job of the CI, at a pinned commit, which fails without it. The
   number of channels in `Capabilities` comes with the ZT702S (item 1).
