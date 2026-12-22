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

- Q1, Q2 & Q5 G->S shorted
- Gate Drive U1/U2 & U5 fried & VDDB shorted to VSSB
- R20 fried
- CR1 Zener Shorted 
- LS PS fried
- Q4 cooked open

## 12-19 -> 12-21
**Firmware**
Going into this weekend there were lots of issues, one of the biggest being the lack of dead time on the software side and relying purely on
hardware. We believe the current 450ns dead time was the reason the board blew up at 170VDC. I learned that the needed dead time changes with
switching voltage. Below we see the clean 450ns HW dead time set by the 45K resistor.

<div align="center">
  <img src="images/hw_dead_time.jpg" alt="hwdt" width="800">
</div>
<p align="center">
  <b>Figure 12.19.26.1:</b> <i>Hardware dead time = 450ns</i>
</p>

We were able to add software dead time by using the counter compare register values alongside phase correct mode.

<div align="center">
  <img src="images/phase correct mode.png" alt="hwdt" width="800">
</div>
<p align="center">
  <b>Figure 12.19.26.2:</b> <i>Phase correct mode rp2350</i>
</p>

The biggest thing here is the phase correct allows the pwm wrap interrupt to happen on center of the pwm signal, which is much more robust for
center aligned adc reads. The counter compare A&B reg values then allow for a software dead time by seting them differently.

<div align="center">
  <img src="images/Counter  Compare.png" alt="hwdt" width="800">
</div>
<p align="center">
  <b>Figure 12.19.26.3:</b> <i>Using counter compare to create software dead time</i>
</p>

This update also exposes some of the architectural issues with the current program. Up to this point almost everything was running on one main embassy executor
with varying await points and lack of priorities. In reality we need something like:

  *INTERRUPT DRIVEN:* **Center aligned pwm interrupt -> adc reads and safety checks -> pid loop** 
  *EMBASSY HIGH PRIORITY EXECUTOR:* **Additional safety checks** 
  *EMBASSY LOW PRIORITY EXECUTOR:* **Display + button + Mesa board inputs** 

Without this "architecture", if you can even call it that, there can be varying delays between the pwm interrupt + adc read and when the pid loop actually receives that information.

<div align="center">
  <img src="images/Del_Pid_Resp.png" alt="hwdt" width="800">
</div>
<p align="center">
  <b>Figure 12.19.26.4:</b> <i>Turquoise width = time adc read -> time pid receive| purple = pwm sig| yellow  = current sense</i>
</p>

Above you can see that when we set the screen persistence to inf that the reaction time of the pid can lag with the current setup.

**Hardware**
Stupidly I'd placed my RC filters at the things outputting the data rather than the adc pins reading the data. which left me with annoying amounts of noise. Below is an image of
the Vsense where you can see that the isolated dc/dc power supply I used to measure the voltage was bein annoying.

<div align="center">
  <img src="images/Vsense_noise.png" alt="hwdt" width="800">
</div>
<p align="center">
  <b>Figure 12.19.26.5:</b> <i>1.47MHZ 93.6mv sawtooth Vsense noise</i>
</p>

This was easily fixed with some well selected rc filters soldered right to the pins of the pico board.


