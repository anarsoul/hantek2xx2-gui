# hantek2xx2-gui: architecture

How the program is built: the crates and their modules, and how the GUI
works with the device. What is done and what is to come is in
[PLAN.md](PLAN.md); how to work on it, the protocol and the conventions are
in [AGENTS.md](AGENTS.md).

## Layout

A cargo workspace of two crates, edition 2024, all of the same version.

| Crate | What it is |
| --- | --- |
| `hantek2xx2_lib` | The protocol and the device. No UI, no threads. |
| `hantek2xx2_gui` | The scope on the desktop. egui and eframe. |

### hantek2xx2_lib

- `scpi/mod.rs`: `Scpi`, the client, over anything that is `Read + Write`:
  `send`, `command` (which asks `SYST:ERR?` in the same line and so
  returns when the command is done, with its error), `query` and its
  typed kinds, `query_block`, `query_frame_within`, `command_block` (a
  command whose value is a block of bytes: `SOUR:ARB:DATA`), `errors`. It
  knows the
  syntax and, but for the frame, nothing of what the commands mean.
- `scpi/frame.rs`: `Frame` and `Preamble`: what `WAV:FRAM?` answers, taken
  apart.
- `serial.rs`: the serial port, `SerialPort`, and `ports`, which finds
  the devices by the manufacturer string of the firmware, and on Windows,
  which does not tell it, by their USB IDs. The only place where the `serialport`
  crate is used: the library shows only its own types, so that what is
  underneath can be changed without changing the API. It is built without
  libudev, which it does not need to tell the USB IDs and strings of a
  port. It sets
  DTR, by which the firmware knows that a program has the port. On
  Windows it gives writes a timeout of their own, 2 s, through
  `SetCommTimeouts`: the crate has one timeout for reads and writes, and
  a write there ends only when the device has taken the bytes, which it
  holds off while its input buffer is full.
- `tcp.rs`: `TcpPort`, a connection to a device on a TCP port, whose end is
  an error and not silence, and `is_listening`, which tells whether a
  program listens at an address of this computer without connecting to it.
  On Linux a lost packet is sent again after 20 ms and not 200
  (`send_again_soon`): over WiFi queries are lost, and the device waits
  for each.
- `instrument.rs`: `Instrument`, the device: `open` (serial port),
  `connect` (TCP), then a method for each thing the
  device can be asked or told: `scope_settings` and the setters, `run`,
  `stop`, `single`, `force_trigger`, `auto_set`, `frame`, the mode, the
  remote mode, the multimeter, the generator, the table of its
  arbitrary waveform and the slots that save it, the calibration record
  of the FPGA. It keeps no copy of what
  the device is set to. After a reply that did not come in time it
  listens until the port is silent before it asks again. Its tests, in
  `instrument/tests.rs`, are against the virtual device of
  hantek2xx2-fw, the firmware run on the computer, which
  `tests/common/simulator.rs` starts, for the tests of the GUI too. Skipped
  unless `HANTEK2XX2_SIM` names it. `Port` is any of
  what a device is talked to through, for a program that learns only as
  it runs which: `Instrument::open_any`, `connect_any`.
- `instrument/arbitrary.rs`: the period of an arbitrary waveform as the
  generator plays it, of a table. The built-in shape of a slot is a table
  too: the firmware answers it to the query of the slot's table.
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

### hantek2xx2_gui

- `main.rs`: starts eframe with the remembered window size and the icon,
  takes `--connect` and `--run`, each with what to connect to if it is
  not the first device found, and the other arguments, sets up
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
  to: a serial port, the device of a serial number, or an address,
  as that of the virtual device of hantek2xx2-fw, which its tests use.
  It sets the device from its own spectrum to Y-T when it connects and
  when it starts capturing. While there is no device it
  looks every second for the serial ports that are devices and for the
  virtual device and tells the UI when there are others, `Found`. It sees
  within half a second that a network connection was closed.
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
  `spectrum.rs`, the view of the spectrum; `awg.rs`, the `Generator` tab
  and the tables of the arbitrary waveform;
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
  and spectrum. `export.rs`: CSV and PNG, and the files of the tables of
  the arbitrary waveform. `state.rs`: what is remembered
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
an `Instrument<Port>`, a serial port or a TCP connection, and nothing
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
  `Instrument::held` first and reads a frame only when that is another
  capture than the last frame, or more points of it: the query for a
  frame waits for one, 0.9 s with hantek2xx2-fw and as long as a capture
  takes with OpenOSC. `Instrument::frame` gives none when the device has
  nothing new, and the worker asks again. The parts of a capture have
  one number, so from 100 ms/div on `held` asks `WAV:SEQ?` and, for the
  points, `WAV:PRE?` of a channel that is on. That costs the device a
  copy of the channel: the worker waits `Instrument::held_pause`, 50 ms,
  between two of them. Below 100 ms/div the points are not asked, and
  `Part::is_news` goes by the number alone: the part that a stopped
  scope holds is not read again after a faster time base was chosen.
  While captures come one soon after the other, at 2 ms/div and faster
  (`Instrument::captures_quickly`), `held` is left out, for the query for
  a frame waits for the next capture by itself: `Worker::flowing`. That
  spares a line and its reply for each capture, which counts over WiFi.
  The next frame is asked for as soon as one begins to come
  (`Scpi::query_frame_and_next`), so that the device has the query when
  it is done with this one. Not before: without a trigger the device
  would wait 0.9 s for each of two. Whatever else is sent waits for the
  frame that was asked for, `Scpi::drop_coming`, for the device answers
  in order; the worker shows it first, `Worker::take_coming`.
  A command, a frame that is not new, or none in 250 ms, has it ask
  `held` again. The keys and the settings wait for a lost trigger once
  then, 0.9 s at the most.
  A slow capture that the device was taking when `Single` began the
  capturing is left out: the one that begins after is the single one.
- A capture without a trigger, in the roll mode and in the auto sweep
  when none came, has an x origin of 0 from the device.
  `Instrument::frame` places it as OpenOSC's are placed: as if the
  trigger was where it is set to be, which is where the device's screen
  has it, and in the roll mode with the newest point one interval
  before 0. `ACQ:ROLL?` and `TIM:OFFS?` are asked for that from
  100 ms/div on, once for each capture number: a change of either
  begins another capture, so the one that a stopped scope holds stays
  where it was when they change. If they cannot be asked, the frame is
  placed as the one before and not lost.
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
- `Remote mode` of `Settings`, `Command::RemoteMode`, tells the worker
  whether to put the device into its remote mode when it captures. It is
  of the program, in `State`, and the worker keeps it across connections.
  Without it the keys of the device work, and the worker asks for the
  settings every second while it captures, as it does with OpenOSC:
  `Worker::keys_while_capturing`. A change while it captures is sent at
  once.
- The device does not tell when its `Run/Stop` key stopped the scope.
  The worker sees it in the settings it reads while it captures, and
  tells the window each time: `Event::Halted`. The window shows `STOP`
  then, but its mode stays `Run`: captures come again when the scope is
  started at the device, which the worker sees by the second capture
  and reads the settings for at once. `Run` in the window sends
  `Command::Acquire` again, for which the worker starts the scope.
  `Stop` in the window does what the key does: `Command::Halt` stops
  the scope, and the window stays in `Run`, following it. So it is
  after a single capture, `Event::SingleTaken`.
- `Run` and `Stop` are what the `Run/Stop` key of the device is in each
  function, `ScopeApp::running`, `run` and `stop`. With the multimeter
  they are its hold, which the reading tells and the window does not
  keep: the device drops it when its function changes. With the
  generator they are its output, as the device told it. The window's
  mode is of the scope alone. In another function `ScopeApp::sync` sends
  `Command::Acquire` with `Stop`, for the scope stands still there, and
  `Command::Dmm` for as long as the device is the multimeter. Back at
  the scope, a mode of `Run` sends `Command::Follow`, as after
  connecting, after `Command::Dmm`, which ends the remote mode.
- After connecting the window goes to `Run` by itself, unless the
  trigger mode is `Single`, and sends `Command::Follow` in place of
  `Command::Acquire`: that does not start a scope that is stopped. The
  window is in `Run` from then on, as the scope says.
- The worker puts the device into its remote mode only while it
  captures and the scope runs, `Worker::lock`: a scope that is stopped
  keeps its keys, and is asked for its settings every second, so that
  its `Run/Stop` key is seen.
- Settings that could not be read, of the scope on connecting, of the
  generator or of the test signal, are unknown to the GUI: it sends none
  of them, and the worker reads them again every second until it has
  them, also while it captures and while it would wait otherwise. A
  failed read is no reason to change what the device is set to.
  `Lossy` in the tests of `device.rs` loses a reply for them.
- With the settings of the generator the worker reads the tables of the
  arbitrary waveform, the loaded one and those of the slots, the first
  time and after `Command::ApplyTables` only: the keys of the device
  cannot change them, and they are up to 10 KB. A slot without a saved
  table answers its built-in shape, 512 codes, which the GUI draws as any
  table; the catalog of the slots (`Instrument::arbitrary_slots`) tells
  that none is saved, for `Built-in` and for `Recall` and `Clear`.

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
