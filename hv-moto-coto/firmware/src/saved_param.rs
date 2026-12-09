use bytemuck::{Pod, Zeroable};
use core::ptr;
use embassy_rp::{
    flash::{Async, Flash},
    peripherals::FLASH,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, watch::Receiver};
use embassy_time::{Duration, Timer};

use crate::{
    motor::Pid, speed_sense::double_tap, CONFIG_START, FLASH_MUT_SIZE, FLOOR_TBL_CNT, MOT_LOOP_EN,
    PWM_WATCH,
};

//The number of things needed to save on the flash are growing so this is here to give a way to access and
// save new information
//
//Repr(C) and Pod/ Zeroable needed to actually save on the flash
// things will fight with Pod if you dont keep an even number
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ControllerConfig {
    pub floor_table_rpm: [u16; FLOOR_TBL_CNT],
    pub floor_table_pwm: [u16; FLOOR_TBL_CNT],
    pub rpm_kp: f32, //PID kP for rpm (outer) loop
    pub rpm_ki: f32, //PID ki for rpm (outer) loop
    pub i_kp: f32,   //PID kp for current (inner) loop
    pub i_ki: f32,   //PID ki for current (inner) loop
    pub max_rpm: u16,
    pub max_current_ma: u16,
    pub man_mod: u8,
    pub mag_cnt: u8, //number of magnets
    flash_check: [u8; 8],
    _pad: [u8; 2],
}

const FLASH_CHECK: [u8; 8] = *b"PidConfi";
const SECTOR_SIZE: u32 = 4 * 1024; //Size allocated for this struct
const STORAGE_OFFSET: u32 = 0; //offset from the CONFIG_START

impl Default for ControllerConfig {
    fn default() -> Self {
        Self {
            floor_table_rpm: [0; FLOOR_TBL_CNT],
            floor_table_pwm: [0; FLOOR_TBL_CNT],
            rpm_kp: 0.35,
            rpm_ki: 0.2,
            i_kp: 0.35,
            i_ki: 0.2,
            man_mod: 0,
            max_rpm: 2000,
            max_current_ma: 1000,
            mag_cnt: 1,
            flash_check: FLASH_CHECK,
            _pad: [0, 0],
        }
    }
}

pub enum MotorMode {
    Auto,
    Manual,
}
impl MotorMode {
    pub fn swap(&mut self) {
        *self = match self {
            MotorMode::Auto => MotorMode::Manual,
            MotorMode::Manual => MotorMode::Auto,
        }
    }
    pub fn print(&self) -> &'static str {
        match self {
            MotorMode::Auto => "Auto Mode",
            MotorMode::Manual => "Manual Mode",
        }
    }
}

impl ControllerConfig {
    //Load up the config perameters from flash
    pub async fn load(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> Result<Self, embassy_rp::flash::Error> {
        let mut flash = flash_mut.lock().await;
        let storage_location = (ptr::addr_of!(CONFIG_START) as u32) - 0x10000000 + STORAGE_OFFSET;

        // Allocate a temporary byte buffer matching the size of our struct
        let mut buffer = [0u8; core::mem::size_of::<ControllerConfig>()];

        // Read directly from flash into our byte buffer
        flash.read(storage_location, &mut buffer).await?;

        //Check if the sector is completely uninitialized (erased flash is all 0xFF)
        if buffer.iter().all(|&b| b == 0xFF) {
            return Ok(ControllerConfig::default()); // or your initial default values
        }

        //Safe to cast via bytemuck now that we know it's not empty
        let pid_config = *bytemuck::from_bytes::<ControllerConfig>(&buffer);
        if pid_config.flash_check != FLASH_CHECK {
            return Ok(ControllerConfig::default());
        }

        //if it wasn't all zeros and the flash check is valid then open the config
        return Ok(pid_config);
    }
    pub async fn save(
        &self,
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> Result<(), embassy_rp::flash::Error> {
        let mut flash = flash_mut.lock().await;
        let storage_location = (ptr::addr_of!(CONFIG_START) as u32) - 0x10000000 + STORAGE_OFFSET;

        // Convert struct reference to a &[u8] safely using bytemuck
        let bytes = bytemuck::bytes_of(self);

        // 1. Flash memory must be erased before writing.
        // Erase a full 2KB sector containing our STORAGE_OFFSET.
        flash.blocking_erase(storage_location, storage_location + SECTOR_SIZE)?;

        // 2. Write the bytes to the flash offset
        flash.blocking_write(storage_location, bytes)?;

        Ok(())
    }

    //Max Rpm store/ load
    pub async fn store_max_rpm(
        new_max: u16,
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) {
        let mut current_config = Self::load(flash_mut).await.unwrap();
        current_config.max_rpm = new_max;
        current_config.save(flash_mut).await.unwrap();
    }
    pub async fn load_max_rpm(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> u16 {
        let current_config = Self::load(flash_mut).await.unwrap();
        current_config.max_rpm
    }

    //Max Current store/ load
    pub async fn store_max_i(
        new_max: u16,
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) {
        let mut current_config = Self::load(flash_mut).await.unwrap();
        current_config.max_current_ma = new_max;
        current_config.save(flash_mut).await.unwrap();
    }
    pub async fn load_max_i(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> u16 {
        let current_config = Self::load(flash_mut).await.unwrap();
        current_config.max_current_ma
    }

    //Magnet count store/ load
    pub async fn store_mag(
        new_mag_cnt: u8,
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) {
        let mut current_config = Self::load(flash_mut).await.unwrap();
        current_config.mag_cnt = new_mag_cnt;
        current_config.save(flash_mut).await.unwrap();
    }
    pub async fn load_mag(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> u8 {
        let current_config = Self::load(flash_mut).await.unwrap();
        current_config.mag_cnt
    }

    //Motor Mode Auto/Man store/ load
    pub async fn store_mode(
        new_mode: MotorMode,
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) {
        let mut current_config = Self::load(flash_mut).await.unwrap();
        current_config.man_mod = match new_mode {
            MotorMode::Manual => 0u8,
            MotorMode::Auto => 1u8,
        };
        current_config.save(flash_mut).await.unwrap();
    }

    //AUTO MODE -- 1
    // Read the voltage readout from the mesa pin
    //
    // MAN MODE -- 0
    // Use the knob to change setpoints
    pub async fn load_mode(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> MotorMode {
        let current_config = Self::load(flash_mut).await.unwrap();
        match current_config.man_mod {
            0 => MotorMode::Manual,
            _ => MotorMode::Auto,
        }
    }
    //Motor Mode Auto/Man store/ load
    pub async fn swap_mode(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) {
        let mut current_config = Self::load(flash_mut).await.unwrap();
        current_config.man_mod = match current_config.man_mod {
            0u8 => 1u8,
            _ => 0u8,
        };
        current_config.save(flash_mut).await.unwrap();
    }

    //Load Pid Parameters
    pub async fn load_rpm_pid(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> Pid {
        let current_config = Self::load(flash_mut).await.unwrap();
        Pid {
            kp: current_config.rpm_kp,
            ki: current_config.rpm_ki,
            kd: 0.0,
            integral: 0.0,
            prev_error: 0.0,
        }
    }
    pub async fn load_i_pid(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> Pid {
        let current_config = Self::load(flash_mut).await.unwrap();
        Pid {
            kp: current_config.i_kp,
            ki: current_config.i_ki,
            kd: 0.0,
            integral: 0.0,
            prev_error: 0.0,
        }
    }

    pub async fn load_floor_table(
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) -> ([u16; FLOOR_TBL_CNT], [u16; FLOOR_TBL_CNT]) {
        let current_config = Self::load(flash_mut).await.unwrap();
        (
            current_config.floor_table_rpm,
            current_config.floor_table_pwm,
        )
    }

    pub async fn gen_floor_tbl<'a>(
        rpm_raw_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>,
        flash_mut: &Mutex<
            CriticalSectionRawMutex,
            Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
        >,
    ) {
        defmt::info!("A");
        //pull the current config
        let mut current_config = Self::load(flash_mut).await.unwrap();

        defmt::info!("B");
        //disable pid controlled motor loop
        MOT_LOOP_EN.signal(false);
        Timer::after_secs(1).await; // give the motor loop time to fully shut down

        //Find the max pwm for the rated rpm of the motor moving in 1% increments
        let mut max_pwm = 0;
        for pwm in (0..100).map(|i| (1000 as f64 * i as f64 / (FLOOR_TBL_CNT as f64 - 1.0)) as u16)
        {
            defmt::info!("Sending pwm {}", pwm);
            PWM_WATCH.sender().send(pwm);
            Timer::after(Duration::from_millis(50)).await; //short pause to allow controller to react

            let new_rpm = double_tap(rpm_raw_watch).await;
            if new_rpm >= current_config.max_rpm {
                break;
            }
            max_pwm = pwm;
        }

        //rip through divisions of FLOOR_TBL_CNT pwm signals
        for (i, pwm) in (0..FLOOR_TBL_CNT)
            .map(|i| (max_pwm as f64 * i as f64 / (FLOOR_TBL_CNT as f64 - 1.0)) as u16)
            .enumerate()
        {
            PWM_WATCH.sender().send(pwm);
            Timer::after(Duration::from_millis(50)).await; //short pause to allow controller to react

            current_config.floor_table_rpm[i] = double_tap(rpm_raw_watch).await;
            current_config.floor_table_pwm[i] = pwm;
        }
        MOT_LOOP_EN.signal(true);
        current_config.save(flash_mut).await.unwrap();
    }
}
