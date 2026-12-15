# hantek2xx2_lib

The device as `hantek2xx2_gui` sees it: the Hantek 2xx2 handheld
oscilloscopes (2C42, 2C72, 2D42, 2D72) with the open firmware
[hantek2xx2-fw](https://github.com/anarsoul/hantek2xx2-fw).

**Work in progress.** `Hantek2xx2::open` fails: the SCPI connection to the
firmware is not written yet. `Hantek2xx2::open_virtual` gives a simulated
2D72, which is what the GUI and the tests use for now:

```rust
use std::time::Duration;

use hantek2xx2_lib::models::hantek2xx2::Hantek2xx2;

let mut hantek = Hantek2xx2::open_virtual(Duration::from_millis(1000));
println!("{:?}", hantek.read_scope_settings()?);
let samples = hantek.capture(&[1], 1200)?;
hantek.close()?;
```

`instrument::Instrument` is the device, in volts, seconds and hertz:

```rust
use hantek2xx2_lib::instrument::{Instrument, Sweep};

// The first device that is found by its USB IDs. `Some("/dev/ttyACM0")`
// or `Some("COM3")` names the serial port instead.
let mut scope = Instrument::open(None)?;
println!("{} {}", scope.identity().model, scope.identity().firmware);

let before = scope.scope_settings()?;
scope.set_scale(1, 0.5)?;
scope.set_time_scale(1e-3)?;
scope.set_trigger_level(1.0)?;
scope.set_sweep(Sweep::Auto)?;

// One capture, all channels that are on. Every call gives a new one.
let frame = scope.frame()?;
for channel in &frame.channels {
    let first = channel.preamble.volts(channel.points[0]);
    println!("CH{}: {} points, the first at {first} V", channel.channel, channel.points.len());
}
```

`Instrument::open_virtual()` gives a simulated device made in the program,
and `Instrument::connect("127.0.0.1:5025")` one that runs as
`hantek2xx2_sim` of this repository. The example `scope` reports on a
device:

    cargo run -p hantek2xx2_lib --example scope

Underneath is the module `scpi`: `Scpi`, a client for the firmware's SCPI
commands over anything that is `Read + Write`, and `VirtualScpi`, the
simulated device, which answers them as the firmware does.

On Linux the user needs access to the serial port: membership of the
group `uucp` or `dialout`, depending on the distribution.

The library is derived from `hanteker_lib` of
[hanteker](https://github.com/hkoosha/hanteker).

## Disclaimer

I take no responsibility if this program breaks your oscilloscope. Use it
at your own risk.
