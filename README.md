# High_Voltage_DC_Motor_Drive
The purpose behind this project is to make it easier to use things like a DC 1-3HP treadmill motor as a spindle for CNC machines. I've personally been using these as they run can be powered off 120V
with simply a [fan speed controller](https://a.co/d/0fW0k3Kj) followed by a bridge rectifier. My mill is currently set up this way and it's been funcitoning well for the last 3 years.

<div align="center">
  <img src="images/Jerried_Motor_Speed_Controller.jpg" alt="Jerried Controller" width="500">
</div>

<p align="center">
  <b>Figure 1:</b> <i>The setup I've been using for years</i>
</p>

Obviously this is a bit sketchy and it has two large ish downsides:
1. The fan speed controller works by basically cutting the AC wave short, I believe this yields cruddy low speed torque.
2. You obviously cannot get linux CNC to work with the controller
3. There's no closed loop feedback to keep the motor at speed under load.

For these reasons and for the excuse to get better at embedded software and mechatronics, I figured I'd try to bring this motor controller to life.

<div align="center">
  <img src="images/NewMotorControllerPCBLayout.png" alt="Refined Controller Layout" width="500">
</div>

<p align="center">
  <b>Figure 2:</b> <i>Motor Controller PCB Layout</i>
</p>

I've wrapped up v1 of this board and kept it as it was under the Board_V1 branch. There have already been some mistakes which I'll be updating in this main branch.

# Active Todos!
- [x] Get reliable rpm readout from the hall sensor
- [x] Get a bench setup for a lower voltage motor driven by power supply (mostly to check rpm readout)
- [x] Solder high voltage side components to start bench testing the low voltage motor 
- [x] Update schematics to use 15v isolated power supply on the low side (since 9v isn't enough for the dig gate drivers I bought)
- [x] Update schematics to use a different current sense module and to supply 3.3v instead of 5
- [ ] Add 5v to 3.3v DC DC converter
- [ ] Update board to use qwic connects scattered around rather than a bunch of screw terminals
- [ ] Find a smaller or vertically mounted relay
- [ ] Consider mounting the caps on their side to condense everything
- [ ] Widen the spacing on the isolated power supplies
- [x] Choose a smaller 5v power supply based on actual current draw (~5w rather than 15w)
- [ ] Consider ADC multiplexer to add thermistors
- [ ] Resize discharge and precharge resistors based on actual need
  - [ ] Change the resistors to be board mounted to avoid the screw terminals
- [ ] Add a changeable fuse
- [ ] Increase spacing on 15v isolated power supplies so they actually fit side by side
