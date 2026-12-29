//! Native Windows hardware telemetry (CPU %, CPU °C, GPU %, GPU °C, RAM %, Net up/down).
//! Zero external processes, zero admin rights:
//! - CPU %: Win32 `GetSystemTimes`
//! - CPU °C: ASUS `\\.\ATKACPI` DSTS `0x00120094` (fallback `None` on non-ASUS)
//! - GPU % / °C: NVIDIA `nvml.dll` loaded dynamically (returns 0%/None when dGPU is asleep in Eco mode)
//! - RAM %: Win32 `GlobalMemoryStatusEx`
//! - Net: Win32 `iphlpapi.dll` `GetIfTable` delta bytes/sec

use std::ffi::c_void;
use std::time::Instant;

use deckcore::MonitorState;
use libloading::Library;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    fn as_u64(self) -> u64 {
        ((self.high as u64) << 32) | (self.low as u64)
    }
}

#[repr(C)]
struct MemoryStatusEx {
    dw_length: u32,
    dw_memory_load: u32,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
}

#[repr(C)]
struct MibIfRow {
    wsz_name: [u16; 256],
    dw_index: u32,
    dw_type: u32,
    dw_mtu: u32,
    dw_speed: u32,
    dw_phys_addr_len: u32,
    b_phys_addr: [u8; 8],
    dw_admin_status: u32,
    dw_oper_status: u32,
    dw_last_change: u32,
    dw_in_octets: u32,
    dw_in_ucast_pkts: u32,
    dw_in_nucast_pkts: u32,
    dw_in_discards: u32,
    dw_in_errors: u32,
    dw_in_unknown_protos: u32,
    dw_out_octets: u32,
    dw_out_ucast_pkts: u32,
    dw_out_nucast_pkts: u32,
    dw_out_discards: u32,
    dw_out_errors: u32,
    dw_out_qlen: u32,
    dw_descr_len: u32,
    b_descr: [u8; 256],
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sec: *const c_void,
        disp: u32,
        flags: u32,
        tmpl: *mut c_void,
    ) -> isize;
    fn DeviceIoControl(
        device: isize,
        code: u32,
        in_buf: *const c_void,
        in_size: u32,
        out_buf: *mut c_void,
        out_size: u32,
        bytes_returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

#[link(name = "iphlpapi")]
extern "system" {
    fn GetIfTable(table: *mut u8, size: *mut u32, order: i32) -> u32;
}

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

struct Nvml {
    _lib: Library,
    shutdown: unsafe extern "C" fn() -> i32,
    get_handle: unsafe extern "C" fn(u32, *mut *mut c_void) -> i32,
    get_util: unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32,
    get_temp: unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32,
}

impl Nvml {
    fn load() -> Option<Self> {
        unsafe {
            let lib = Library::new("nvml.dll").ok()?;
            let init: unsafe extern "C" fn() -> i32 = *lib.get(b"nvmlInit_v2\0").ok()?;
            if init() != 0 {
                return None;
            }
            let shutdown = *lib.get(b"nvmlShutdown\0").ok()?;
            let get_handle = *lib.get(b"nvmlDeviceGetHandleByIndex_v2\0").ok()?;
            let get_util = *lib.get(b"nvmlDeviceGetUtilizationRates\0").ok()?;
            let get_temp = *lib.get(b"nvmlDeviceGetTemperature\0").ok()?;
            Some(Self { _lib: lib, shutdown, get_handle, get_util, get_temp })
        }
    }

    fn read(&self) -> Option<(u8, Option<u8>)> {
        unsafe {
            let mut dev: *mut c_void = std::ptr::null_mut();
            if (self.get_handle)(0, &mut dev) != 0 || dev.is_null() {
                return None;
            }
            let mut util = NvmlUtilization::default();
            let usage = if (self.get_util)(dev, &mut util) == 0 {
                util.gpu.min(100) as u8
            } else {
                0
            };
            let mut temp = 0u32;
            let temp_c = if (self.get_temp)(dev, 0, &mut temp) == 0 && temp < 150 {
                Some(temp as u8)
            } else {
                None
            };
            Some((usage, temp_c))
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}

pub struct Sampler {
    prev_cpu: Option<(u64, u64, u64)>,
    prev_net: Option<(u64, u64, Instant)>,
    nvml: Option<Nvml>,
    last_nvml_retry: Option<Instant>,
    atk_handle: Option<isize>,
    atk_tried: bool,
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            prev_cpu: None,
            prev_net: None,
            nvml: None,
            last_nvml_retry: None,
            atk_handle: None,
            atk_tried: false,
        }
    }

    pub fn sample(&mut self) -> MonitorState {
        let cpu_usage = self.read_cpu_usage();
        let cpu_temp = self.read_cpu_temp();
        let (gpu_usage, gpu_temp) = self.read_gpu();
        let ram_usage = read_ram_usage();
        let (net_up_bps, net_down_bps) = self.read_net_speed();
        MonitorState { cpu_usage, cpu_temp, gpu_usage, gpu_temp, ram_usage, net_up_bps, net_down_bps }
    }

    fn read_cpu_usage(&mut self) -> u8 {
        let (mut idle, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default());
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return 0;
        }
        let cur = (idle.as_u64(), kernel.as_u64(), user.as_u64());
        let pct = match self.prev_cpu {
            Some((pi, pk, pu)) => {
                let di = cur.0.saturating_sub(pi);
                let dt = cur.1.saturating_sub(pk).saturating_add(cur.2.saturating_sub(pu));
                if dt == 0 { 0 } else { ((dt.saturating_sub(di) * 100) / dt).min(100) as u8 }
            }
            None => 0,
        };
        self.prev_cpu = Some(cur);
        pct
    }

    fn read_cpu_temp(&mut self) -> Option<u8> {
        if !self.atk_tried {
            self.atk_tried = true;
            let name: Vec<u16> = r"\\.\ATKACPI".encode_utf16().chain(Some(0)).collect();
            let h = unsafe { CreateFileW(name.as_ptr(), 0xC000_0000, 3, std::ptr::null(), 3, 0, std::ptr::null_mut()) };
            if h != -1 && h != 0 {
                self.atk_handle = Some(h);
            }
        }
        let h = self.atk_handle?;
        let input: [u32; 4] = [0x5354_5344, 4, 0x0012_0094, 0];
        let mut output = [0u32; 4];
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                h,
                0x0022_240C,
                input.as_ptr().cast(),
                (input.len() * 4) as u32,
                output.as_mut_ptr().cast(),
                (output.len() * 4) as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            let c = (output[0] & 0xFFFF) as u32;
            if (1..150).contains(&c) {
                return Some(c as u8);
            }
        }
        None
    }

    fn read_gpu(&mut self) -> (u8, Option<u8>) {
        if self.nvml.is_none() {
            let should_try = self.last_nvml_retry.is_none_or(|t| t.elapsed().as_secs() >= 5);
            if should_try {
                self.last_nvml_retry = Some(Instant::now());
                self.nvml = Nvml::load();
            }
        }
        if let Some(n) = &self.nvml {
            if let Some(vals) = n.read() {
                return vals;
            }
            // GPU was hot-removed (e.g. G-Helper Eco mode): shutdown NVML so it re-inits when Standard returns.
            self.nvml = None;
            self.last_nvml_retry = Some(Instant::now());
        }
        (0, None)
    }

    fn read_net_speed(&mut self) -> (u64, u64) {
        let Some((in_bytes, out_bytes)) = read_net_totals() else { return (0, 0) };
        let now = Instant::now();
        let rates = match self.prev_net {
            Some((pi, po, pt)) => {
                let dt = now.duration_since(pt).as_secs_f64();
                if dt > 0.05 {
                    let down = (in_bytes.saturating_sub(pi) as f64 / dt) as u64;
                    let up = (out_bytes.saturating_sub(po) as f64 / dt) as u64;
                    (up, down)
                } else {
                    (0, 0)
                }
            }
            None => (0, 0),
        };
        self.prev_net = Some((in_bytes, out_bytes, now));
        rates
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        if let Some(h) = self.atk_handle {
            unsafe {
                CloseHandle(h);
            }
        }
    }
}

fn read_ram_usage() -> u8 {
    let mut mem = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 {
        mem.dw_memory_load.min(100) as u8
    } else {
        0
    }
}

fn read_net_totals() -> Option<(u64, u64)> {
    let mut size = 0u32;
    let _ = unsafe { GetIfTable(std::ptr::null_mut(), &mut size, 0) };
    if size < 4 {
        return None;
    }
    let mut buf = vec![0u8; size as usize + 1024];
    let mut cap = buf.len() as u32;
    if unsafe { GetIfTable(buf.as_mut_ptr(), &mut cap, 0) } != 0 {
        return None;
    }
    let count = u32::from_ne_bytes(buf[0..4].try_into().ok()?) as usize;
    let row_size = std::mem::size_of::<MibIfRow>();
    let mut total_in = 0u64;
    let mut total_out = 0u64;
    for i in 0..count {
        let offset = 4 + i * row_size;
        if offset + row_size > buf.len() {
            break;
        }
        let row = unsafe { &*(buf.as_ptr().add(offset) as *const MibIfRow) };
        // Skip software loopback (IF_TYPE_SOFTWARE_LOOPBACK = 24).
        if row.dw_type == 24 {
            continue;
        }
        total_in = total_in.wrapping_add(row.dw_in_octets as u64);
        total_out = total_out.wrapping_add(row.dw_out_octets as u64);
    }
    Some((total_in, total_out))
}
