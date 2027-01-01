# Changelog

What changed from one release of hantek2xx2-gui to the next. The format is
that of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.1] - 2026-12-31

A release with faster captures over a slow connection, such as the WiFi bridge hantek2xx2-wifi. The program still needs hantek2xx2-fw `v0.1.0` or later. With the bridge, use `v0.1.1`: it keeps the keys of the scope locked in the remote mode.

### Changed

- At 2 ms/div and faster, the program asks for the next capture while the current one is still being received. With the virtual device and a simulated WiFi delay, this gives 30 to 37 captures per second with one channel instead of 22.
- On Linux 6.15 and later, a command that is lost on a network connection is sent again after 20 ms instead of 200 ms.

## [0.1.0] - 2026-12-30

The first release of an oscilloscope program for the Hantek 2C42, 2C72, 2D42 and 2D72 handheld scopes with the open firmware [hantek2xx2-fw](https://github.com/anarsoul/hantek2xx2-fw). It controls the oscilloscope, the multimeter and the signal generator over USB, on Linux, macOS and Windows.

### Before you start

- The program needs hantek2xx2-fw `v0.1.0` or later. It does not work with Hantek's own firmware: use [hanteker](https://github.com/hkoosha/hanteker) for that.
- [README.md](https://github.com/anarsoul/hantek2xx2-gui/blob/main/README.md#installation) tells how to install the program. The files are not signed for Windows or notarized for macOS, so both systems show a warning at the first start.
- The USB port is not isolated from the inputs of the scope. Do not measure a circuit that has another ground potential with the cable connected.
- To try the program without a scope, use the virtual device of the firmware, `hantek2xx2-sim`.

### Features

- **Oscilloscope:** the vertical, horizontal and trigger settings of the device, up to about 60 captures per second, single captures, `Auto`, and roll mode. `Remote mode` can be turned off to keep the keys and the screen of the device in use.
- **Display:** `Time`, `XY` and `Spectrum` views, sin(x)/x interpolation, persistence with colour grading, a histogram of the levels, and a warning when aliasing is likely.
- **Measurements:** voltages, frequency, period, duty cycle, pulse widths, rise and fall times, and cursors.
- **Spectrum:** computed from all 3072 samples of a capture, with averaging, markers and level cursors.
- **Math:** the sum, the difference or the product of the two channels.
- **Multimeter:** all the measurements of the device, with minimum, maximum and average, `Hold` and `Relative`.
- **Signal generator**, on the 2D42 and 2D72: square, ramp, sine, trapezoid and arbitrary waveforms, which can be loaded from a file and saved in the device. On the 2C42 and 2C72, the frequency and the duty cycle of the test signal.
- **Export and presets:** a capture as CSV or PNG, and settings saved under a name.
- **MCP server:** lets an AI agent, such as Claude Code, or another program on the same computer control the scope. It is off by default.
- **Library:** `hantek2xx2_lib`, a Rust library for the SCPI interface of the firmware.

### Known limits

- The program was tested with a 2C72 and a 2D42, the signal generator with the 2D42. The 2C42 and the 2D72 were not tested.
- The oscilloscope and the multimeter of the ZOYI ZT703S and ZT706S with the [OpenOSC](https://github.com/bve/OpenOSC) firmware are supported experimentally: they were tested with an emulator only. Their generator is not supported.
- The zero calibration cannot be started from the program. Use the settings list of the device.

The program is derived from [hanteker](https://github.com/hkoosha/hanteker).
