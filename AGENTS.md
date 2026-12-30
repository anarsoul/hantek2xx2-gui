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

## Other notes

- [ARCHITECTURE.md](ARCHITECTURE.md): the crates and their modules, and
  how the GUI works with the device. Keep it true when the code changes.
- [PLAN.md](PLAN.md): what was tried on a device or the emulator, and what
  is to come. Change it when an item is done or a new one is found.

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
  The first line is `<sequence>,<channels>,<samples>,<interval>,<record>`;
  OpenOSC sends the first two fields only. Every reply is another
  capture, or more points of one: the device waits 0.9 s for it at the
  most and answers `NAN` then, without an error, as in a normal sweep
  without a trigger; the query is sent again. Stopped, it answers the
  capture that is held, every time, and `NAN` if there is none. From
  100 ms/div on and in roll mode a frame is what there is of the
  capture, four times a second, with fewer points. About 30 frames a
  second is the most.
- `WAV:SOUR`, `WAV:PRE?` and `WAV:DATA?` read one channel of the capture
  of that moment: preamble and data, and the two channels, are of the
  same capture only while the scope is stopped. The preamble has what
  turns a byte into volts and an index into seconds.
- The parts of a capture that is still taken, and those of the roll
  until it has 3072 points, have the number of their capture and more
  points each. `WAV:SEQ?` tells the number only: the points are in
  `WAV:PRE?` of a channel that is on. The roll with all its points is
  another capture each time it is read.
- A capture without a trigger, in the roll mode and in the auto sweep
  when none came (`TRIG:STAT?` answers `AUTO`), has an x origin of 0:
  the time is counted from its first point. `Instrument::frame` places
  it where the device's screen has it.
- `SOUR:VOLT` is the peak-to-peak voltage, 0 V to 5 V in steps of 2 mV.
  Half of it and the offset together are 2.5 V at the most.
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
- Some replies take long: `CAL:ZERO` about 70 s, `AUT` up to 4 s,
  `DISP:DATA?` about 1 s, a multimeter function up to 2 s.
- The firmware says in `docs/scpi.md` what of it was seen on a device.
  Much was not yet: a reply that is not as the document says may be the
  firmware's fault. Tell the user, do not work around it silently.

When the firmware lacks a command this program needs, say so: the user
works on both, and the command is better added there than worked around
here.

The virtual device, to try things without a scope, is of the firmware's
repository and not of this one: the firmware itself with a model of the
FPGA, the multimeter chip and the inputs. `cargo sim` starts it there, and
SCPI is on `127.0.0.1:5025`. What it answers is what the firmware answers,
but what comes from the hardware is a model: how fast captures come, the
noise, the multimeter's readings, which are always the same. Do not rely
on those. For the first 0.3 s after its start, as after that of a scope,
`TRIG:STAT?` is `STOP` and there is no capture. It serves one connection
at a time and the next one waits: do not connect to it only to see whether
it is there, `tcp::is_listening` tells. Another session may use the one at
port 5025: start your own with `--listen` and another port.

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

The tests need no device, but those of `Instrument`, of the worker and of
the settings need the virtual device of `hantek2xx2-fw`, and are skipped
without it, `ok` all the same. Build it in `../hantek2xx2-fw` and name it
with its whole path, so that they run:

    cargo build --profile sim --target host-tuple --no-default-features
    export HANTEK2XX2_SIM=<that repository>/target/<host>/sim/hantek2xx2-fw

The CI runs them on Linux and Windows, with the virtual device of the
commit that `FIRMWARE` in `.github/workflows/ci.yml` names: set it to a
newer one when this program needs what is new there. Each test starts a
virtual device of its own: `hantek2xx2_lib/tests/common/simulator.rs`.

What talks to the device can only be checked with one: say so when a
change was not tried on hardware.

The GUI can be looked at without a device and without a display, under
`xvfb-run`, with the virtual device, `--headless`, and `--connect` with its
address, and with `--renderer glow` where there is no GPU. With `--mcp` it is driven through its MCP
server, by `curl` as well: `--mcp-port` for another port than 2072, which a
program of the user may have. Set `XDG_CONFIG_HOME` and `XDG_STATE_HOME` to
a temporary folder for such a run, so that the user's own settings are not
written over. Take `WAYLAND_DISPLAY` out of the environment too
(`env -u WAYLAND_DISPLAY`): with it the window opens on the user's desktop
and not under `xvfb-run`, and the MCP server does not answer while it is
not drawn.

Of the pictures of `hantek2xx2_gui/README.md`, those of the multimeter and
of the generator are of the virtual device. The five of the PDM stream
(`time.png`, `graded.png`, `spectrum.png`, `spectrum-5us.png`,
`spectrum-10us.png`) are of a 2C72 with a stream of 4 Mbit/s on CH1, in a
window of 1280 by 830: CH1 at 2 V/div, x10, DC, `Limit` on, trigger on
CH1, rising, 1.2 V, `Auto`, the horizontal position at -4 div. `time.png`:
500 ns/div, `Retain` 5 s, `Time cursors` on a bit, 500 ns apart.
`graded.png`: the same with `Graded`. `spectrum.png`: `Spectrum`,
2 us/div, `Average` 16. `spectrum-5us.png`, `spectrum-10us.png`: the same
at 5 and 10 us/div.

## Working with the device

- **The USB port is not isolated from the inputs**, nor from those of the
  multimeter. Never ask the user to measure something that has another
  ground potential with the cable connected.
- Only one program can have the serial port. See that no `hantek2xx2_gui`,
  `tools/scpi.py` or terminal program of the user has it before using it.
- Leave the device as it was found: read the settings first and put them
  back after trying something. Do not send `*RST` for convenience.
- Do not send `CAL:ZERO` or `CAL:ZERO:CLE` unless the user asks: they
  change the saved calibration, and the first needs the probes
  disconnected.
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
- No planning or analysis documents in the repository beyond `PLAN.md`
  unless the user asks for one. What is known about the device belongs in
  the firmware's `docs/`.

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
