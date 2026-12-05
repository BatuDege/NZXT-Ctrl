use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetLogicalDrives, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
    STORAGE_PROPERTY_QUERY, StorageDeviceSeekPenaltyProperty,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

pub struct Adapter {
    pub name: String,
    pub address: String,
    pub rate: Option<(f64, f64)>,
}

#[derive(Default)]
pub(super) struct Network {
    counters: HashMap<u64, (u64, u64, Instant)>,
}

impl Network {
    pub fn read(&mut self) -> Vec<Adapter> {
        let mut size = 15_000;
        // The adapter list can grow between calls. Use storage aligned for the returned records.
        let mut buffer;
        loop {
            buffer = vec![0u64; (size as usize).div_ceil(size_of::<u64>())];
            let result = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_UNSPEC),
                    GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER,
                    null(),
                    buffer.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            match result {
                0 => break,
                ERROR_BUFFER_OVERFLOW
                    if size < 1_048_576 && size as usize > buffer.len() * size_of::<u64>() => {}
                _ => return Vec::new(),
            }
        }
        let mut current = HashMap::new();
        let mut adapters = Vec::new();
        let mut ptr = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while let Some(adapter) = unsafe { ptr.as_ref() } {
            ptr = adapter.Next;
            if adapter.OperStatus != IfOperStatusUp || adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                continue;
            }
            let mut row = MIB_IF_ROW2 {
                InterfaceLuid: adapter.Luid,
                ..Default::default()
            };
            if unsafe { GetIfEntry2(&mut row) } != 0 {
                continue;
            }
            let id = unsafe { adapter.Luid.Value };
            let now = Instant::now();
            let rate = self
                .counters
                .get(&id)
                .and_then(|&(download, upload, previous)| {
                    let elapsed = now.duration_since(previous).as_secs_f64();
                    let download = row.InOctets.checked_sub(download)?;
                    let upload = row.OutOctets.checked_sub(upload)?;
                    (elapsed > 0.0).then(|| (download as f64 / elapsed, upload as f64 / elapsed))
                });
            current.insert(id, (row.InOctets, row.OutOctets, now));
            let end = row
                .Alias
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(row.Alias.len());
            adapters.push(Adapter {
                name: String::from_utf16_lossy(&row.Alias[..end]),
                address: address(adapter),
                rate,
            });
        }
        self.counters = current;
        adapters.sort_by(|a, b| a.name.cmp(&b.name));
        adapters
    }
}

fn address(adapter: &IP_ADAPTER_ADDRESSES_LH) -> String {
    let mut address = adapter.FirstUnicastAddress;
    let mut ipv6 = None;
    while let Some(entry) = unsafe { address.as_ref() } {
        address = entry.Next;
        let socket = entry.Address.lpSockaddr;
        let size = entry.Address.iSockaddrLength as usize;
        let Some(socket) = (unsafe { socket.as_ref() }) else {
            continue;
        };
        match socket.sa_family {
            AF_INET if size >= size_of::<SOCKADDR_IN>() => {
                let socket = unsafe { &*entry.Address.lpSockaddr.cast::<SOCKADDR_IN>() };
                return Ipv4Addr::from(unsafe { socket.sin_addr.S_un.S_addr }.to_ne_bytes())
                    .to_string();
            }
            AF_INET6 if size >= size_of::<SOCKADDR_IN6>() => {
                let socket = unsafe { &*entry.Address.lpSockaddr.cast::<SOCKADDR_IN6>() };
                let candidate = Ipv6Addr::from(unsafe { socket.sin6_addr.u.Byte });
                if ipv6.is_none_or(|ip: Ipv6Addr| ip.is_unicast_link_local()) {
                    ipv6 = Some(candidate);
                }
            }
            _ => {}
        }
    }
    ipv6.map_or_else(|| "—".into(), |ip| ip.to_string())
}

#[derive(Clone, Copy)]
pub struct Volume {
    pub letter: char,
    pub total: u64,
    pub free: u64,
    pub solid_state: Option<bool>,
}

pub(super) fn volumes() -> Vec<Volume> {
    let drives = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|index| drives & (1 << index) != 0)
        .filter_map(|index| {
            let letter = b'A' + index;
            let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
            if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
                return None;
            }
            let (mut total, mut free) = (0, 0);
            if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), null_mut(), &mut total, &mut free) } == 0
                || total == 0
            {
                return None;
            }
            Some(Volume {
                letter: char::from(letter),
                total,
                free: free.min(total),
                solid_state: is_solid_state(letter),
            })
        })
        .collect()
}

fn is_solid_state(letter: u8) -> Option<bool> {
    let path: Vec<u16> = format!(r"\\.\{}:", char::from(letter))
        .encode_utf16()
        .chain([0])
        .collect();
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return None;
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut result = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            std::ptr::from_ref(&query).cast(),
            size_of_val(&query) as u32,
            std::ptr::from_mut(&mut result).cast(),
            size_of_val(&result) as u32,
            &mut returned,
            null_mut(),
        )
    };
    (ok != 0 && returned as usize >= size_of_val(&result)).then_some(!result.IncursSeekPenalty)
}

pub(super) fn system_cache() -> Option<u64> {
    let mut memory = PERFORMANCE_INFORMATION::default();
    (unsafe { K32GetPerformanceInfo(&mut memory, size_of::<PERFORMANCE_INFORMATION>() as u32) }
        != 0)
        .then(|| memory.SystemCache as u64 * memory.PageSize as u64)
}
