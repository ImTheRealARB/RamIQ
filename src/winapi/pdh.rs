//! Persistent PDH (performance counter) reader for the Standby and Free & Zero counters.

use super::*;

/// Live standby, modified, and truly-free page breakdown queried via persistent PDH counters.
#[derive(Debug, Clone, Default)]
pub struct StandbyBreakdown {
    pub standby_normal_bytes: u64,
    pub standby_core_bytes: u64,
    pub standby_reserve_bytes: u64,
    pub modified_bytes: u64,
    pub free_zero_bytes: u64,
}

impl StandbyBreakdown {
    pub fn total_standby_bytes(&self) -> u64 {
        self.standby_normal_bytes + self.standby_core_bytes + self.standby_reserve_bytes
    }
}

/// Persistent PDH query handle kept open across ticks so we don't pay `PdhOpenQueryW`
/// + 5 counter lookups every 2 seconds.
struct PdhReader {
    query: isize,
    counters: [isize; 5],
}

impl PdhReader {
    fn open() -> Result<Self, String> {
        unsafe {
            let mut query: isize = 0;
            let status = PdhOpenQueryW(null(), 0, &mut query);
            if status != 0 {
                return Err(format!("PdhOpenQueryW failed: 0x{:08X}", status as u32));
            }

            let paths = [
                r"\Memory\Standby Cache Normal Priority Bytes",
                r"\Memory\Standby Cache Core Bytes",
                r"\Memory\Standby Cache Reserve Bytes",
                r"\Memory\Modified Page List Bytes",
                r"\Memory\Free & Zero Page List Bytes",
            ];

            let mut counters = [0_isize; 5];
            for (i, path) in paths.iter().enumerate() {
                let wide = to_wide(path);
                let s = PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counters[i]);
                if s != 0 {
                    PdhCloseQuery(query);
                    return Err(format!(
                        "PdhAddEnglishCounterW({path}) failed: 0x{:08X}",
                        s as u32
                    ));
                }
            }
            Ok(Self { query, counters })
        }
    }

    fn collect(&self) -> Result<StandbyBreakdown, String> {
        unsafe {
            let s = PdhCollectQueryData(self.query);
            if s != 0 {
                return Err(format!("PdhCollectQueryData failed: 0x{:08X}", s as u32));
            }

            let mut values = [0_u64; 5];
            for i in 0..5 {
                let mut val = PdhFmtCounterValue {
                    c_status: 0,
                    large_value: 0,
                };
                let gs =
                    PdhGetFormattedCounterValue(self.counters[i], PDH_FMT_LARGE, null_mut(), &mut val);
                // A counter that cannot be read is an error. Reporting 0 would draw all of the
                // cache as free memory.
                if gs != 0 || val.c_status > 1 || val.large_value < 0 {
                    return Err(format!(
                        "Windows did not return its memory counters (0x{:08X})",
                        if gs != 0 { gs as u32 } else { val.c_status }
                    ));
                }
                values[i] = val.large_value as u64;
            }

            Ok(StandbyBreakdown {
                standby_normal_bytes: values[0],
                standby_core_bytes: values[1],
                standby_reserve_bytes: values[2],
                modified_bytes: values[3],
                free_zero_bytes: values[4],
            })
        }
    }
}

impl Drop for PdhReader {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}

static PDH_READER: OnceLock<Mutex<Option<PdhReader>>> = OnceLock::new();

/// Queries Windows Performance Counters (`\Memory\Standby Cache ...` + Free/Zero) via PDH.
/// Uses a persistent query handle for near-zero CPU overhead and retries once if stale.
pub fn query_standby_breakdown() -> Result<StandbyBreakdown, String> {
    let lock = PDH_READER.get_or_init(|| Mutex::new(None));
    let mut guard = lock
        .lock()
        .map_err(|_| "PDH reader mutex poisoned".to_string())?;

    if guard.is_none() {
        *guard = Some(PdhReader::open()?);
    }

    if let Some(reader) = guard.as_ref() {
        if let Ok(b) = reader.collect() {
            return Ok(b);
        }
    }

    // Reopen once on transient PDH failure
    *guard = None;
    let fresh = PdhReader::open()?;
    let result = fresh.collect();
    *guard = Some(fresh);
    result
}
