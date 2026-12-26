# hantek2xx2-gui

An oscilloscope program for the Hantek 2xx2 handheld oscilloscopes (2C42,
2C72, 2D42, 2D72) that run the open firmware
[hantek2xx2-fw](https://github.com/anarsoul/hantek2xx2-fw), on Linux, macOS
and Windows, built with [egui](https://github.com/emilk/egui).

The program is derived from
[hanteker](https://github.com/hkoosha/hanteker), which controls a scope
with Hantek's own firmware. This one needs the open firmware.

The oscilloscope of the ZOYI ZT703S and ZT706S with the OpenOSC firmware is
supported experimentally, see [ZOYI with OpenOSC](#zoyi-with-openosc).

    cargo run --release -p hantek2xx2_gui

![The scope: a PDM stream with the traces of past captures retained, measurements and cursors](screenshots/time.png)

## Command line

    hantek2xx2_gui --connect     connect to the first oscilloscope found on startup
    hantek2xx2_gui --connect TARGET
                               connect to a serial port (/dev/ttyACM0, COM3),
                               to the oscilloscope with a serial number
                               (serial:CN22040082065948-70), or to a network
                               address (127.0.0.1:5025)
    hantek2xx2_gui --run         connect and start capturing, also if the scope
                               is stopped; takes a TARGET too
    hantek2xx2_gui --log FILE    write the log to FILE
    hantek2xx2_gui --mcp         enable the MCP server for this run
    hantek2xx2_gui --no-mcp      disable the MCP server for this run
    hantek2xx2_gui --mcp-port PORT
                               run the MCP server on another port
    hantek2xx2_gui --renderer glow
                               render with OpenGL instead of wgpu
    hantek2xx2_gui --fallback-adapter
                               render without the GPU
    hantek2xx2_gui --version     print the version

The program version is also shown in the window title. For the MCP options
see [MCP server](#mcp-server); for `--log`, `--renderer` and
`--fallback-adapter` see [Logging and rendering
problems](#logging-and-rendering-problems).

## Getting started

`Connect` opens the oscilloscope and switches it to the oscilloscope
function. The controls then take over the device's current settings.

The arrow next to `Connect` opens a menu of what the program can connect
to:

- The oscilloscopes found over USB, each with its model, its serial number
  and its serial port: `2C72 CN22040082065948-70 /dev/ttyACM0`. The list is
  updated while the menu is open. Windows does not report the model, and
  firmware older than `bf38dc2` reports neither the model nor the serial
  number: the serial port is shown alone then.
- `Virtual device`, while it is running on this computer: see
  [Virtual device](#virtual-device).
- `Network`: an oscilloscope at a network address, entered as `host:port`. A serial port that another computer
  shares over TCP, with `ser2net` for example, works the same way.

`Connect` itself connects to the last choice made in the menu, also after
the program is restarted. An oscilloscope is remembered by its serial
number, so it is found again at another serial port; one that reports no
serial number is remembered by its serial port. If that oscilloscope is
not plugged in, `Connect` takes the first oscilloscope found, or the
virtual device if there is none. The tooltip
of `Connect` shows what it will connect to, and the tooltip of the device
name shows the serial port or the address of the connection.

`Scope`, `Multimeter` and `Generator` in the toolbar switch the device's
function.

**The USB port is not isolated from the inputs** of the oscilloscope and
of the multimeter. Do not measure a circuit that has another ground
potential than the computer while the USB cable is connected.

The device's own keys work while the program is connected, except while
it captures in the remote mode, see [Capturing](#capturing). The device
does not report a setting changed with its keys by itself: the program
asks for the settings when its window gets the focus or the pointer, and
shows them then.

When there is no device, after `Disconnect`, or when the device is
unplugged, the last capture stays on the screen with dimmed traces, to
show that it is no longer live.

### Virtual device

To try the program without hardware, use the virtual oscilloscope of the
firmware project, `hantek2xx2-sim`: the firmware itself, running on the
computer with simulated hardware. It is a separate program. [Download or
build it](https://github.com/anarsoul/hantek2xx2-fw#running-without-a-scope),
or start it from a copy of that repository:

    cargo sim

Its window shows the screen and the keys of the oscilloscope and sets the
signals at its inputs. While it is running, `Virtual device` is in the menu
next to `Connect`, and `Connect` uses it if no oscilloscope is plugged in.
To connect on startup, use `--connect 127.0.0.1:5025`.

The program finds the virtual device at its default address,
`127.0.0.1:5025`. If it was started with `--listen` and another address,
enter that address under `Network`. The virtual device serves one program
at a time.

### ZOYI with OpenOSC

The program works with the oscilloscope of the ZOYI ZT703S and ZT706S that
run the [OpenOSC](https://github.com/bve/OpenOSC) firmware, version 0.23.10
or later. This support is experimental: it was tested with an emulator of
the firmware, not with a device. Reports are welcome.

On the device, turn on `USB Remote` in `Settings`, `Files & USB`, then
connect as to any other oscilloscope. The rest of this document describes
the Hantek models. With OpenOSC these things differ:

- The screen is 10 divisions wide instead of 12.
- The controls offer the device's own settings: 20 mV/div to 10 V/div, also
  40 mV/div and 2.5 V/div, 10 ns/div to 20 s/div, and probes from x1 to
  x10000. There is no GND coupling, no bandwidth limit, no trigger on both
  edges, no `Max sample rate` and no `Interleaved sampling`. A preset that has a setting the device
  does not have gets the nearest one.
- `Roll mode` is available at 200 ms/div and slower with the trigger mode
  `Auto`.
- The device's keys work while the program captures. The program reads the
  settings once a second and follows them.
- A capture can have more samples than the program reads. The trace then
  shows the minimum and the maximum of each of about 2000 intervals, and
  `min/max` stands next to the sample rate above the screen. Peaks are not
  lost, but times are only as accurate as an interval is long, and the
  spectrum ends at a lower frequency. The CSV file and the histogram have
  these values as well.
- If the signal is too fast to follow at the time base, `Min/max only`
  stands there instead: only Vpp, Min and Max are measured, and there is no
  spectrum. Choose a faster time base.
- The multimeter shows five digits, as the device does, and also has
  `AC mV`. `Temperature` can only be selected on the device, where the
  thermocouple type is set; the program then shows the reading in °C.
  `Hold` is the multimeter's own hold.
- When the program changes the function of the device, it turns on the
  device's parallel measurement mode, so that the USB connection stays.
- The generator is not supported yet.

## Capturing

`Run` and `Stop` start and stop the scope, as its `Run/Stop` key does.
While the scope is running, the program captures continuously.

In the other functions, `Run` and `Stop` also do what the device's
`Run/Stop` key does there. With the multimeter, `Stop` holds the reading
and `Run` releases it, see [Multimeter](#multimeter). With the generator,
`Run` turns the output on and `Stop` turns it off, see
[Generator](#generator).

When `Scope` is selected again, the program follows the scope as it does
after `Connect`: it captures if the scope is running, and shows `STOP` if
the scope was stopped. A single capture that has not arrived when another
function is selected is cancelled.

The program follows the scope from `Connect` on. It starts capturing by
itself if the scope is running, unless the trigger mode is `Single`. If
the scope is stopped, the program shows `STOP` and waits: press `Run` or
the scope's `Run/Stop` key to start it.

While the scope is running, the device is in its remote mode: its keys
are locked, except the power key, and its screen shows `Remote control is
active.` in place of the traces. The device then sends captures faster,
up to about 60 per second. `Stop` ends the remote mode: the device's keys
work again, and its screen shows the capture that the scope holds. An
error that stops the capture ends the remote mode too, but leaves the
scope running.

To use the device's keys and screen while the program captures, turn off
`Remote mode` in `Settings`. The device then sends about 20 captures per
second with one channel enabled and 17 with both, and its own screen is
updated less often. The program reads the settings from the device once
per second and follows what is changed with the device's keys. If the
scope is stopped with its `Run/Stop` key, the program shows `STOP` within
a second. The change of `Remote mode` takes effect at once, also while
running, and the program keeps the setting. OpenOSC has no remote mode.

If the device shows its own spectrum, `FFT` after its `Time` key, the
program sets it to Y-T when it connects and when it starts capturing. The
program computes its own spectrum, see [Spectrum](#spectrum), and the
device sends fewer captures while it computes one.

`Single` takes one capture and stops the scope. `Run` does the same when
the trigger mode is `Single`. While running, `Single` stops the scope
after the next capture. While a single capture is pending, `Stop` cancels
it and stops the scope.

The remote mode ends when the program exits, also when it is ended by a
signal, by Ctrl-C or by closing its terminal: the device leaves it when
the serial port is closed. If the device still shows `Remote control is
active.` with no program connected, press any key on it.

### Slow time bases

At 100 ms/div and slower a capture takes seconds. The trace is drawn
from the left while the device captures it, four times per second.
Measurements, `Retain` and `Histogram` use a slow capture only when it is
complete.

`Roll mode`, under `Horizontal`, shows the signal continuously, moving
from right to left, without waiting for a trigger: the newest sample is at
the right edge of the screen. It is available at 100 ms/div and slower. A
faster time base turns it off.

### Auto

`Auto` lets the device find the V/div, the position, the time base and the
trigger for the signals at its inputs, like the `Auto` key on the device.
The device takes up to 4 seconds for this and does not respond in the
meantime. A channel without a signal keeps its settings, and if no
enabled channel has a signal, nothing changes. `Auto` is available only
while capturing is stopped.

## Multimeter

![The multimeter of the virtual device: a reading with minimum, maximum and average](screenshots/multimeter.png)

With the device in the `Multimeter` function, the row at the top chooses
what it measures: `AC A`, `DC A`, `AC mA`, `DC mA`, `DC mV`, `DC V`,
`AC V`, `Capacitance`, `Resistance`, `Continuity` or `Diode`. The program
reads the multimeter as long as this function is selected. The reading is shown as the device's screen shows it, four
digits with the unit (five with OpenOSC), with its minimum, maximum and average below. The
device keeps these statistics: it counts each reading within the range once,
and starts them when a measurement is chosen. `Reset` restarts them.

`Hold` holds the reading, as the device's `Run/Stop` key does, and so do
`Stop` and `Run` in the toolbar. Readings that arrive while it is held are
not counted. The device releases the hold when another function is
selected. `Relative` takes the present
reading as the reference, shows the difference from it and restarts the
statistics; press it again to show the readings themselves. Choosing
another measurement ends both.

The device's keys and screen are not locked while the multimeter is read.
A measurement chosen with the device's keys is taken over here.

## Keyboard shortcuts

These work whenever no text is being typed. On macOS, `Ctrl` is `Cmd`.

| Key | Action |
| --- | --- |
| `Space` | Run / Stop; with the multimeter, hold the reading; with the generator, output on or off |
| `S` | Single |
| `A` | Auto |
| `←` `→` | Slower / faster time base |
| `↑` `↓` | Smaller / larger V/div of the trigger source channel |
| `1` `2` | Toggle channel 1 or 2 |
| `T` | Trigger level to 50 % of the signal |
| `M` | Show or hide the measurements |
| `H` | Toggle the histogram; with the multimeter, hold the reading |
| `R` | With the multimeter, relative mode on or off |
| `Ctrl+S` | Save as CSV |
| `Ctrl+P` | Save as PNG |
| `?` `F1` | Show keyboard and mouse help |

## The screen

### Markers and trigger level

The markers on the screen edges can be dragged: channel positions on the
left, the trigger level on the right, the trigger point at the top.
Double-clicking a marker centres it. Hovering over or dragging a marker
shows its value: a channel's position in divisions and in volts, or the
trigger level in volts of its source channel.

`Source` under `Trigger` offers only a channel that is on. While the
source channel is off, the scope triggers on the other channel and
`Source` shows that one; when the channel is turned on again, the trigger
goes back to it.

`Level` under `Trigger` is in volts of the trigger source channel, and
accepts typed values such as `1.5` or `500 mV`. Its range is the screen
at that channel's scale and position. When the source channel is moved or
its scale changes, the level keeps its voltage and its marker moves with
the trace, up to the edge of the screen, where it stops. `50 %`, or the
`T` key, sets it halfway between the minimum and maximum of that channel
on the screen.

Where a trace goes beyond the top or bottom of the screen, an arrow in its
colour marks that edge. The trace is cut at the edge; its samples extend
one more division beyond it.

### Mouse

The mouse wheel over the screen changes the time base, up for faster, like
`←` and `→`. Over a channel marker it changes that channel's V/div, up for
a smaller V/div and a larger trace. With `Shift`, it changes the V/div of
the trigger source channel anywhere on the screen, like `↑` and `↓`. A
two-finger scroll on a touchpad does the same.

### Pointer readout

The status bar shows what is under the pointer: the time relative to the
trigger point and the voltage of each trace there. In `XY` it shows the
voltages of both channels; in `Spectrum`, the frequency and the level.

### Samples and interpolation

A capture has 3072 samples for each channel. At 1 µs/div and slower,
1200 of them are on the screen, 100 per division, and the rest lie beyond
its edges. At 500 ns/div and faster the device takes one sample every 5 ns
(200 MSa/s). The faster the time base, the fewer samples on the screen,
down to twelve at 5 ns/div. With `Max sample rate` at 250 MSa/s, see
[Settings](#settings), it takes one every 4 ns at 200 ns/div and faster.
At 142.9 MSa/s it takes one every 7 ns at 500 ns/div and faster, and
71.4 MSa/s at 1 µs/div; at 76.9 MSa/s one every 13 ns, and 38.5 MSa/s at
1 µs/div and 2 µs/div.
With both channels enabled, each channel has half the rate at 500 ns/div
and faster. Each sample is marked with a dot when they are far enough
apart.

With `Smooth` on, the curve between the samples is drawn with sin(x)/x
interpolation, which reconstructs the signal exactly if it had no content
at half the sample rate and above. With `Smooth` off, the samples are joined by straight
lines. The measurements are taken from the samples either way, except
`Rise` and `Fall`, which use the curve.

### Persistence (Retain)

`Retain` keeps the traces of previous captures on the screen, under the
latest one: for `1 s`, `5 s`, or with `∞` until `Clear` is pressed. They
fade with age, and are brighter where they overlap often than where a trace
passed once. This shows an eye diagram, how much an edge moves from one
capture to the next, and events that occur once in many captures.

The retained traces belong to one set of settings: changing a scale, a
position, the time base or the trigger starts over, as do `Smooth` and
`Math`. While the scope is stopped they stay as they are. `Retain` is for
the `Time` view; the measurements and the `CSV` export use the latest
capture only.

With `Graded`, the retained traces are coloured by how often they pass
through each point of the screen instead of in their channel colours:
violet where one trace passed, through blue, green and yellow, to red
where most do. The latest capture is one of them and is not drawn
separately. Brightness alone cannot tell rare events from ones that are
merely not the most frequent; the colours can, and show how the signal is
distributed. In a bitstream, the usual pulse widths stand out from rare
long ones, and a jittering edge shows where it mostly is.

The colour scale is logarithmic, each colour step standing for a fixed
factor more traces, so a single event remains visible next to what happens
every time. The legend in the screen header shows how many traces the red
end stands for: at least 16, so that a few captures do not count as
frequent. Fading traces count for less as they fade.

![The PDM stream of the first picture with Graded: the levels and the edges that are always there warm, the rare ones violet](screenshots/graded.png)

### Histogram

`Histogram` shows how often each trace is at each level, as bars in a
strip to the right of the screen, aligned with the screen's levels. It
shows which levels a signal has, how much each spreads with noise, and
between which levels the trigger should be. It accumulates over captures
until `Clear` is pressed or the settings change, using the samples on the
screen or, with `Time cursors` on, the samples between the cursors. A row
below the screen shows the number of captures and each trace's mean and
standard deviation, in volts.

With `Log`, the bars are scaled logarithmically over five decades, so a
level seen once in a thousand samples shows up next to the common ones.
The samples have 25 levels per division, and each level has its own bar.
Like `Retain`, the histogram is for the `Time` view: the `H` key switches
to it.

## Sample rate and aliasing

The device has no anti-aliasing filter, and at slow time bases it keeps
only one of every so many samples and drops the rest. Signal content above
the Nyquist frequency, half the sample rate, still ends up in the capture,
as a false lower frequency. A bitstream much faster than the sample rate
appears as a band from its low level to its high one, and its spectrum is
flat and looks like a real signal.

The screen header shows the sample rate. Wherever the Nyquist frequency is
below the input bandwidth (70 MHz, 40 MHz on a 2x42, or 20 MHz with the
`Bandwidth` `Limit` on), a signal can alias: at 70 MHz from 1 µs/div and
slower, or at any time base with both channels enabled, and with the limit
from 5 µs/div. That alone is not worth a warning.
Instead, the header shows `Aliasing likely` in place of the rate when
consecutive samples of the capture are barely correlated, which a signal
at or above the Nyquist frequency causes. Hover over either for the
numbers. A faster time base helps, or a low-pass filter before the probe.

Where an aliased frequency appears can be worked out. Sampled at a rate
Fs, a frequency shows up at its distance to the nearest multiple of Fs:
just above Fs/2 it comes back down from the right edge of the spectrum,
mirrored, and from Fs on it rises from the left edge again.

### Example: a PDM bitstream

The PDM stream in the pictures runs at 4 Mbit/s. It is not a square wave:
its bits can form any pattern, and the fastest they can toggle, 1010, is
2 MHz. That is where the noise of such a stream is shaped to, far above the
signal it carries. Each bit lasts its full 250 ns, and such bits have no
energy at multiples of the 4 MHz clock: the noise repeats between each pair
of multiples, around 6, 10, 14 MHz and up, weaker each time, with a null at
every multiple.

At 2 µs/div, the spectrum picture further down, the device samples at
50 MSa/s. The Nyquist frequency, 25 MHz, is above the 20 MHz bandwidth
limit, which is on: nothing can alias, and everything is where it belongs.
The noise is strongest below 2 MHz and rises again around 6, 10, 14, 18 and
22 MHz, with nulls between them at 4, 8, 12, 16 and 20 MHz. The stream also
has narrow lines: one at 2 MHz, the marked peak, where the pattern 1010
repeats often, with its images at 6 MHz and up, and one in each null, the
small amount of clock in the stream.

At 5 µs/div the device samples at 20 MSa/s, and the spectrum ends at
10 MHz. The content between 10 and 20 MHz is folded over the range below
10 MHz: the noise around 18 and 22 MHz lands around 2 MHz, the noise around
14 MHz lands around 6 MHz, and the nulls at 12 and 16 MHz land on those at
8 and 4 MHz, which stay nulls. The picture looks like the stream's true
spectrum, which is why no warning is shown. The clock lines in the two
nulls stand out more than at 2 µs/div, because each spectrum bin is narrower
and holds less noise.

![The spectrum at 5 µs per division: aliased, but without a warning](screenshots/spectrum-5us.png)

At 10 µs/div the device samples at 10 MSa/s, and the spectrum ends at
5 MHz. The noise around 6 and 14 MHz is 4 MHz away from 10 and 20 MHz, so
it lands on the null at 4 MHz, which disappears. The noise around 18 and
22 MHz lands around 2 MHz again, and the clock lines at 8 and 12 MHz, both
2 MHz from 10 MHz, land on the stream's own line at 2 MHz, the marked peak.
The lines at 6 and 14 MHz land on the clock line at 4 MHz, which is
higher than at 5 µs/div for that reason. All the noise from 5 to 20 MHz is folded onto the 5 MHz
shown, mirrored, straight and mirrored again: the display is the sum of
four bands, and which part belongs to the first band cannot be told.

![The spectrum at 10 µs per division: Aliasing likely](screenshots/spectrum-10us.png)

## Measurements

Below the screen is a table of measurements of the captured samples, with
a row for each trace and a column for each measurement: voltages, and
frequency, period and duty cycle when the screen holds at least one full
period. When the window is too narrow for all the columns, the table wraps
onto further rows. `Measure`, in the row below the table, chooses which
measurements are shown. The checkbox before it, or the `M` key, hides the
table and gives its space to the screen.

- `Freq`, `Period`: a period runs from one rising crossing of the midpoint
  between the signal's minimum and maximum to the next. The value shown is
  the average of the periods on the screen, and the frequency is derived
  from it.
- `RMS`: the RMS of the whole signal, the value that heats a resistor as
  much as the signal does. `AC RMS`: the RMS with the mean removed, as a
  multimeter in AC mode reads it. Both are computed over the whole periods
  on the screen, if there are any.
- `+Width`, `-Width`: how long the signal stays above and below the
  midpoint between its minimum and maximum in one period.
- `Rise`, `Fall`: the 10–90 % transition time between the base and top
  levels (the levels the signal is at most often), and back. The value is
  the average over the edges on the screen, measured on the `Smooth` curve
  where it is drawn. An edge shorter than two samples is shown as less
  than two sample periods: 8 ns at the fastest time bases. An edge that
  the device shows as 5 ns is limited by the scope itself: that is the
  rise time of a 70 MHz bandwidth.

The values update three times a second, so that they can be read: each is
the average of the captures shown since the last update. A settings change
shows new values at once. After a change of the time base, a V/div or a
probe, there are no values until a capture taken with the new setting
arrives, and the capture shown cannot be saved until then.

A channel's voltages turn red when its signal goes beyond what the device
captures at its scale and position: the values are then wrong, and `Vpp`
is shown as greater than the clipped value. The same applies to the math
trace, which is computed from both channels.

## Cursors

`Time cursors` and `Level cursors` each add two draggable cursors: vertical
and horizontal. Times are relative to the trigger point; levels are in
volts, in each channel's scale.

## Views

`Time`, `XY` and `Spectrum` in the toolbar choose how the screen shows a
capture:

- `Time`: voltage over time.
- `XY`: channel 2 over channel 1.
- `Spectrum`: the frequency spectrum of one trace, see below.

## Spectrum

The spectrum shows the levels of the frequencies in a capture of the trace
chosen with `Source`, up to the Nyquist frequency (half the sample rate), in
dBV (dB relative to 1 V RMS; plain dB for the math product). It is
computed from all 3072 samples of the capture, those beyond the edges of
the screen included. The highest peak is marked
and shown in the corner of the graph, updated three times a second as an
average, like the measurements.

`Average` shows the mean of the spectra of the last 4, 16 or 64 captures
instead of the latest one. Noise averages out, and so do harmonics that
appear in one capture and not the next, such as those a square wave gets
when its edges fall between two samples. The average restarts when the
spectrum's source changes.

`Window` is the weighting applied to the samples before the FFT. A
frequency that does not fit the capture a whole number of times leaks into
the whole spectrum.

- `Hann`: keeps the leakage close to the frequency; the right choice for
  most signals. A sine between two bins reads up to 1.4 dB low.
- `Rectangular`: no window, with the narrowest peak and the most leakage.
  For signals that fit the capture exactly, or lie entirely within it, such
  as a burst.

There are no other windows: what they improve is below what a capture of
eight bits and 3072 samples can show.

The vertical scale is 5, 10 or 20 dB/div. A finer scale would show nothing more,
since a capture has eight bits: from its largest sine down to one step is
48 dB. `Top` is the level at the top of the graph. With `Auto`, the largest
sine that fits the screen is just below it. Otherwise it is the level typed
in or dragged: drag the level scale on the left of the graph up and down,
and double-click it to return to `Auto`.

### Markers and level cursors

In the spectrum view, `Time cursors` becomes `Markers`, and `Level
cursors` read in dBV. The two markers sit on the highest peak and on twice
its frequency, where its second harmonic is, and follow them while `To peak`
is pressed. Releasing `To peak` leaves the markers where they are;
dragging a marker also releases it, and pressing `To peak` again moves
them back. Each marker reads the frequency and level of the highest point
within a few pixels, so it snaps to a nearby peak. The row also shows the
difference between the markers in Hz and dB, and the level cursors row
the difference between them in dB. All of these update three times a second, like the peak.

![The spectrum of the PDM stream at 2 µs per division, Average at 16 captures, its peak marked and told](screenshots/spectrum.png)

## Math

`Math`, after the channels in the control panel, adds a trace computed
from both channels: `CH1 + CH2`, `CH1 − CH2`, `CH2 − CH1` or `CH1 × CH2`,
in volts (V² for the product). It is drawn around the centre of the screen,
at the larger of the two channels' V/div, or at the product of the two for
`CH1 × CH2`. It needs both channels enabled.

## Export

The `Export` menu at the right of the toolbar saves the capture.
`CSV…` saves the samples on the screen: the time relative to the trigger
point in seconds, then the voltage of each channel, then the math trace if
it is on. The times are those of the samples of channel 1 if it is
enabled: the device samples channel 2 a little earlier, and its voltage at
these times is interpolated. `Math` and `XY` do the same. `PNG…` saves a
picture of the screen as it is when the item is chosen.

## Settings

`⚙` at the right of the toolbar opens the `Settings` window. `Device`
shows the connected model and the version of its firmware.
`Max sample rate` sets the highest sample rate of the device, with one
channel enabled. Choose the one for the grade of its ADC, an AD9288:
`200 MSa/s` for the AD9288-100, the default of the firmware, `142.9 MSa/s`
for the -80 and `76.9 MSa/s` for the -40. `250 MSa/s (over spec)` is above
the rated speed of every grade: the ADC skips some codes then, and flat
parts of a signal show spikes of 2 or 3 LSB. A lower rate leaves fewer
samples at the fast time bases: at 200 ns/div and faster with 200 MSa/s,
at 1 µs/div and faster with 142.9 MSa/s, at 2 µs/div and faster with
76.9 MSa/s. With both channels enabled, each channel has half the rate. The
device keeps this setting when it is turned off, and a preset does not
change it.
`Interleaved sampling` samples a channel that is enabled alone with both
halves of the ADC in turn below 1 µs/div, at twice the sample rate: on by
default. The gains of the two halves differ by 1 to 8 %, which puts an
image of the signal into the spectrum at half the sample rate less the
signal's frequency, 36 to 45 dB below it. Turn it off for a spectrum
without the image, at half the sample rate. The device keeps this setting
too, and a preset does not change it.
`Calibration record`, `Save as…`, saves the calibration record that the
device read from the user flash memory (UFM) of its FPGA at power-on to a
file, `ufm.bin`: 768 bytes with the factory calibration and the serial
number. Keep the file as a backup: the UFM may hold the only copy.
`tools/scpi.py --factory-load` of the firmware takes such a file.
`Remote mode` chooses whether the device is in its remote mode while the
program captures, see [Capturing](#capturing). It is on by default, and the
program keeps the setting; a preset does not change it.
`Control` turns the MCP server on or off, see [MCP server](#mcp-server).
`Program` shows the program version; `Copy info` copies it with the
operating system and the device, for a bug report. Esc closes the window.

The models without a generator, the 2C42 and 2C72, output a square wave
instead, 1 kHz at power-on. For them, `Settings` has a `Test signal` with
its frequency and `Duty`, and the `Generator` tab is
disabled.

## Generator

The `Generator` tab is for the models that have a signal generator (AWG),
the 2D42 and 2D72. Its controls take over the generator's current settings,
and changes are sent to the device as they are made, within the limits the
device's own keys allow. The amplitude is the peak-to-peak voltage, as on
the device's screen: 2 Vpp means a signal from -1 V to 1 V. The picture shows the waveform the settings
produce, computed the way the device computes it: it is not a measurement.
`Output` shows whether the device's output is on, and turns it `On` or
`Off`. `Run` and `Stop` in the toolbar do the same, as the device's
`Run/Stop` key does. The output keeps its state when another function is
selected, so the scope can measure the generator's signal.

The waveforms are `Square`, `Ramp`, `Sine` and `Trapezoid`, up to 10 MHz,
1 MHz, 25 MHz and 5 MHz, and the arbitrary waveforms `Arbitrary` and
`Arb 1` to `Arb 4`, up to 25 MHz. The output stays within ±2.5 V: half the
amplitude and the offset together cannot exceed it. The output keeps its
state when the device is switched to another function, so the scope can
measure the generator's signal.

### Arbitrary waveforms

An arbitrary waveform is a table of one period: 2 to 1024 codes from 0,
the offset less half the amplitude, to 4095, the offset plus half the
amplitude. The device plays 512 samples a period, each code for
512 / points samples, and the frequency is that of the whole table.

`Arbitrary` plays the loaded table, which `Loaded` shows the points of.
`Open…` loads one from a file: CSV or text, with the codes separated by
commas, semicolons, spaces or line breaks, and comments in lines that
begin with `#`. `Save as…` saves the loaded table to such a file, one code
a line. The device loses the loaded table when it is turned off.

`Arb 1` to `Arb 4` play the table saved in their slot of the device's
flash, which it keeps when it is turned off, or a built-in shape if the
slot holds none: steps up, steps down, a decaying sine and pulses. For each
slot, `Save` saves the loaded table in it, `Recall` loads its table into
`Arbitrary`, in place of the loaded one, and `Clear` erases its table.

The picture shows the table that plays, or the built-in shape, as the
device reports it.

The slots need firmware from `278d62e` on.

The `Generator` tab has been tested with the virtual device only, not with
a 2D42 or 2D72. If you have one of these models, please report whether it
works.

![The Generator tab with the virtual device: a trapezoid of 25 kHz](screenshots/generator.png)

## Saved settings and presets

The window size, the cursors, `Retain` with `Graded`,
`Histogram` with `Log`, the measurements chosen in `Measure` and whether
they are shown, the spectrum's `Window`, dB/div, `Top`, markers and level
cursors, the folder of the last saved file, the last choice in the menu
next to `Connect` with the network address, and whether the MCP server is
on are remembered for the next start. They are stored in
`hantek2xx2-gui/gui.conf` in the system configuration folder (`~/.config` on
Linux).

`Presets`, at the right of the toolbar, saves the current settings under a
name and restores them. A preset contains the scope settings, which are
the device's, and the display options: the view, the math trace, `Smooth`,
the cursors, `Retain`, the measurements, the histogram, and the spectrum's
`Window`, dB/div, `Top`, markers and level cursors. It does not include
the trace chosen with `Source` or `Average`. `Save as…` asks for a name and
replaces an existing preset of that name. `Delete` removes a preset, also
without a device.

Each preset is a file `NAME.conf` in `hantek2xx2-gui/presets`, next to
`gui.conf`, with one `name=value` line per setting. It can be copied,
shared and edited by hand, and a preset with only some of the lines sets
only those settings. Since the scope settings belong to the device,
presets can be loaded and saved only while the device is connected and in
the oscilloscope function.

## MCP server

With `MCP server` in `Settings` turned on, or with `--mcp`, other programs
on this computer can do everything that can be done in the window: most
of all an AI agent such as Claude Code. The server is off by default. It
listens on 127.0.0.1 only, at `http://127.0.0.1:2072/mcp` or on the port
given with `--mcp-port`, has no password, and rejects requests sent by web
pages in a browser. Click the address shown under `MCP server` to copy
it. For Claude Code:

    claude mcp add --transport http hantek2xx2-gui http://127.0.0.1:2072/mcp

What a tool does shows up in the window as if it had been done there. A
call is answered when the window is redrawn, so a hidden or minimized
window answers nothing.

| Tool | Description |
| --- | --- |
| `get_state` | The device, its function, whether it is capturing, the settings by name once the device has reported them, the last error; without a device, the serial ports of the oscilloscopes found and the address of the virtual device if it is running |
| `connect`, `disconnect` | Connect to the first oscilloscope found, with `serial_number` or `port` to a certain one, or with `address` to a network address or the virtual device; disconnect |
| `set` | The function, scope settings by their preset names, the multimeter mode, the multimeter's hold and relative mode, the generator or the test signal |
| `acquire` | `run`, `stop`, `single`, or `auto` like the device's Auto key |
| `wait_for_capture` | Returns once a capture taken with the current settings has arrived |
| `get_measurements` | Vpp, mean, RMS, frequency and the other measurements of the capture shown |
| `get_samples` | The samples as CSV, decimated |
| `get_spectrum` | The highest peaks of a channel's spectrum |
| `preset` | List, load, save and delete presets |
| `arbitrary` | Read or load the table of the arbitrary waveform, and save, recall or clear the slots of the device |
| `screenshot` | A picture of the window or of the screen |

Settings have the names and values they have in a preset file: `ch1_scale`
is `mv200`, `time_scale` is `us100`, and positions and the trigger level
are in divisions from the centre. The generator can be set once the
function is `generator`, which must be set in a separate call: that call
returns when the device has reported its generator settings. The test
signal of the models without a generator can be set in any function.

## Troubleshooting

### Error log

A fatal error, such as a window that cannot be created or a fault in the
program itself, is written to `error.log` in:

- Linux: `~/.local/state/hantek2xx2-gui`
- macOS: `~/Library/Logs/hantek2xx2-gui`
- Windows: `%LOCALAPPDATA%\hantek2xx2-gui`, also shown in a message box, since
  there is no console to print it to

Please attach it to bug reports.

### Logging and rendering problems

Warnings go to standard error, and more with `RUST_LOG` set, for example
`RUST_LOG=debug`. `--log FILE` writes the log to FILE instead,
overwritten on each start: useful on Windows, where the program has no
console. The file gets more than warnings, as with `RUST_LOG=info`,
including the GPU adapter that renders the window: its name, backend, type
and driver.

`--fallback-adapter` renders without the GPU, with a software adapter:
llvmpipe on Linux, WARP on Windows. The program switches to it by itself
when the GPU fails while the window is created.

On Windows the program renders with Direct3D 12 when the GPU supports it,
then with OpenGL, and with Vulkan last. A discrete GPU is preferred to an
integrated one. To force one backend, set the environment variable
`WGPU_BACKEND` to `dx12`, `gl` or `vulkan`. The Windows installer adds a
Start menu shortcut for each of the two options: `hantek2xx2-gui (OpenGL
renderer)` starts the program with `--renderer glow`, `hantek2xx2-gui (software
renderer)` with `--fallback-adapter`.

The default renderer, wgpu, needs Vulkan, Metal, Direct3D 12, OpenGL 3.3
or OpenGL ES 3.0. On a GPU limited to OpenGL ES 2.0 or OpenGL 2.1, such as
a Mali-400 with the lima driver, start the program with `--renderer glow`.
The log then records the OpenGL renderer, version and vendor.
`--fallback-adapter` belongs to wgpu and cannot be combined with
`--renderer glow`; to render without the GPU there, set
`LIBGL_ALWAYS_SOFTWARE=1` (Mesa).

## Icon

The window shows the program icon on Windows, on macOS and under X11. On
Wayland a window has no icon of its own: it uses the icon of the program's
desktop entry. To install the desktop entry and the icon, which also adds
the program to the menu, with `hantek2xx2_gui` in the `PATH`:

    install -Dm644 hantek2xx2_gui/assets/hantek2xx2-gui.desktop ~/.local/share/applications/hantek2xx2-gui.desktop
    install -Dm644 hantek2xx2_gui/assets/icon.svg ~/.local/share/icons/hicolor/scalable/apps/hantek2xx2-gui.svg

`assets/icon.svg` is the source drawing; `icon.png`, `icon.ico` and
`icon.icns` are generated from it.
