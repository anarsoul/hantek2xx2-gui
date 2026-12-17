# hantek2xx2-gui: architecture

How the program is built: the crates and their modules, and how the GUI
works with the device. What is done and what is to come is in
[PLAN.md](PLAN.md); how to work on it, the protocol and the conventions are
in [AGENTS.md](AGENTS.md).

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
  of the capture, the auto set, and with `TIM:MODE FFT` the average of the
  spectra of the captures, `Spectrum`.
- `scpi/virtual_measure.rs`: what `WAV:MEAS?` and `MEAS:ITEM?` of the
  virtual device tell of the samples, as the firmware measures them.
- `scpi/virtual_fft.rs`: the spectrum of the virtual device, `WAV:SPEC?`,
  as the firmware makes it: its `src/fft.rs`, without what only draws it.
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
  of the library, which its tests use, or an address, for `hantek2xx2_sim`.
  It sets the device from its own spectrum to Y-T when it connects and
  when it starts capturing. While there is no device it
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

## How the GUI works with the device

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
- Settings that could not be read, of the scope on connecting, of the
  generator or of the test signal, are unknown to the GUI: it sends none
  of them, and the worker reads them again every second until it has
  them, also while it captures and while it would wait otherwise. A
  failed read is no reason to change what the device is set to.
  `VirtualScpi::lose_reply` lets the tests lose a reply.

## OpenOSC

- `Settings::can` is the `Capabilities` of the device: the width of the
  screen, the steps and the lists of the controls are by it, and
  `Settings::fit` brings what it has not to the nearest. `screen::decode`
  makes one trace of the lowest and highest samples, and calls it a band
  (`Trace::is_band`) where the signal is too fast for them: then only Vpp,
  Min and Max are told. A spectrum is made of `Trace::even`, the middles:
  the lowest and highest in turn have lines of their own in it.
- The multimeter: the firmware has no `SYST:DMM:READ?`:
  `instrument/openosc/meter.rs` makes the reading of the value, the
  function and the range of `SYST:DMM:RES?`, with the ranges of the
  firmware's `src/measurement/dmm/ranges.cpp`; how continuity, diode and
  temperature are shown is a guess. `FUNC?` tells mV as V and mA as A, so
  the function is taken from `SYST:DMM:RES?`. Hold and relative are told
  with the next reading of the meter, about 0.3 s later, and the number of
  the reading goes on while it is held. The statistics of the emulator are
  its own, not those of the firmware: they do not restart with `Relative`.
