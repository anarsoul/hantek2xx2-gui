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

> **Work in progress.** The program connects to a scope and shows its
> signals, but parts of it are not adapted to the open firmware yet. Start
> it with `--virtual` to try it with a simulated scope.

A scope with Hantek's own firmware speaks another protocol. Use
[hanteker](https://github.com/hkoosha/hanteker) for it.

The workspace has three crates:

- `hantek2xx2_gui`: the oscilloscope program. See its
  [README](hantek2xx2_gui/README.md) for what it does.
- `hantek2xx2_lib`: the library that it is built on.
- `hantek2xx2_sim`: a simulated oscilloscope. It accepts the SCPI commands
  of the firmware on a TCP port and answers as the firmware does, for
  trying a program without a device:

      cargo run --release -p hantek2xx2_sim -- --verbose
      nc 127.0.0.1 5025

  The oscilloscope program connects to it with `Network` in the menu next
  to `Connect`, or with `--connect 127.0.0.1:5025`.

## Building from source

You need Rust 1.96 or newer.

    cargo run --release -p hantek2xx2_gui -- --virtual

See [CHANGELOG.md](CHANGELOG.md) for what changed.

## USB access

The scope with the open firmware is a USB serial port (CDC ACM,
`1209:0001`). Current operating systems need no driver for it: the port
appears as `/dev/ttyACM0` on Linux and as a COM port on Windows. The
program recognizes the scope by its USB manufacturer string,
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
