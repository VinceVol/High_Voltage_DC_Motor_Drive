# hv-moto-coto
This folder contains all the rust code driving the rpi pico 2 w. A few things to note:

## src/drivers
**High priority items running at the hardware level**

### Priority 1 -- Hall Sensor
The hall sensor/ rpm readout is the number one priority and can be done through the **TODO INT**.
I believe the goal here will be to write the last gap in rising or falling edges on the hall readout
to DMA to be interpreted in the `pwm_wrap_int`

### Priority 2 -- Current Sense & PWM Loop
Driven by the main high speed frequency setting `PWM_FREQ` and triggering at each pwm wrap, this
line item is contained in the `pwm_wrap_int` module. At a high level this module is responsible for the following
tasks:
  1. Reading the ADC pins
  2. Doing safety checks on ADC readings
  3. Owning the precharge circuit
  4. Owning PWM operation -- duty cycle -- dead time -- shut down

## src/app
Every module not operating at the hardware level lives here.
The exception to *not operating at the hardware level* lies with hardware control that's abstracted
through embassy.

### src/app/high_priority 
High priority modules running at high speed but not directly controlling hardware

### src/app/low_priority 
Low priority items running on an embassy executor

### Example
```
let pre_charge_gpio = Output::new(p.PIN_20, embassy_rp::gpio::Level::Low);
pre_charge_gpio.set_high();
```
`.set_high()` is an embassy abstracted function and it is not necessary for its use to
dictate that the module should live in `drivers` even though it's doing things to hardware


# Active Todos!
- [x] Refactor the entire repo to resemble that of a QP state machine 

# Code Framework **Hiearchal State Machine** && **Async**
The code is structured such that anything happening at high speed or high priority is ran using a
HSM. The rest of the low speed/low priority then run on Async.

<div align="center">
  <img src="../images/Lambda Tuning Equations.png" alt="Lambda Equations" width="300">
</div>

<p align="center">
  <b>Figure 1:</b> <i>Lambda Tuning Equations</i>
</p>

