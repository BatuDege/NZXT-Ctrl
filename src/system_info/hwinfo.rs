use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
    VirtualQuery,
};
use windows_sys::core::w;

pub(super) fn read() -> (Option<f64>, Option<u32>) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let Ok(now) = now else { return (None, None) };
    unsafe {
        let mapping = OpenFileMappingW(FILE_MAP_READ, 0, w!(r"Global\HWiNFO_SENS_SM2"));
        if mapping.is_null() {
            return (None, None);
        }
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        CloseHandle(mapping);
        if view.Value.is_null() {
            return (None, None);
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let readings = if VirtualQuery(view.Value, &mut info, size_of_val(&info)) != 0 {
            // Copy provider-owned memory before parsing; cap the amount even if the mapping is large.
            let size = info.RegionSize.min(8 * 1024 * 1024);
            let mut snapshot = vec![0u8; size];
            std::ptr::copy_nonoverlapping(view.Value.cast::<u8>(), snapshot.as_mut_ptr(), size);
            parse(&snapshot, now.as_secs()).unwrap_or_default()
        } else {
            (None, None)
        };
        UnmapViewOfFile(view);
        readings
    }
}

fn parse(bytes: &[u8], now: u64) -> Option<(Option<f64>, Option<u32>)> {
    // Both versions of SM2 retain the legacy reading fields; newer entries append UTF-8 labels.
    if bytes.get(..4)? != b"HWiS" {
        return None;
    }
    let sampled = u64::from_le_bytes(field(bytes, 12)?);
    if now.abs_diff(sampled) > 30 {
        return None;
    }
    let offset = word(bytes, 32)? as usize;
    let stride = word(bytes, 36)? as usize;
    let count = word(bytes, 40)? as usize;
    if stride < 292 || count > 16_384 {
        return None;
    }
    let table = bytes.get(offset..offset.checked_add(count.checked_mul(stride)?)?)?;
    let mut package: Option<(usize, f64)> = None;
    let (mut core_sum, mut core_count) = (0.0, 0);
    let mut fan: Option<(u8, u32)> = None;

    for row in table.chunks_exact(stride) {
        let name = label(&row[12..140]);
        let alias = label(&row[140..268]);
        let value = f64::from_le_bytes(field(row, 284)?);
        match word(row, 0)? {
            1 => {
                let degrees = if label(&row[268..284]).ends_with('F') {
                    (value - 32.0) * 5.0 / 9.0
                } else {
                    value
                };
                if !(1.0..=125.0).contains(&degrees) {
                    continue;
                }
                let preferred = [
                    "CPU Package",
                    "CPU (Tdie)",
                    "CPU (Tctl/Tdie)",
                    "CPU Die (average)",
                    "CPU (Tctl)",
                ];
                if let Some(rank) = preferred.iter().position(|&n| name.eq_ignore_ascii_case(n)) {
                    if package.is_none_or(|(old_rank, old)| {
                        rank < old_rank || (rank == old_rank && degrees > old)
                    }) {
                        package = Some((rank, degrees));
                    }
                } else if name.starts_with("Core #") && !name.contains("Distance") {
                    core_sum += degrees;
                    core_count += 1;
                }
            }
            3 if (0.0..=40_000.0).contains(&value) => {
                let rank = super::hardware::cpu_fan_rank(&alias)
                    .or_else(|| super::hardware::cpu_fan_rank(&name));
                if let Some(rank) = rank
                    && fan.is_none_or(|(old_rank, rpm)| {
                        rank < old_rank || (rank == old_rank && value > f64::from(rpm))
                    })
                {
                    fan = Some((rank, value.round() as u32));
                }
            }
            _ => {}
        }
    }
    let temperature = package
        .map(|(_, degrees)| degrees)
        .or_else(|| (core_count != 0).then(|| core_sum / f64::from(core_count)));
    Some((temperature, fan.map(|(_, rpm)| rpm)))
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    bytes.get(offset..offset.checked_add(N)?)?.try_into().ok()
}

fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    field(bytes, offset).map(u32::from_le_bytes)
}

fn label(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_package_and_cpu_header_from_a_fresh_snapshot() {
        const HEADER: usize = 44;
        const STRIDE: usize = 460;
        let mut bytes = vec![0; HEADER + 4 * STRIDE];
        bytes[..4].copy_from_slice(b"HWiS");
        bytes[12..20].copy_from_slice(&1000u64.to_le_bytes());
        bytes[32..36].copy_from_slice(&(HEADER as u32).to_le_bytes());
        bytes[36..40].copy_from_slice(&(STRIDE as u32).to_le_bytes());
        bytes[40..44].copy_from_slice(&4u32.to_le_bytes());
        for (row, (kind, name, value)) in bytes[HEADER..].chunks_exact_mut(STRIDE).zip([
            (1u32, "Core #0", 44.0f64),
            (1, "CPU Package", 56.0),
            (3, "CPU_FAN", 820.0),
            (3, "CPU_PUMP", 2300.0),
        ]) {
            row[..4].copy_from_slice(&kind.to_le_bytes());
            row[12..12 + name.len()].copy_from_slice(name.as_bytes());
            row[284..292].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(parse(&bytes, 1002), Some((Some(56.0), Some(820))));
        assert_eq!(parse(&bytes, 1031), None);
        assert_eq!(parse(&bytes[..100], 1002), None);
    }
}
