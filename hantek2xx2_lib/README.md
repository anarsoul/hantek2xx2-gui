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

The library is derived from `hanteker_lib` of
[hanteker](https://github.com/hkoosha/hanteker).

## Disclaimer

I take no responsibility if this program breaks your oscilloscope. Use it
at your own risk.
