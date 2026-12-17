# Changelog

What changed from one release of hantek2xx2-gui to the next. The format is
that of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- The GUI and the library of
  [hanteker](https://github.com/hkoosha/hanteker), as of commit `11f2b65`
  of its `develop` branch, under the names `hantek2xx2_gui` and
  `hantek2xx2_lib`. The program keeps its settings in `hantek2xx2-gui` of
  the user's configuration folder, so it can be installed next to hanteker.
- `hantek2xx2_sim`, a simulated oscilloscope for the command line. It
  accepts the SCPI commands of the firmware on a TCP port, `127.0.0.1:5025`
  by default, and answers as the firmware does.
- The library has a SCPI client, `scpi::Scpi`, and a simulated device,
  `scpi::VirtualScpi`.
- The library has the device over SCPI, `instrument::Instrument`: on a
  serial port, found by its USB IDs, on the simulated device, or on a TCP
  connection to `hantek2xx2_sim`.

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
- `hantek2xx2_sim` and the virtual device answer `*ESE`, `SYST:CAP?`,
  `SYST:DMM:RES?`, the cursors, `CURS:...`, and the measurements,
  `WAV:MEAS?` and `MEAS:ITEM?`, as the firmware does. `SYST:KEY` works for
  `Run/Stop`, `Auto`, `Scope`, `DMM`, `AWG` and `Channel`.
- `Hold` and `Relative` with the multimeter, keys `H` and `R`: hold the
  reading, and show the difference from a reference. They show what is set
  with the device's keys too. In the MCP server, `multimeter` of `set`, and
  the statistics in `get_state`. Run on the virtual device only.
- Lib: `Instrument::dmm_statistics` gives the count, the mean and the
  number of the last reading too, as `DmmStatistics`. Needs firmware from
  `a6e07d3` on.
- `hantek2xx2_sim` and the virtual device answer `TRIG:POS`, `WAV:POIN`,
  `WAV:POIN:MODE` and `WAV:ENV?`, and `SYST:CAP?` with what can be set, as
  the firmware does. `WAV:PRE?` and `WAV:SNAP` are those of OpenOSC, as
  in the firmware.
- Lib: `Instrument::set_max_sample_rate`, `ScopeSettings::max_sample_rate`
  and `Capabilities::max_sample_rates`, and `ACQ:SRAT:LIM`, `ACQ:SRAT:MAX`
  and `WAV:RAW?` in the virtual device.
- `Interleaved sampling` in `Settings`: off, a channel enabled alone is
  sampled by one half of the ADC below 1 µs/div, at half the rate, and the
  spectrum has no image of the signal at half the sample rate less its
  frequency. `interleaved_sampling` in the MCP server. Needs firmware with
  `ACQ:INT`, from `294e610` on. Run on the virtual device only.
- Lib: `Instrument::set_interleave`, `ScopeSettings::interleave` and
  `Capabilities::interleave`, and `ACQ:INT` in the virtual device.
- `hantek2xx2_sim` and the virtual device have the spectrum of the
  firmware: `TIM:MODE FFT`, `DISP:FFT:WIND`, `DISP:FFT:AVER`,
  `DISP:FFT:REF`, `DISP:FFT:SCAL`, `DISP:FFT:FREQ`, `WAV:SPEC?`, and the
  cursors in Hz and dBV with it, with the levels that the firmware
  computes. A capture that is held while stopped is sent with the probe
  attenuation of now. Lib: `TimeMode::Fft`.

### Changed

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
  the screen. The firmware does the same from now on, and so does the
  virtual device; with OpenOSC and an older firmware the program sends the
  level again.
- The program is for the open firmware, hantek2xx2-fw, and no longer opens
  a scope with Hantek's firmware. It connects to the scope's serial
  port, which it finds by the USB IDs, and needs no driver. On Linux the
  user needs access to serial ports: the group `uucp` or `dialout`.
- The virtual device is a scope with the open firmware: 500 mV/div, a
  trigger level of 1 V and at most 200 MSa/s after it is connected.
- The virtual device captures as often as a 2C72 does: up to 62 times a
  second with one channel and 35 with both while the program captures. Its
  bandwidth limit and its input bandwidth act on a sine wave too, and its
  generator has the frequency steps of the device, 0.058 Hz.
- In the virtual device the trigger is no longer at the same sample in
  every capture: the edge comes up to 3 samples early, as on a 2C72,
  and the preamble tells where it is.
- At 100 ms/div and slower the auto sweep of the virtual device waits
  0.53 s for a trigger, as on a 2C72, and no longer the time of a whole
  capture, 31 s at 1 s/div. A signal that is faster than the sample rate
  triggers there too.
- A slow signal with slow edges, as a sine wave of 2 Hz, triggers the
  virtual device also while the program captures.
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
- `Stop` and the end of a single capture no longer stop the scope, and
  `Stop` no longer puts it back to stopped if it was before `Run`: the
  scope itself keeps running. `Run` and `Single` still start a scope that
  is stopped.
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
  `Settings conflict (-221)`: the scope triggers on the other channel.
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
