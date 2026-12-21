//! Processes from `NtQuerySystemInformation(SystemProcessInformation)`,
//! which lists every process with its memory and processor time without
//! opening it. The user and the command line come from opening each
//! process, and stay empty where the agent's account may not: other
//! accounts' processes and protected ones.

use std::collections::HashMap;
use std::io;

use monitorflow_common::remote_tools::MAX_COMMAND_LINE;
use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING,
};
use windows_sys::Win32::Security::{
    GetLengthSid, GetTokenInformation, LookupAccountSidW, TokenUser, PSID, SID_NAME_USE,
    TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetActiveProcessorCount, OpenProcess, OpenProcessToken, ALL_PROCESSOR_GROUPS,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

use super::{cut, Raw, Snapshot};

/// Processor times and creation times are in 100 ns units.
const TICKS_PER_SECOND: u64 = 10_000_000;
/// From 1601-01-01 to 1970-01-01, in 100 ns units.
const EPOCH_DIFFERENCE: i64 = 116_444_736_000_000_000;

/// A `FILETIME` count of 100 ns units as Unix milliseconds.
pub fn unix_ms(filetime: i64) -> i64 {
    (filetime - EPOCH_DIFFERENCE) / 10_000
}

/// The parts of a `SYSTEM_PROCESS_INFORMATION` entry the tab needs.
/// `CreateTime`, `UserTime` and `KernelTime` are in the documented
/// structure's `Reserved1`, at the offsets every Windows since XP uses;
/// `Reserved2` is the parent's ID.
pub struct Entry {
    pub pid: u32,
    pub parent_pid: u32,
    pub name: String,
    pub created: i64,
    pub cpu_ticks: u64,
    pub working_set: u64,
}

/// Every entry of a `SystemProcessInformation` buffer.
///
/// # Safety
///
/// `buffer` must hold what `NtQuerySystemInformation` wrote for that
/// class: entries chained by `NextEntryOffset`, each name pointing into
/// the buffer.
pub unsafe fn entries(buffer: &[u8]) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut offset = 0usize;
    while offset + std::mem::size_of::<SYSTEM_PROCESS_INFORMATION>() <= buffer.len() {
        // SAFETY: the entry lies within the buffer (checked above); the
        // buffer is only byte aligned, hence the unaligned read.
        let info = unsafe {
            std::ptr::read_unaligned(
                buffer
                    .as_ptr()
                    .add(offset)
                    .cast::<SYSTEM_PROCESS_INFORMATION>(),
            )
        };
        let times = |at: usize| i64::from_ne_bytes(info.Reserved1[at..at + 8].try_into().unwrap());
        let name = if info.ImageName.Buffer.is_null() {
            match info.UniqueProcessId as usize {
                0 => "System Idle Process".to_owned(),
                _ => String::new(),
            }
        } else {
            // SAFETY: the caller promises the name points into the
            // buffer, `Length` bytes long.
            let units = unsafe {
                std::slice::from_raw_parts(
                    info.ImageName.Buffer,
                    info.ImageName.Length as usize / 2,
                )
            };
            String::from_utf16_lossy(units)
        };
        entries.push(Entry {
            pid: info.UniqueProcessId as usize as u32,
            parent_pid: info.Reserved2 as usize as u32,
            name,
            created: times(24),
            cpu_ticks: (times(32) as u64).saturating_add(times(40) as u64),
            working_set: info.WorkingSetSize as u64,
        });
        if info.NextEntryOffset == 0 {
            break;
        }
        offset += info.NextEntryOffset as usize;
    }
    entries
}

/// A buffer of `len` bytes, aligned for the structures written in it.
fn aligned(len: usize) -> Vec<u64> {
    vec![0u64; len.div_ceil(8)]
}

/// The bytes of an [`aligned`] buffer.
fn bytes(buffer: &[u64]) -> &[u8] {
    // SAFETY: a u64 is 8 initialized bytes; the slice covers the same
    // memory, borrowed as long as `buffer`.
    unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len() * 8) }
}

/// Every process now.
pub fn snapshot() -> io::Result<Snapshot> {
    let mut buffer = aligned(1 << 20);
    loop {
        let mut needed = 0u32;
        // SAFETY: the buffer is writable and aligned for its length, which
        // the call gets; `needed` is a valid u32.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH && buffer.len() * 8 < 64 << 20 {
            // Processes start between two calls: room for more.
            buffer = aligned((needed as usize).max(buffer.len() * 8) + (256 << 10));
            continue;
        }
        if status < 0 {
            return Err(io::Error::other(format!(
                "NtQuerySystemInformation: status {status:#x}"
            )));
        }
        break;
    }
    let mut accounts = Accounts::default();
    // SAFETY: NtQuerySystemInformation succeeded for this class.
    let processes = unsafe { entries(bytes(&buffer)) }
        .into_iter()
        .map(|entry| {
            let (user, command_line) = opened(entry.pid, &mut accounts);
            Raw {
                pid: entry.pid,
                parent_pid: entry.parent_pid,
                name: entry.name,
                user,
                memory_bytes: entry.working_set,
                command_line,
                started_at_ms: if entry.created > 0 {
                    unix_ms(entry.created)
                } else {
                    0
                },
                cpu_ticks: entry.cpu_ticks,
            }
        })
        .collect();
    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `memory` is a valid MEMORYSTATUSEX with its length set.
    let memory_total_bytes = if unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 {
        memory.ullTotalPhys
    } else {
        0
    };
    Ok(Snapshot {
        processes,
        ticks_per_second: TICKS_PER_SECOND,
        // SAFETY: no pointer; every group counted.
        processors: unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) },
        memory_total_bytes,
        hidden: false,
        account: r"NT SERVICE\MonitorFlowAgent".to_owned(),
    })
}

/// A handle closed when dropped.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this module and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Account names by SID, looked up once per list.
#[derive(Default)]
struct Accounts(HashMap<Vec<u8>, Option<String>>);

/// The user and command line of process `pid`, each empty where the
/// agent's account may not read it.
fn opened(pid: u32, accounts: &mut Accounts) -> (String, String) {
    if pid == 0 {
        return (String::new(), String::new());
    }
    // SAFETY: no pointer; a null handle is checked.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return (String::new(), String::new());
    }
    let process = Handle(process);
    (
        user(&process, accounts).unwrap_or_default(),
        command_line(&process).unwrap_or_default(),
    )
}

fn command_line(process: &Handle) -> Option<String> {
    let mut buffer = aligned(64 << 10);
    let mut needed = 0u32;
    // SAFETY: the buffer is writable and aligned for its length; on
    // success it starts with a UNICODE_STRING pointing into itself.
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut needed,
        )
    };
    if status < 0 {
        return None;
    }
    // SAFETY: the call wrote a UNICODE_STRING at the start of the buffer.
    let text = unsafe { std::ptr::read_unaligned(buffer.as_ptr().cast::<UNICODE_STRING>()) };
    if text.Buffer.is_null() {
        return Some(String::new());
    }
    // SAFETY: its buffer lies within ours, `Length` bytes long.
    let units = unsafe { std::slice::from_raw_parts(text.Buffer, text.Length as usize / 2) };
    Some(cut(&String::from_utf16_lossy(units), MAX_COMMAND_LINE))
}

fn user(process: &Handle, accounts: &mut Accounts) -> Option<String> {
    let mut token = std::ptr::null_mut();
    // SAFETY: `token` receives a handle, checked before use.
    if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let token = Handle(token);
    let mut buffer = aligned(256);
    let mut needed = 0u32;
    // SAFETY: the buffer is writable and aligned for its length.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: the call wrote a TOKEN_USER at the start of the buffer.
    let user = unsafe { std::ptr::read_unaligned(buffer.as_ptr().cast::<TOKEN_USER>()) };
    let sid = user.User.Sid;
    // SAFETY: the SID points into `buffer`, alive, and is valid as the
    // call wrote it.
    let key = unsafe {
        std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize).to_vec()
    };
    accounts
        .0
        .entry(key)
        .or_insert_with(|| account(sid))
        .clone()
}

/// The `DOMAIN\name` of `sid`.
fn account(sid: PSID) -> Option<String> {
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind: SID_NAME_USE = 0;
    // SAFETY: the caller's SID is valid; the name buffers are writable
    // for the lengths given.
    let ok = unsafe {
        LookupAccountSidW(
            std::ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    if ok == 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&name[..name_len as usize]);
    let domain = String::from_utf16_lossy(&domain[..domain_len as usize]);
    Some(if domain.is_empty() {
        name
    } else {
        format!(r"{domain}\{name}")
    })
}
