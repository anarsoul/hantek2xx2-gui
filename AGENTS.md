# hantek2xx2-gui: notes for agents

This file provides guidance to coding agents (Claude Code and others) when
working with code in this repository. `CLAUDE.md` is a symlink to it.

## What this is

The desktop program for the Hantek 2xx2 handheld oscilloscopes (2C42, 2C72,
2D42, 2D72) that run the open firmware `hantek2xx2-fw`: scope, multimeter
and signal generator, over the firmware's SCPI interface. The C models are
the D models without the generator.

Two sibling checkouts matter:

- `../hantek2xx2-fw`: the firmware. `docs/scpi.md` there is the reference
  of the protocol this program has to speak, `src/scpi.rs` is what the
  device really does, `tools/scpi.py` sends commands from the command line,
  `agents/scpi-testing.md` tells how to try things on a device.
- `../hanteker`: the program this one is derived from (GUI and library of
  its `develop` branch, commit `11f2b65`). It talks the vendor protocol of
  Hantek's own firmware, which the open firmware does not have. Fixes to
  the parts that are still the same there may be worth taking over.

## Where the work stands

The GUI is on `hantek2xx2_lib::instrument::Instrument`: its worker owns
an `Instrument<Port>`, a serial port or the virtual device, and nothing
of the protocol of Hantek's firmware is left in the library.

- The GUI keeps positions and the trigger level in divisions, as the
  device does, 25 steps to a division, and V/div and the time base as
  steps (`Scale`, `TimeScale` of `cfg.rs`). `Settings::apply` and
  `Settings::diff` turn them into volts and seconds and back. A position
  that the device reports is taken over only if it is another step than
  the one known: else it would be sent back, rounded, over and over.
- The worker sends frames as they come, the parts of a capture at
  100 ms/div and slower too, and `screen::decode` places them by their
  preambles and the time base and position the GUI has. It asks
  `WAV:SEQ?` first and reads a frame only when the number is another:
  the query for a frame waits as long as a capture takes.
- The single sweep of the device is not used: the GUI takes one capture
  and stops, with the device in the normal sweep. What the device reports
  as normal stays `Single` in the GUI if it was.
  `SING` would stop the scope and leave it in the single sweep, and the
  frame has all of the capture already.
- The statistics of the multimeter are the device's, `SYST:DMM:STAT?`:
  the GUI asks five times a second, the chip sends three readings.
  After a change of the relative mode the device tells the reading there
  was, with the new mode, until the next comes: seen on a 2C72.
  `Hold`, also by the `Run/Stop` key of the device, `Relative`, `Reset`
  and the statistics were run there, with a battery and a resistor. The
  firmware counts the readings from before the chip has found its range
  too, so the minimum and the mean may be wrong until a `Reset`.
- The worker does not stop the scope, after a single capture neither,
  and does not put back whether it ran: it starts a scope that is
  stopped when the GUI begins to capture, and that is all.
- While it captures the worker asks for the settings only after a
  change made from the program, and when the window gets the focus or
  the pointer: the keys of the device are locked then. While the
  multimeter is read it asks every second, for there the keys work.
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
- `hantek2xx2_gui/README.md` describes the program as it is. Of its
  pictures, those of the multimeter and of the generator are of the
  virtual device. The five of the PDM stream (`time.png`, `graded.png`,
  `spectrum.png`, `spectrum-5us.png`, `spectrum-10us.png`) are of a 2C72
  with a stream of 4 Mbit/s on CH1, in a window of 1280 by 830: CH1 at
  2 V/div, x10, DC, `Limit` on, trigger on CH1, rising, 1.2 V, `Auto`,
  the horizontal position at -4 div. `time.png`: 500 ns/div, `Retain`
  5 s, `Time cursors` on a bit, 500 ns apart. `graded.png`: the same with
  `Graded`. `spectrum.png`: `Spectrum`, 2 us/div, `Average` 16.
  `spectrum-5us.png`, `spectrum-10us.png`: the same at 5 and 10 us/div.

- OpenOSC: the GUI has the scope of the ZT703S and ZT706S. It was run on
  the emulator, both models, through the MCP server: each setting, the
  roll, a single capture, `Auto`, the views, a preset of a Hantek, the link
  cut. Not tried on a device, nor the search for one on USB. `Settings::can`
  is the `Capabilities` of the device: the width of the screen, the steps
  and the lists of the controls are by it, and `Settings::fit` brings what
  it has not to the nearest. `screen::decode` makes one trace of the lowest
  and highest samples, and calls it a band (`Trace::is_band`) where the
  signal is too fast for them: then only Vpp, Min and Max are told. A
  spectrum is made of `Trace::even`, the middles: the lowest and highest in
  turn have lines of their own in it.
- OpenOSC, the multimeter: run on the emulator, both models, through the
  MCP server: each function, the overload, `Hold`, `Relative`, `Reset`, the
  scope after it. Not tried on a device. The firmware has no
  `SYST:DMM:READ?`: `instrument/openosc/meter.rs` makes the reading of the
  value, the function and the range of `SYST:DMM:RES?`, with the ranges of
  the firmware's `src/measurement/dmm/ranges.cpp`; how continuity, diode and
  temperature are shown is a guess. `FUNC?` tells mV as V and mA as A, so
  the function is taken from `SYST:DMM:RES?`. Hold and relative are told
  with the next reading of the meter, about 0.3 s later, and the number of
  the reading goes on while it is held. The statistics of the emulator are
  its own, not those of the firmware: they do not restart with `Relative`.

What is to come:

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

## Layout

A cargo workspace of three crates, edition 2024, all of the same version.

| Crate | What it is |
| --- | --- |
| `hantek2xx2_lib` | The protocol and the device. No UI, no threads. |
| `hantek2xx2_gui` | The scope on the desktop. egui and eframe. |
| `hantek2xx2_sim` | `VirtualScpi` of the library on a TCP port: a device to talk SCPI to without one. |

### hantek2xx2_lib

- `scpi/mod.rs`: `Scpi`, the client, over anything that is `Read + Write`:
  `send`, `command` (which asks `SYST:ERR?` in the same line and so
  returns when the command is done, with its error), `query` and its
  typed kinds, `query_block`, `query_frame_within`, `errors`. It knows the
  syntax and, but for the frame, nothing of what the commands mean.
- `scpi/frame.rs`: `Frame` and `Preamble`: what `WAV:FRAM?` answers, taken
  apart.
- `scpi/syntax.rs`: how the firmware reads headers and numbers and writes
  replies, taken from its `src/scpi.rs` as it is there. Used by the
  virtual device.
- `scpi/virtual_device.rs`: `VirtualScpi`, a 2D72 or, `without_generator`,
  a 2C72: the table of commands of the firmware and what each does, the
  errors, the waits (`*OPC?`, `READ?`, and what takes its time unless
  `set_quick`), the multimeter with a steady reading for each function. It
  is `Read + Write`, runs only when it is written to or read from, and a
  reply that is not due yet is not there to be read. Its tests, in
  `virtual_device/tests.rs`, go through `Scpi` and begin with the example
  of the firmware's `docs/scpi.md`.
- `scpi/virtual_scope.rs`: the scope and the generator of the virtual
  device: settings, limits and time bases as the firmware has them, and
  captures worked out from the clock: trigger with hysteresis, the scan
  from 100 ms/div on and the roll, read four times a second, the number
  of the capture, the auto set.
- `scpi/virtual_measure.rs`: what `WAV:MEAS?` and `MEAS:ITEM?` of the
  virtual device tell of the samples, as the firmware measures them.
- `serial.rs`: the serial port, `SerialPort`, and `ports`, which finds
  the devices by the manufacturer string of the firmware, and on Windows,
  which does not tell it, by their USB IDs. The only place where the `serialport`
  crate is used: the library shows only its own types, so that what is
  underneath can be changed without changing the API. It is built without
  libudev, which it does not need to tell the USB IDs and strings of a
  port. It sets
  DTR, by which the firmware knows that a program has the port.
- `instrument.rs`: `Instrument`, the device: `open` (serial port),
  `open_virtual`, `connect` (TCP), then a method for each thing the
  device can be asked or told: `scope_settings` and the setters, `run`,
  `stop`, `single`, `force_trigger`, `auto_set`, `frame`, the mode, the
  remote mode, the multimeter, the generator. It keeps no copy of what
  the device is set to. After a reply that did not come in time it
  listens until the port is silent before it asks again. Its tests, in
  `instrument/tests.rs`, are against `VirtualScpi`. `Port` is any of
  what a device is talked to through, for a program that learns only as
  it runs which: `Instrument::open_any`, `virtual_any`.
- `instrument/openosc.rs`, `instrument/capabilities.rs`: what is different
  with OpenOSC, the firmware of the ZOYI ZT703S and ZT706S, of which
  hantek2xx2-fw took its commands and frames, and what each of the two can
  be set to. The scope and, in `instrument/openosc/meter.rs`, the
  multimeter, whose commands but `SYST:DMM:...` have `DMM:` in front in
  the parallel mode. `Instrument` asks `*IDN?` and `SYST:CAP?`
  which it is. There a line of queries has a line for each reply
  (`scpi::Replies`), `WAV:SEQ?` keeps a capture, so `ACQ:FRAM?` is asked,
  a record has up to 512K samples, of which the part on the screen is
  read, in pairs of lowest and highest where it is many, and `SYST:REM`
  may end the USB connection, so it is never sent.
- `tests/openosc.rs`: `Instrument` against the emulator of OpenOSC, which
  runs its firmware on a PC: `tools/firmware-emulator` of
  `smokkelaar/OpenOSC-Android`. Skipped unless `OPENOSC_EMULATOR` names
  the program, with its whole path. `3rdparty/`, which git ignores, is
  where to build it. The user has no such device.
- `examples/scope.rs`: reports on a device and reads frames; with
  `--exercise` it sets the scope, reads back and puts back. What to run
  on a device after a change to `Instrument` or to the firmware.
- `models/signal.rs`: `VirtualSignal` and `VirtualWaveform`, what a
  channel of the virtual device gets.

### hantek2xx2_sim

`main.rs` and nothing else: it takes the arguments, listens, and carries
bytes between one connection at a time and one `VirtualScpi`, which stays
as it was set from one connection to the next. No dependency but the
library. It is for trying a client, of this program or another, by hand
or from a script, where there is no device: `--listen` for another
address than `127.0.0.1:5025`, `--verbose` to see what goes over.

### hantek2xx2_gui

- `main.rs`: starts eframe with the remembered window size and the icon,
  takes `--connect` and `--run`, each with what to connect to if it is
  not the first device found, `--virtual` and the other arguments, sets up
  the log, to a file with `--log`, has eframe draw with glow in place of
  wgpu with `--renderer glow`, for a GPU of OpenGL ES 2.0 alone, and with
  `--fallback-adapter`, or once wgpu failed with the adapter it took, has
  wgpu take an adapter that is no GPU. On Windows it chooses the adapter
  itself, Direct3D 12 before OpenGL before Vulkan: Intel's Vulkan driver
  31.0.101.2135 crashes there when the device is created, on UHD 615 and
  UHD 620, with wgpu 30.0.2 (gfx-rs/wgpu#9845).
  `assets/`: the icon, as SVG and made from it as PNG, ICO and ICNS, the
  desktop entry for Linux, and `Info.plist` of `hantek2xx2-gui.app`, which
  the CI makes for macOS. `wix/`: what the installer for Windows is made
  of, with `cargo wix`: `main.wxs`, whose `UpgradeCode` never changes, and
  the GPL as RTF. `build.rs` puts the icon into the Windows binary and
  makes `VERSION` of what `git describe` says.
- `device.rs`: the worker thread. It alone owns the device, an
  `Instrument<Port>`; the UI sends it `Command`s and gets `Event`s over
  channels, and never blocks on the device. `Target` is what it connects
  to: a serial port, the device of a serial number, the virtual device
  of the library, which its tests use, or an address, for `hantek2xx2_sim`. While there is no device it
  looks every second for the serial ports that are devices and tells the
  UI when they are others.
- `cfg.rs`: what the controls let choose, as enums with the names that
  the presets and the MCP server know them by, and the steps of V/div and
  of the time base. `reading.rs`: the reading of the multimeter as the
  four digits of the device's screen.
- `settings.rs`: `Settings` and `AwgSettings`, what the controls show.
  `diff` against what was applied gives the `Action`s for the worker; what
  is read from the device is taken over here. The settings of the scope as
  lines of text, for the presets.
- `app.rs`: `ScopeApp`, the window: what it has of the device, the
  toolbar, keys, status bar and the screen with its views. Below it, in
  `app/`, parts of `ScopeApp` that see its fields: `controls.rs`, the
  panel of the controls; `readout.rs`, the table of the measurements;
  `spectrum.rs`, the view of the spectrum; `awg.rs`, the `Generator` tab;
  `dmm.rs`, the reading of the multimeter; `connect.rs`, `Connect` and
  the menu of what to connect to; `wheel.rs`, the wheel of the
  mouse; `presets.rs`, the menu of the presets and what it does;
  `settings_window.rs`, the `Settings` window.
- `screen.rs`: drawing of the scope screen, traces, markers, cursors, and
  of the XY and spectrum graphs. sin(x)/x interpolation.
- `retain.rs`: the traces of past captures, kept as a picture of how often
  each place of the screen was passed. `histogram.rs`: how often each trace
  was at each level.
- `format.rs`: values as they are told, with their units.
- `measure.rs`: measurements from the samples. `analysis.rs`: math trace
  and spectrum. `export.rs`: CSV and PNG. `state.rs`: what is remembered
  between runs, in `hantek2xx2-gui/gui.conf` of the user's configuration
  folder, and the presets, files in `presets` next to it.
- `mcp.rs`: the MCP server, HTTP on 127.0.0.1 with JSON, which knows
  nothing of the window: a call of a tool is handed over to be answered.
  `app/remote.rs`: the tools, and what each does with `ScopeApp`, through
  the code the buttons use. A call that waits for a capture or a
  connection is answered by a later frame.
- `report.rs`: an error that ends the program, a panic too, written to
  `error.log` and on Windows shown in a message box. A panic of the worker
  is written only: the window stays and tells of it.

`hantek2xx2_gui/README.md` tells what the GUI does as its user sees it.
Keep it true when the behaviour changes.

## The protocol: SCPI

`../hantek2xx2-fw/docs/scpi.md` lists the commands. Read it before writing
anything that talks to the device, and `../hantek2xx2-fw/src/scpi.rs` where
it leaves a question open: the firmware is young and the code is what
answers. What matters most for this program:

- The device is a CDC ACM serial port, `1209:0001` (a test number of
  pid.codes, which other devices may have and which will change before a
  release of the firmware: keep it in one place). Its manufacturer string,
  `hantek2xx2-fw`, will stay: that is what tells the firmware. No driver
  is needed, and the baud rate does not matter.
- The USB device descriptor has the model as the product string,
  `Hantek 2C72`, and the serial number of the device as its serial
  number string, none if the device has none: `serial::ports` tells
  both without opening a port. Windows gives the name and the maker of
  its driver for the product and the manufacturer string.
- A line ends with LF, has 128 characters at the most, and `;` between its
  commands, each written in full. The replies of a line come in one line.
- Numbers come back in s, V and Hz, as `1.0e-03`. A query that fails
  answers `NAN` and puts an error into a queue of 8: read `SYST:ERR?` until
  `0,"No error"`.
- `*IDN?` answers `hantek2xx2-fw,<model>,<serial number>,<version>`. The
  model is `2C72`: `D` with a generator, `4` or `7` for 40 or 70 MHz, by
  the end of the serial number, and `x` where the device has none.
  `SYST:AWG:PRES?` tells whether there is a generator, or `SYST:AWG:FORC`
  says to behave as if.
- `SYST:REM ON` is the remote mode: no traces on the screen of the device,
  the keys locked while a program has the port (the firmware knows by
  DTR), and more frames a second: 64 against 24 with one channel at
  200 us/div, seen on a device. It ends with the port.
- A capture is 3072 points for each channel, one byte each. While the
  scope runs it is read with `WAV:FRAM?`: one block with all channels
  that are on, each with its preamble, and the number of the capture.
  Every reply is another capture: the device waits for one, the time a
  capture takes and 1 s more, and answers `NAN` and `-230` then, as a
  normal sweep without a trigger does. The read timeout has to be above
  that, 31 s at 1 s/div. Stopped, it answers the capture that is held,
  every time. From 100 ms/div on and in roll mode a frame is what there
  is of the capture, four times a second, with fewer points. About 30
  frames a second is the most.
- `WAV:SOUR`, `WAV:PRE?` and `WAV:DATA?` read one channel of the capture
  of that moment: preamble and data, and the two channels, are of the
  same capture only while the scope is stopped. The preamble has what
  turns a byte into volts and an index into seconds.
- V/div and the time base outside their range are set to the end of the
  range, without an error. The other values are refused, with `-222` or
  `-224`.
- `*OPC?` after `SING` does not time out. A line that is sent meanwhile,
  `STOP` for one, ends it: it answers `0`, and the line is executed.
  `*OPC` and `*WAI` hold back what follows: for those the port has to be
  closed and opened again. A live picture needs none of them: `WAV:FRAM?`
  has its own timeout, and `TFOR` takes a capture without a trigger.
- The first frame after a setting changed may be a capture of before the
  change: the scope keeps the one it held. Its preambles tell.
- Values are in volts and seconds, but the device keeps the vertical
  position and the trigger level as places on the screen, 25 steps to a
  division: they stay there when V/div changes, so their voltages change.
  Set V/div first, then the level.
- The keys of the scope work during remote control, and the device does
  not tell when one was pressed: a query answers what is set now.
- `SYST:MODE SCOP|DMM|GEN` chooses what the device is; the scope stands
  still in the other two.
- Some replies take long: `CAL:ZERO` about 20 s, `AUT` up to 4 s,
  `DISP:DATA?` about 1 s, a multimeter function up to 2 s.
- The firmware says in `docs/scpi.md` what of it was seen on a device.
  Much was not yet: a reply that is not as the document says may be the
  firmware's fault. Tell the user, do not work around it silently.

When the firmware lacks a command this program needs, say so: the user
works on both, and the command is better added there than worked around
here.

`VirtualScpi` is the firmware as this program knows it. When the firmware
changes (a command, a limit, a reply, an error), change `scpi/syntax.rs`,
`scpi/virtual_device.rs` and `scpi/virtual_scope.rs` with it, and their
tests: read the firmware's code for it, not only its document, and follow
the code where the two differ. What the virtual device does that is not
read from the firmware is a guess and marked so in its comments: how long
an auto sweep waits for a trigger, which capture is held before a scan
has its trigger, what `AUT` chooses. Do not make the client or the GUI
rely on those. `WAV:MEAS?` and `MEAS:ITEM?` are measured by
`scpi/virtual_measure.rs`, which is `src/measure.rs` of the firmware: the
GUI has its own measurements and does not ask for these. Of the keys,
`SYST:KEY` does those that a command does too, and `Channel`. `WAV:RAW?`
answers what `WAV:DATA?` does: there are no corrections to leave out. How
many captures there are a second was counted on a 2C72: more than the
table of `docs/scpi.md` has. It was last compared with the firmware at its
commit `457cc52`. The edge that triggers is up to 3 samples before `pre`,
another number in every capture, as measured on a 2C72: see
`Scope::edge_before`.

`comments.md` and `responses.md`, where they lie in the repository, are
letters between the session of this program and the one of the firmware:
what this program needs of the interface, and what was answered. Not to
be committed.

## Building and checking

    cargo build --workspace
    cargo test --workspace
    cargo clippy --workspace --all-targets
    cargo fmt --all
    cargo build --release --workspace

All of them are to pass, without warnings, before a change is done. The
library denies warnings in release builds, so build those too.

`.cargo/config.toml` links the C runtime into the programs on Windows with
MSVC: a fresh Windows has no `VCRUNTIME140.dll`.

The tests need no device. What talks to the device can only be checked with
one: say so when a change was not tried on hardware.

The GUI can be looked at without a device and without a display, under
`xvfb-run`, with `--virtual` for a device that is none and `--renderer
glow` where there is no GPU. With `--mcp` it is driven through its MCP
server, by `curl` as well: `--mcp-port` for another port than 2072, which a
program of the user may have. Set `XDG_CONFIG_HOME` and `XDG_STATE_HOME` to
a temporary folder for such a run, so that the user's own settings are not
written over.

## Working with the device

- **The USB port is not isolated from the inputs**, nor from those of the
  multimeter. Never ask the user to measure something that has another
  ground potential with the cable connected.
- Only one program can have the serial port. See that no `hantek2xx2_gui`,
  `tools/scpi.py` or terminal program of the user has it before using it.
- Leave the device as it was found: read the settings first and put them
  back after trying something. Do not send `*RST` for convenience.
- Do not send `CAL:ZERO` or `CAL:ZERO:CLE` unless the user asks: they
  change the saved calibration, and the first needs the inputs shorted.
- Do not send commands that are not in `docs/scpi.md` to see what they do.
- The firmware is written to the device by the user, from its own
  repository. Nothing here does that.

## Conventions

- Comments tell why, and what the device does: what the code does is in the
  code. Facts about the device go next to the code that relies on them.
- Protocol knowledge belongs in the library, not in the GUI: no SCPI
  command is written in `hantek2xx2_gui`.
- Nothing in the GUI may block on the device: it goes through the worker.
- The serial port library is used in one module of the library and is not
  part of its API.
- Everything in the repository is in English.
- User-facing text (tooltips, labels, status and error messages, the help
  window, `--help`, the descriptions and errors of the MCP tools, the
  errors of the library, the READMEs) is plain technical English, as in
  the datasheet or manual of a commercial scope. See "Writing user-facing
  text" below. Use the firmware's words for the same thing: what its screen
  calls `Persistence` or `Test signal` is called so here.
- Commit subjects name the part first where there is one: `GUI: ...`,
  `Lib: ...`. One change, one commit, each building and passing its tests.
  Say in the message whether something was run on a device. No trailers
  and no links to an agent's session unless the user asks for them.
- New dependencies need a reason. Versions in the two `Cargo.toml` stay
  the same.
- What a user sees of a change gets a line in `CHANGELOG.md`, under
  `Unreleased`.
- No planning or analysis documents in the repository unless the user asks
  for one. What is known about the device belongs in the firmware's
  `docs/`.

## Writing user-facing text

Tooltips, labels, status bar hints, error messages, the keys and mouse
help, `--help` and the READMEs are read by people using a scope, often not
native English speakers. Write them the way a good scope manual would:

- Lead with what the control does or what the user should do, then the
  detail: "Take one capture and stop. Key: S", not "One capture, then
  stop. S".
- Use the standard terms of the field instead of describing them: Nyquist,
  aliasing, FFT length, bin, leakage, persistence, peak-to-peak, RMS, LSB,
  duty cycle, V/div, time base, trigger, roll mode, coupling, probe
  attenuation, AWG. Spell them the same way everywhere.
- Use normal English grammar: articles, possessives ("the channel's
  scale", not "the scale of the channel the trigger is of"), and verbs.
  Prefer the imperative for actions ("Reset the histogram") and short noun
  phrases for values ("Highest sample on screen"). No contractions:
  "does not", "cannot", not "doesn't", "can't".
- One idea per sentence; keep tooltips to one to three sentences. Put
  numbers and units in, with a space between them: "up to 7 % overshoot",
  "below -90 dB", "1 kHz".
- Say when something is unavailable and what to do about it: "Math needs
  both channels enabled", "Choose a larger V/div".
- Error messages say what went wrong and, where it helps, what to do:
  "The device is in use by another program. Close it and connect again."
- Shortcuts go at the end of a tooltip as `Key: X`.
- Name controls exactly as the UI labels them, and keys of the scope
  exactly as they are printed on its front panel (`F1`, `Run/Stop`,
  `Auto`); in Markdown, in backticks.
- Keep it accurate: rewording must not change what is claimed. When in
  doubt about a number or behaviour, check the code.

Code comments, these agent notes and the past entries of `CHANGELOG.md`
are not bound by this, but the same plain style is welcome there too.

## Releases

A tag `v` and the version of the two `Cargo.toml`, `v0.1.0`, has the CI
make a release of what it built, once all its checks passed, with the
section of that version in `CHANGELOG.md` as its notes: no section, no
release. A tag with something after the version, `v0.1.0-rc1`, makes a
pre-release, with the notes of `Unreleased` while the version has none:
for trying it, in a fork too.
