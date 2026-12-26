# Changelog

What changed from one release of hantek2xx2-gui to the next. The format is
that of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `Remote mode` in `Settings`: turn it off to capture without the remote
  mode of the device, so that its keys and its screen stay usable while
  the program runs, at about 20 captures per second instead of up to 60.
  The program then follows the settings changed with the device's keys,
  and shows `STOP` when the scope is stopped with its `Run/Stop` key;
  that key or `Run` continues. In the MCP server, `remote_mode` of
  `set`. Tested with a 2C72.
- The GUI and the library of
  [hanteker](https://github.com/hkoosha/hanteker), as of commit `11f2b65`
  of its `develop` branch, under the names `hantek2xx2_gui` and
  `hantek2xx2_lib`. The program keeps its settings in `hantek2xx2-gui` of
  the user's configuration folder, so it can be installed next to hanteker.
- The library has a SCPI client, `scpi::Scpi`.
- The library has the device over SCPI, `instrument::Instrument`: on a
  serial port, found by its USB IDs, or on a TCP connection.

- The oscilloscope of the ZOYI ZT703S and ZT706S with the OpenOSC firmware
  is supported, experimentally: the screen has the 10 divisions of the
  device, the controls offer the settings it has, and long captures are
  shown as the minimum and maximum of each interval. The generator is not
  supported. In the library,
  `Instrument::capabilities` tells what the connected device can be set to.
  Tested with a firmware emulator, not with a device.
- The multimeter of the ZOYI ZT703S and ZT706S with OpenOSC: the reading
  with its five digits, the statistics, `Hold`, `Relative`, and `AC mV` in
  addition to the measurements of the Hantek models. A temperature selected
  on the device is shown in °C. Tested with a firmware emulator, not with a
  device.
- `Max sample rate` in `Settings`: the highest sample rate of the device,
  for the grade of its ADC: 200 MSa/s, 142.9 MSa/s or 76.9 MSa/s, or
  250 MSa/s, which is above the rated speed of the ADC, and that skips some
  codes then. `max_sample_rate` in the MCP server. Needs firmware with
  `ACQ:SRAT:MAX`, from `831b7a3` on. Run on the virtual device only.
- The arrow next to `Connect` opens a menu of what to connect to: the
  oscilloscopes found over USB, with their models, serial numbers and
  serial ports, `Virtual device`, if it is running, and `Network`, an
  oscilloscope at an address given as `host:port`. `Connect` connects to the last choice, which is remembered,
  an oscilloscope by its serial number. `--connect` and `--run` take a
  target: a serial port, `serial:` with a serial number or `host:port`. In the MCP server, `connect` takes `port`, `serial_number`
  and `address`, and `get_state` lists the oscilloscopes found. The model
  and the serial number need firmware from `bf38dc2` on; Windows does not
  report the model. Run on a 2C72 and on the virtual device.
- Lib: `Instrument::connect_any`, a TCP connection as a `Port`, and
  `serial::PortInfo::model`.
- `Hold` and `Relative` with the multimeter, keys `H` and `R`: hold the
  reading, and show the difference from a reference. They show what is set
  with the device's keys too. In the MCP server, `multimeter` of `set`, and
  the statistics in `get_state`. Run on the virtual device only.
- Lib: `Instrument::dmm_statistics` gives the count, the mean and the
  number of the last reading too, as `DmmStatistics`. Needs firmware from
  `a6e07d3` on.
- Lib: `Instrument::set_max_sample_rate`, `ScopeSettings::max_sample_rate`
  and `Capabilities::max_sample_rates`.
- `Interleaved sampling` in `Settings`: off, a channel enabled alone is
  sampled by one half of the ADC below 1 µs/div, at half the rate, and the
  spectrum has no image of the signal at half the sample rate less its
  frequency. `interleaved_sampling` in the MCP server. Needs firmware with
  `ACQ:INT`, from `294e610` on. Run on the virtual device only.
- Lib: `Instrument::set_interleave`, `ScopeSettings::interleave`,
  `Capabilities::interleave` and `TimeMode::Fft`.
- The `Generator` tab shows an arbitrary waveform that is selected on the
  device, `Arbitrary` or `Arb 1` to `Arb 4`, and keeps it while other
  settings are changed. The program cannot select one or show its shape
  yet. `get_state` of the MCP server reports it as `arbitrary` or `arb1`
  to `arb4`. Before, the generator's settings could not be read while one
  was selected. Needs firmware from `c04f101` on to select one. Run on the
  virtual device only.
- Lib: the arbitrary waveforms of the generator: `Waveform::Arbitrary`
  and `Waveform::Arb1` to `Arb4`, and `Instrument::set_arbitrary`,
  `arbitrary` and `arbitrary_points` to load and read the table of
  `Waveform::Arbitrary`. `Scpi::command_block` sends a command whose
  value is a block of bytes.
- The `Generator` tab selects the arbitrary waveforms, `Arbitrary` and
  `Arb 1` to `Arb 4`, and shows their shape. `Arbitrary waveform` loads a
  table from a file and saves it to one, and saves it in the slots of the
  device, loads it from them and clears them. The MCP server selects them
  with `set`, tells the points of the tables in `get_state`, and has the
  tool `arbitrary` for the tables, which reads the built-in shape of a
  slot too. Needs firmware from `278d62e` on. Run on the virtual device
  only; the file dialogs were not run.
- Lib: the slots of the arbitrary waveforms, `Waveform::Arb1` to `Arb4`:
  `Instrument::save_arbitrary`, `load_arbitrary`, `clear_arbitrary`,
  `arbitrary_slots` and `arbitrary_slot`, which reads the table of a slot,
  or its built-in shape as a table if it holds none, and in
  `instrument::arbitrary` the period that the device plays of a table.
  Needs firmware from `278d62e` on. Run on the virtual device only.
- `Settings` has `Calibration record`, `Save as…`: it saves the
  calibration record that the device read from the UFM of its FPGA at
  power-on, 768 bytes with the factory calibration, to a file, as a
  backup: the UFM may hold the only copy.
  `Instrument::calibration_record` in the library. Run on the virtual
  device only.

### Changed

- `Math`, `XY` and the CSV file take both channels at the same times, by
  the x origin of each: the device samples channel 2 half a clock of its
  ADC before channel 1, and firmware that tells so gives the channels
  different x origins. Without this the math trace was gone then. Run in
  tests only, not with a device.
- The firmware has to follow OpenOSC Panel's `COMMANDS.md`, as
  hantek2xx2-fw does from 2026-12-20 on. Older versions of the firmware
  are not supported any more.
- Captures are read from hantek2xx2-fw as OpenOSC Panel's `COMMANDS.md`
  of 2026-12-21 has them: with three more fields in the first line of
  `WAV:FRAM?`, and with `NAN` and no error when the scope has no new
  capture within 0.9 s. The program asks again and shows no error. In
  the library, `Instrument::frame` and `Scpi::query_frame_within` give
  `None` then. Run on the virtual device and on a 2C72.
- The generator's `Amplitude` is the peak-to-peak voltage, 0 V to 5 V in
  steps of 2 mV, as on the device's screen: 2 Vpp is a signal from -1 V
  to 1 V. In the MCP server, `amplitude_vpp` replaces `amplitude_v`. In
  the library, `set_amplitude` and `GeneratorSettings::amplitude` are
  peak-to-peak. Run on the virtual device only.
- `Run` and `Stop` do what the device's `Run/Stop` key does in each
  function. The multimeter is read as long as it is selected, and `Stop`
  holds the reading; before, `Run` had to be pressed to read it. With the
  generator, `Run` and `Stop` turn the output on and off. When `Scope` is
  selected again, the program captures if the scope is running; before, a
  change of function stopped capturing. In the MCP server, `run` and
  `stop` of `acquire` do the same. Not tested with a device.
- A device that shows its own spectrum, `TIM:MODE FFT` of firmware from
  `12f3dc1` on, which it keeps when it is turned off, is set to Y-T when
  the program connects and when it starts capturing: the program makes
  its own spectrum, and the device sends fewer captures while it makes
  one. Before, the settings of such a device could not be read. Run on
  the virtual device only.
- When the settings of the scope, of the generator or of the test signal
  cannot be read from the device, the program no longer sends its own in
  their place. It reads them again every second, and its controls stay
  disabled until it has them; the MCP tool `set` answers with an error
  meanwhile, and `get_state` leaves out what is not known.
- The trigger level keeps its voltage when its source channel is moved or
  its scale changes: its marker moves with the trace, up to the edge of
  the screen. The firmware does the same from now on; with OpenOSC and an
  older firmware the program sends the level again.
- The program is for the open firmware, hantek2xx2-fw, and no longer opens
  a scope with Hantek's firmware. It connects to the scope's serial
  port, which it finds by the USB IDs, and needs no driver. On Linux the
  user needs access to serial ports: the group `uucp` or `dialout`.
- On Linux and macOS a scope is recognized by the USB manufacturer string
  of the firmware, `hantek2xx2-fw`, and no longer by the USB IDs, which
  other devices may have. Windows does not report the string, and the IDs
  are used there.
- The virtual device is the firmware itself, run on the computer:
  `hantek2xx2-sim` of hantek2xx2-fw, a program of its own with a window for
  its screen, its keys and the signals at its inputs. The program connects
  to it at `127.0.0.1:5025` and finds it there when it is running.
- The `Settings` window shows the version of the device's firmware.
- At 100 ms/div and slower the trace is drawn while the device captures
  it, in place of a count of the seconds until the capture is complete.
  `Roll mode`, under `Horizontal`, turns the roll mode of the device on
  and off, and a preset keeps it.
- A capture has all 3072 samples of the device's memory, and the
  spectrum is computed from all of them.
- `Run` and `Stop` start and stop the scope, as its `Run/Stop` key does,
  and the program follows that key: it captures while the scope is
  running, from `Connect` on, unless the trigger mode is `Single`. The
  device is in its remote mode only while the scope is running. `Single`
  stops the scope after its capture.
- The `Generator` tab and the MCP server show whether the generator's
  output is on as the device reports it, not only after it was turned
  `On` or `Off` in the program.
- A change of the generator's amplitude and offset together is no longer
  refused where the new amplitude did not fit the old offset. Run on the
  virtual device only.
- A change of the generator's trapezoid no longer sets `Rise`, `High` and
  `Fall` to 0 % on the way: the output keeps a shape between the old one
  and the new one. Run on the virtual device only.
- The histogram no longer keeps a channel that was turned off: it took
  the capture on the screen, which still had that channel, when it started
  anew.
- The minimum, maximum and average of the multimeter are the statistics
  that the device keeps. The program counted some readings twice, and one
  that was held again and again. `Reset` restarts them on the device.
- The spectrum's `Average` no longer starts anew when two captures arrive
  between two updates of the window, as they do at 50 captures a second and
  more. Run on a 2C72.
- With the multimeter, the status bar no longer says that the device's
  keys and screen are locked, which they are not there, and shows no
  capture rate.
- Captures have all 3072 points also after another program set
  `WAV:STAR` or `WAV:STOP` on the scope. Before, every capture was shown
  as incomplete then, and `Single` did not end. Run on the virtual device
  only.
- `Source` under `Trigger` no longer offers a channel that is off. A
  preset that triggers on such a channel no longer stops the capture with
  `Settings conflict (-221)`: the scope triggers on the other channel,
  and the trigger level is set at the same place on the screen, in volts
  of that channel. Before, the level could be out of that channel's range
  and stop the capture with `Data out of range (-222)`. The MCP tool `set`
  refuses `trigger_source` of a channel that is off, as the window does.
  Run on the virtual device only.
- A network connection that the device closes is reported at once, and not
  as a device that does not answer. `tcp::TcpPort` in the library, which
  `Instrument::connect` gives in place of a `TcpStream`.

### Removed

- The virtual device that was made in the program, with `--virtual`, the
  `Signals` in the control panel, and `virtual` and `signals` in the MCP
  server. Start `hantek2xx2-sim` and use `--connect 127.0.0.1:5025`.
- The arbitrary waveforms of the generator: the open firmware has none.
- `Capture rate`: it was for the patch of Hantek's firmware. The open
  firmware captures as fast as it can while the program reads it.
- The command-line tool and the patch for Hantek's firmware. They stay in
  hanteker.
