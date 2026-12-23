// SPDX-License-Identifier: GPL-2.0
//! Linux hwmon sensor registration for GA106/Ampere (`nova_gpu`).
//!
//! Exposes GPU die temperature (`temp1_input` / `temp1_crit` / `temp1_label`),
//! fan PWM duty (`pwm1` / `pwm1_enable`), and board power cap (`power1_cap` /
//! `power1_cap_max` / `power1_label`) via standard `hwmon_device_register_with_info`.

/// GA106 BAR0 thermal sensor register (`NV_THERM_I2CS_SENSOR_00`).
pub(crate) const REG_TSENSE: usize = 0x020460;
/// GA106 BAR0 fan PWM period/divisor register (`NV_THERM_PWM0`).
pub(crate) const REG_PWM_DIV: usize = 0x0200d8;
/// GA106 BAR0 fan PWM duty cycle register (`NV_THERM_PWM1`).
pub(crate) const REG_PWM_DUTY: usize = 0x0200dc;
/// R615 `NV2080_CTRL_CMD_THERMAL_SYSTEM_EXECUTE_V2` (`ctrl2080thermal.h`).
pub(crate) const CMD_THERMAL_EXEC_V2: u32 = 0x20800513;
pub(crate) const THERMAL_EXEC_V2_BYTES: usize = 1432;

/// Encode a single-instruction `NV2080_CTRL_THERMAL_SYSTEM_EXECUTE_V2_PARAMS`
/// query (`GET_STATUS_SENSOR_READING_OPCODE = 0x1500`) for `sensor_index`.
pub(crate) fn encode_thermal_read(buf: &mut [u8], sensor_index: u32) -> bool {
    if buf.len() != THERMAL_EXEC_V2_BYTES {
        return false;
    }
    buf.fill(0);
    buf[0..4].copy_from_slice(&1u32.to_le_bytes()); // THERMAL_SYSTEM_API_VER
    buf[4..8].copy_from_slice(&0u32.to_le_bytes()); // THERMAL_SYSTEM_API_REV
    buf[8..12].copy_from_slice(&44u32.to_le_bytes()); // sizeof(INSTRUCTION)
    buf[12..16].copy_from_slice(&0u32.to_le_bytes()); // executeFlags = DEFAULT
    buf[20..24].copy_from_slice(&1u32.to_le_bytes()); // instructionListSize = 1
    buf[32..36].copy_from_slice(&0x1500u32.to_le_bytes()); // GET_STATUS_SENSOR_READING
    buf[36..40].copy_from_slice(&sensor_index.to_le_bytes());
    true
}

/// Decode temperature in millidegrees C from a `THERMAL_SYSTEM_EXECUTE_V2` reply.
pub(crate) fn decode_thermal_read_mc(reply: &[u8]) -> Option<i64> {
    if reply.len() != THERMAL_EXEC_V2_BYTES {
        return None;
    }
    let ok_count = u32::from_le_bytes(reply[16..20].try_into().ok()?);
    let result = u32::from_le_bytes(reply[24..28].try_into().ok()?);
    let executed = u32::from_le_bytes(reply[28..32].try_into().ok()?);
    if ok_count == 0 || result != 0 || executed == 0 {
        return None;
    }
    let raw = i32::from_le_bytes(reply[40..44].try_into().ok()?);
    // R615 thermal sensor reading is either integer Celsius (1..150) or
    // 24.8 fixed-point NvTemp (256..38400). Normalize both to millidegrees C.
    let mc = if raw >= 256 {
        (i64::from(raw) * 1000) >> 8
    } else {
        i64::from(raw) * 1000
    };
    if !(-40_000..=150_000).contains(&mc) {
        return None;
    }
    Some(mc)
}

/// Decode GA106 `NV_THERM_I2CS_SENSOR_00` into millidegrees Celsius.
/// Bit 29 indicates a valid reading; bits 16:3 carry unsigned 9.5 fixed-point C
/// (shifted so `bits[16:8]` are integer degrees and `bits[7:3]` are 1/32 C).
pub(crate) const fn decode_temp_mc(raw: u32) -> Option<i64> {
    if raw & 0x2000_0000 == 0 {
        return None;
    }
    let fixed = (raw & 0x0001_fff8) as i64;
    let mc = (fixed * 1000) >> 8;
    if mc < -40_000 || mc > 150_000 {
        return None;
    }
    Some(mc)
}

/// Decode GA106 `NV_THERM_PWM0` / `NV_THERM_PWM1` into Linux hwmon 0..=255 PWM.
pub(crate) const fn decode_pwm(div_raw: u32, duty_raw: u32) -> u32 {
    let div = div_raw & 0x1fff;
    let duty = duty_raw & 0x1fff;
    if div == 0 {
        return 0;
    }
    let clamped = if duty > div { div } else { duty };
    ((clamped as u64 * 255) / div as u64) as u32
}

#[cfg(not(test))]
mod linux {
    use super::{
        decode_pwm, decode_temp_mc, decode_thermal_read_mc, encode_thermal_read,
        CMD_THERMAL_EXEC_V2, REG_PWM_DIV, REG_PWM_DUTY, REG_TSENSE, THERMAL_EXEC_V2_BYTES,
    };
    use crate::driver::Bar0;
    use crate::gsp::cmdq::Cmdq;
    use crate::gsp::display::outputs;
    use core::ptr;
    use kernel::{
        bindings as b,
        ffi::{c_char, c_int, c_long, c_void},
        io::Io,
        prelude::*,
    };

    const HWMON_T_INPUT: u32 = 1 << b::hwmon_temp_attributes_hwmon_temp_input;
    const HWMON_T_CRIT: u32 = 1 << b::hwmon_temp_attributes_hwmon_temp_crit;
    const HWMON_T_LABEL: u32 = 1 << b::hwmon_temp_attributes_hwmon_temp_label;
    const HWMON_P_CAP: u32 = 1 << b::hwmon_power_attributes_hwmon_power_cap;
    const HWMON_P_CAP_MAX: u32 = 1 << b::hwmon_power_attributes_hwmon_power_cap_max;
    const HWMON_P_LABEL: u32 = 1 << b::hwmon_power_attributes_hwmon_power_label;
    const HWMON_PWM_INPUT: u32 = 1 << b::hwmon_pwm_attributes_hwmon_pwm_input;
    const HWMON_PWM_ENABLE: u32 = 1 << b::hwmon_pwm_attributes_hwmon_pwm_enable;

    const TEMP_CONFIG: [u32; 2] = [HWMON_T_INPUT | HWMON_T_CRIT | HWMON_T_LABEL, 0];
    const POWER_CONFIG: [u32; 2] = [HWMON_P_CAP | HWMON_P_CAP_MAX | HWMON_P_LABEL, 0];
    const PWM_CONFIG: [u32; 2] = [HWMON_PWM_INPUT | HWMON_PWM_ENABLE, 0];

    #[repr(transparent)]
    struct SyncWrap<T>(T);
    // SAFETY: Static hwmon descriptor tables are immutable `'static` metadata.
    unsafe impl<T> Sync for SyncWrap<T> {}

    static TEMP_INFO: SyncWrap<b::hwmon_channel_info> = SyncWrap(b::hwmon_channel_info {
        type_: b::hwmon_sensor_types_hwmon_temp,
        config: TEMP_CONFIG.as_ptr(),
    });
    static POWER_INFO: SyncWrap<b::hwmon_channel_info> = SyncWrap(b::hwmon_channel_info {
        type_: b::hwmon_sensor_types_hwmon_power,
        config: POWER_CONFIG.as_ptr(),
    });
    static PWM_INFO: SyncWrap<b::hwmon_channel_info> = SyncWrap(b::hwmon_channel_info {
        type_: b::hwmon_sensor_types_hwmon_pwm,
        config: PWM_CONFIG.as_ptr(),
    });

    static CHANNEL_LIST: [SyncWrap<*const b::hwmon_channel_info>; 4] = [
        SyncWrap(&TEMP_INFO.0),
        SyncWrap(&POWER_INFO.0),
        SyncWrap(&PWM_INFO.0),
        SyncWrap(ptr::null()),
    ];

    static OPS: b::hwmon_ops = b::hwmon_ops {
        visible: 0,
        is_visible: Some(hwmon_is_visible),
        read: Some(hwmon_read),
        read_string: Some(hwmon_read_string),
        write: None,
    };

    static CHIP_INFO: SyncWrap<b::hwmon_chip_info> = SyncWrap(b::hwmon_chip_info {
        ops: &OPS,
        info: CHANNEL_LIST.as_ptr().cast(),
    });

    struct HwmonData {
        bar_ptr: usize,
        cmdq_ptr: usize,
        temp_crit_mc: i64,
        power_cap_uw: i64,
    }

    fn query_gsp_temp_mc(cmdq: &Cmdq<'_>) -> Option<i64> {
        let mut scratch = KVVec::new();
        scratch
            .resize(outputs::CONTROL + THERMAL_EXEC_V2_BYTES, 0u8, GFP_KERNEL)
            .ok()?;
        let mut q = cmdq;
        let reply = outputs::object_control(
            &mut q,
            &mut scratch,
            outputs::OBJECTS[2].1,
            CMD_THERMAL_EXEC_V2,
            THERMAL_EXEC_V2_BYTES,
            |p| {
                encode_thermal_read(p, 0);
                Ok(())
            },
        )
        .ok()?;
        decode_thermal_read_mc(reply)
    }

    unsafe extern "C" fn hwmon_is_visible(
        _drvdata: *const c_void,
        type_: b::hwmon_sensor_types,
        attr: u32,
        channel: c_int,
    ) -> b::umode_t {
        if channel != 0 {
            return 0;
        }
        match type_ {
            b::hwmon_sensor_types_hwmon_temp
                if attr == b::hwmon_temp_attributes_hwmon_temp_input
                    || attr == b::hwmon_temp_attributes_hwmon_temp_crit
                    || attr == b::hwmon_temp_attributes_hwmon_temp_label =>
            {
                0o444
            }
            b::hwmon_sensor_types_hwmon_power
                if attr == b::hwmon_power_attributes_hwmon_power_cap
                    || attr == b::hwmon_power_attributes_hwmon_power_cap_max
                    || attr == b::hwmon_power_attributes_hwmon_power_label =>
            {
                0o444
            }
            b::hwmon_sensor_types_hwmon_pwm
                if attr == b::hwmon_pwm_attributes_hwmon_pwm_input
                    || attr == b::hwmon_pwm_attributes_hwmon_pwm_enable =>
            {
                0o444
            }
            _ => 0,
        }
    }

    unsafe extern "C" fn hwmon_read_string(
        _dev: *mut b::device,
        type_: b::hwmon_sensor_types,
        attr: u32,
        channel: c_int,
        str_out: *mut *const c_char,
    ) -> c_int {
        if channel != 0 || str_out.is_null() {
            return -(b::EOPNOTSUPP as c_int);
        }
        let label = match (type_, attr) {
            (
                b::hwmon_sensor_types_hwmon_temp,
                b::hwmon_temp_attributes_hwmon_temp_label,
            ) => c"edge".as_char_ptr(),
            (
                b::hwmon_sensor_types_hwmon_power,
                b::hwmon_power_attributes_hwmon_power_label,
            ) => c"PPT".as_char_ptr(),
            _ => return -(b::EOPNOTSUPP as c_int),
        };
        // SAFETY: `str_out` is a valid non-null output pointer from hwmon core.
        unsafe { *str_out = label };
        0
    }

    unsafe extern "C" fn hwmon_read(
        dev: *mut b::device,
        type_: b::hwmon_sensor_types,
        attr: u32,
        channel: c_int,
        val: *mut c_long,
    ) -> c_int {
        if dev.is_null() || val.is_null() || channel != 0 {
            return -(b::EINVAL as c_int);
        }
        // SAFETY: `dev->driver_data` is the `KBox<HwmonData>` kept alive until
        // `hwmon_device_unregister` completes synchronously in `Hwmon::drop`.
        let data = unsafe {
            let p = (*dev).driver_data.cast::<HwmonData>();
            if p.is_null() {
                return -(b::ENODEV as c_int);
            }
            &*p
        };
        // SAFETY: `bar_ptr` and `cmdq_ptr` point to the live `Bar0` and `Cmdq` owned
        // by `Gpu` for the entire lifetime of `Hwmon` (unregistered before `gsp_resources` drops).
        let bar: Bar0<'_> = unsafe { &*(data.bar_ptr as *const kernel::pci::Bar<'_, { kernel::sizes::SZ_16M }>) };
        let cmdq: &Cmdq<'_> = unsafe { &*(data.cmdq_ptr as *const Cmdq<'_>) };
        let reading: Option<i64> = match (type_, attr) {
            (b::hwmon_sensor_types_hwmon_temp, b::hwmon_temp_attributes_hwmon_temp_input) => {
                bar.try_read32(REG_TSENSE)
                    .ok()
                    .and_then(decode_temp_mc)
                    .or_else(|| query_gsp_temp_mc(cmdq))
            }
            (b::hwmon_sensor_types_hwmon_temp, b::hwmon_temp_attributes_hwmon_temp_crit) => {
                Some(data.temp_crit_mc)
            }
            (b::hwmon_sensor_types_hwmon_power, b::hwmon_power_attributes_hwmon_power_cap)
            | (b::hwmon_sensor_types_hwmon_power, b::hwmon_power_attributes_hwmon_power_cap_max) => {
                Some(data.power_cap_uw)
            }
            (b::hwmon_sensor_types_hwmon_pwm, b::hwmon_pwm_attributes_hwmon_pwm_input) => {
                match (bar.try_read32(REG_PWM_DIV), bar.try_read32(REG_PWM_DUTY)) {
                    (Ok(div), Ok(duty)) => Some(i64::from(decode_pwm(div, duty))),
                    _ => None,
                }
            }
            (b::hwmon_sensor_types_hwmon_pwm, b::hwmon_pwm_attributes_hwmon_pwm_enable) => Some(2),
            _ => return -(b::EOPNOTSUPP as c_int),
        };
        match reading {
            Some(v) => {
                // SAFETY: `val` is a valid output pointer from hwmon core.
                unsafe { *val = v as c_long };
                0
            }
            None => -(b::ENODATA as c_int),
        }
    }

    /// Live Linux `hwmon` registration bound to `Gpu`'s BAR0 aperture.
    pub(crate) struct Hwmon {
        hwmon_dev: *mut b::device,
        _data: KBox<HwmonData>,
    }

    // SAFETY: `Hwmon` is protected by `Gpu`'s mutex and only unregistered on Drop.
    unsafe impl Send for Hwmon {}

    impl Hwmon {
        /// Register `"nova_gpu"` under `/sys/class/hwmon/` on `parent`.
        ///
        /// # Safety
        /// `parent` must be a valid live `struct device *`, and `bar` must remain
        /// mapped until this `Hwmon` instance is dropped.
        pub(crate) unsafe fn register(
            parent: *mut b::device,
            bar: Bar0<'_>,
            cmdq: &Cmdq<'_>,
        ) -> Result<Self> {
            if parent.is_null() {
                return Err(EINVAL);
            }
            let data = KBox::new(
                HwmonData {
                    bar_ptr: core::ptr::from_ref(bar) as usize,
                    cmdq_ptr: core::ptr::from_ref(cmdq) as usize,
                    temp_crit_mc: 93_000,
                    power_cap_uw: 70_000_000,
                },
                GFP_KERNEL,
            )?;
            let drvdata = core::ptr::from_ref(&*data) as *mut c_void;
            // SAFETY: `parent` is live, `CHIP_INFO` is `'static`, and `drvdata`
            // remains pinned inside `KBox` until `hwmon_device_unregister` runs.
            let hwmon_dev = unsafe {
                b::hwmon_device_register_with_info(
                    parent,
                    c"nova_gpu".as_char_ptr(),
                    drvdata,
                    &CHIP_INFO.0,
                    ptr::null_mut(),
                )
            };
            if hwmon_dev.is_null() || (hwmon_dev as usize) >= (usize::MAX - 4095) {
                return Err(ENODEV);
            }
            let initial_temp = bar
                .try_read32(REG_TSENSE)
                .ok()
                .and_then(decode_temp_mc)
                .or_else(|| query_gsp_temp_mc(cmdq));
            pr_info!(
                "GA106 HWMON registered name=nova_gpu temp_mc={:?}\n",
                initial_temp
            );
            Ok(Self {
                hwmon_dev,
                _data: data,
            })
        }
    }

    impl Drop for Hwmon {
        fn drop(&mut self) {
            if !self.hwmon_dev.is_null() {
                // SAFETY: `hwmon_dev` was returned by `hwmon_device_register_with_info`.
                // Unregister completes synchronously before `_data` is freed.
                unsafe { b::hwmon_device_unregister(self.hwmon_dev) };
                self.hwmon_dev = ptr::null_mut();
            }
        }
    }
}

#[cfg(not(test))]
pub(crate) use linux::Hwmon;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_ga106_tsense_and_pwm() {
        assert_eq!(decode_temp_mc(0), None);
        // 42.5 C = 42 * 256 + 128 = 10880 (0x2a80), valid bit 29 set.
        assert_eq!(decode_temp_mc(0x2000_2a80), Some(42_500));
        // 65.0 C = 65 * 256 = 16640 (0x4100), valid + shadow bit set.
        assert_eq!(decode_temp_mc(0x6000_4100), Some(65_000));
        // Out of physical range rejected.
        assert_eq!(decode_temp_mc(0x2001_ff00), None);

        assert_eq!(decode_pwm(0, 100), 0);
        assert_eq!(decode_pwm(1000, 500), 127);
        assert_eq!(decode_pwm(1000, 1000), 255);
        assert_eq!(decode_pwm(1000, 1500), 255);

        let mut buf = [0u8; THERMAL_EXEC_V2_BYTES];
        assert!(encode_thermal_read(&mut buf, 0));
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(buf[8..12].try_into().unwrap()), 44);
        assert_eq!(u32::from_le_bytes(buf[32..36].try_into().unwrap()), 0x1500);
        // Simulate GSP reply: ok_count=1, result=0, executed=1, value=45 C
        buf[16..20].copy_from_slice(&1u32.to_le_bytes());
        buf[28..32].copy_from_slice(&1u32.to_le_bytes());
        buf[40..44].copy_from_slice(&45i32.to_le_bytes());
        assert_eq!(decode_thermal_read_mc(&buf), Some(45_000));
        // Simulate 24.8 fixed-point NvTemp: 47.5 C = 47 * 256 + 128 = 12160
        buf[40..44].copy_from_slice(&12160i32.to_le_bytes());
        assert_eq!(decode_thermal_read_mc(&buf), Some(47_500));
    }
}
