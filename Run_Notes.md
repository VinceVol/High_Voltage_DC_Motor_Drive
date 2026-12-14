# Run Notes
Thinking it'll be worthwhile to be able to look back (more than just git logs) on what went wrong and what I did to fix things.
Of course I've already done a bunch of minute changes to the 1st board design with jumper wires and what not but better to start
now than never (12/14/21).

## 12-06 -> 12-12
### Mechanicals
**Magnet Trouble & Dyno**
Had been working on getting the dyno set up with a actual treadmill motor and a magnetic brake to test varying load.

<div align="center">
  <img src="images/Dyno.jpg" alt="Dyno" height="500">
</div>

<p align="center">
  <b>Figure 12.06.26.1:</b> <i>Treadmill Motor Dyno</i>
</p>

Whole setup worked well except the first time around machining the pulley to put the 8 magnets I glued one in backwards. I re-machined a pulley this week and fought another
reversed magnet. Fought this reversed magnet (even without glue) as I changed to a 1/4" OD magnet whereas I was using a 6mm prior so it was basically no
longer a loose fit with the 1/4" endmill I used to make the magnet holes.

<div align="center">
  <img src="images/Dyno_Magnets.jpg" alt="Dyno Magnets" height="500">
</div>

<p align="center">
  <b>Figure 12.06.26.2:</b> <i>Hall Magnets - hole drilled to pop out reversed magnet</i>
</p>

### Electrical
**Blown Discharge Fet**
Basically I ignored my own design with a 3K3 cap discharge resistor and instead put a 4K external beef stick
resistor. This equates to ~40Amps through the DN2450N8-G which is rated for 230mA.

<div align="center">
  <img src="images/blown_discharge_fet.jpg" alt="blown discharge fet" height="500">
</div>

<p align="center">
  <b>Figure 12.06.26.3:</b> <i>Discharge Fet Blown Off Board</i>
</p>

I replaced this with the SQP20AJB-3K3 and the discharge is now working as intended: *When you unplug the controller
within ~60 seconds the caps discharge*.

**Blown Gate Drive + Switching Components**
So this is the biggist failure I've had so far, here is my recollection of events before I dive into findings.

- All testing prior had been at ~12v limited to 2A current draw. Everything did work as intended
with this low voltage setup.
- The big 820uF caps were soldered in and the discharge circuit was proved out
- The dyno was wired up and connected to the board whilst using mains to feed the board
- Initially the controller was working as intended -- although I never tried to drive the motor fast and it basically
sat in a stalled state.
- **There was a big spark and the S of Q1 and the 3 legs connecting to the fet rolled off**

Here were the after effects alongside an image of all the cooked components. 

<div align="center">
  <img src="images/12_12_Fried_Fets_and_Drive.png" alt="the big fry" width="800">
</div>

<p align="center">
  <b>Figure 12.06.26.4:</b> <i>The BIG Fry</i>
</p>

- Q1 & Q2 G->S shorted
- Gate Drive U1 fried & VDDB shorted to VSSB
- R20 fried

