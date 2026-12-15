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

The module `scpi` is what the library will be built on: `Scpi`, a client
for the firmware's SCPI commands over anything that is `Read + Write`, and
`VirtualScpi`, a simulated device that answers them as the firmware does:

```rust
use std::time::Duration;

use hantek2xx2_lib::scpi::{Scpi, VirtualScpi};

let mut scpi = Scpi::new(VirtualScpi::new(), Duration::from_secs(2));
println!("{}", scpi.query("*IDN?")?);
scpi.command("CHAN1:SCAL 0.5;TIM:SCAL 1 ms")?;
// One capture, all channels that are on. Every call gives a new one.
let frame = scpi.query_frame_within(Duration::from_secs(3))?;
for channel in &frame.channels {
    let first = channel.preamble.volts(channel.points[0]);
    println!("CH{}: {} points, the first at {first} V", channel.channel, channel.points.len());
}
```

`hantek2xx2_sim` in this repository is the simulated device as a program:
it accepts the same commands on a TCP port.

The library is derived from `hanteker_lib` of
[hanteker](https://github.com/hkoosha/hanteker).

## Disclaimer

I take no responsibility if this program breaks your oscilloscope. Use it
at your own risk.
