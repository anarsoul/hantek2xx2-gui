# hantek2xx2-gui

An oscilloscope program for the Hantek 2xx2 handheld oscilloscopes (2C42,
2C72, 2D42, 2D72) that run the open firmware
[hantek2xx2-fw](https://github.com/anarsoul/hantek2xx2-fw), on Linux, macOS
and Windows. It controls the oscilloscope, the multimeter and the signal
generator over USB, with the firmware's
[SCPI commands](https://github.com/anarsoul/hantek2xx2-fw/blob/main/docs/scpi.md).

The oscilloscope of the ZOYI ZT703S and ZT706S with the
[OpenOSC](https://github.com/bve/OpenOSC) firmware is supported
[experimentally](hantek2xx2_gui/README.md#zoyi-with-openosc).

The program needs hantek2xx2-fw `v0.1.0-rc1` or later. Install the firmware
first: see its
[releases](https://github.com/anarsoul/hantek2xx2-fw/releases). To try the
program without a scope, see
[Virtual device](hantek2xx2_gui/README.md#virtual-device).

The program has been tested with a 2C72. The signal generator has been
tested with the virtual device only, not with a 2D42 or 2D72.

A scope with Hantek's own firmware speaks another protocol. Use
[hanteker](https://github.com/hkoosha/hanteker) for it.

The workspace has two crates:

- `hantek2xx2_gui`: the oscilloscope program. See its
  [README](hantek2xx2_gui/README.md) for what it does.
- `hantek2xx2_lib`: the library that it is built on.

## Installation

Download the file for your system from the
[releases](https://github.com/anarsoul/hantek2xx2-gui/releases):

| System | File |
|---|---|
| Windows, x86-64 | `hantek2xx2-gui-*-windows-x86_64.msi`, the installer, or `hantek2xx2_gui-*-windows-x86_64.exe`, the program alone |
| macOS, Apple silicon | `hantek2xx2-gui-*-macos-arm64.zip` |
| macOS, Intel | `hantek2xx2-gui-*-macos-x86_64.zip` |
| Linux, x86-64 | `hantek2xx2-gui-*-linux-x86_64.tar.gz` |
| Linux, ARM64 | `hantek2xx2-gui-*-linux-arm64.tar.gz` |

- **Windows:** The files are not signed. If SmartScreen shows a warning,
  click `More info`, then `Run anyway`.
- **macOS:** Extract the file and move `hantek2xx2-gui.app` to
  `Applications`. The application is not notarized by Apple, so macOS
  blocks it when it is opened for the first time. To allow it, open
  `System Settings`, `Privacy & Security`, and click `Open Anyway`.
- **Linux:** Extract the file and run `hantek2xx2_gui`. The user needs
  access to serial ports, see [USB access](#usb-access).

## Building from source

You need Rust 1.96 or newer.

    cargo run --release -p hantek2xx2_gui

See [CHANGELOG.md](CHANGELOG.md) for what changed.

## USB access

The scope with the open firmware is a USB serial port (CDC ACM,
`1209:0001`). Current operating systems need no driver for it: the port
appears as `/dev/ttyACM0` on Linux and as a COM port on Windows. On Linux,
add your user to the group that has access to serial ports, `dialout` or
`uucp`, and log in again:

    sudo usermod -aG dialout $USER

The program recognizes the scope by its USB manufacturer string,
`hantek2xx2-fw`, and on Windows by the USB IDs. A device with OpenOSC is
recognized the same way, by `OpenOSC` or `0483:572A`.

> **The USB port is not isolated from the inputs.** The probe ground is
> connected to the computer's ground through the cable. Do not measure a
> circuit that has another ground potential with the cable connected.

## Disclaimer

I take no responsibility if this program breaks your oscilloscope. Use it
at your own risk.

## Original work

This program is derived from
[hanteker](https://github.com/hkoosha/hanteker), commit `11f2b65` of its
`develop` branch at https://github.com/anarsoul/hanteker, and has the same
license, the GPL version 3: see [LICENSE](LICENSE). hanteker is a Rust port
of the C application at https://github.com/lucaoli/Hantek.

For developers and their agents: [AGENTS.md](AGENTS.md), with how the
program is built in [ARCHITECTURE.md](ARCHITECTURE.md) and what is to come
in [PLAN.md](PLAN.md).
