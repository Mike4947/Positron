//! Which processes are playing or recording sound right now.
//!
//! A minimised app can be in a call or playing music. Positron asks Windows
//! for the state of its audio sessions. It never opens a sound stream, so it
//! cannot hear or record anything.

use std::ffi::c_void;
use std::io;
use std::ptr::null_mut;

use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::System::Com::CLSCTX_INPROC_SERVER;

use crate::com::{check, Interface, Method, UnknownVtbl};

/// `IMMDeviceEnumerator`, in the order of mmdeviceapi.h. Unused methods are opaque.
#[repr(C)]
struct DevicesVtbl {
    base: UnknownVtbl,
    endpoints: unsafe extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void) -> HRESULT,
    _rest: [Method; 4],
}

/// `IMMDeviceCollection`
#[repr(C)]
struct CollectionVtbl {
    base: UnknownVtbl,
    count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
}

/// `IMMDevice`
#[repr(C)]
struct DeviceVtbl {
    base: UnknownVtbl,
    activate: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        u32,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT,
    _rest: [Method; 3],
}

/// `IAudioSessionManager2`, in the order of audiopolicy.h.
#[repr(C)]
struct ManagerVtbl {
    base: UnknownVtbl,
    _manager: [Method; 2],
    sessions: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    _notifications: [Method; 4],
}

/// `IAudioSessionEnumerator`
#[repr(C)]
struct SessionsVtbl {
    base: UnknownVtbl,
    count: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    session: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HRESULT,
}

/// `IAudioSessionControl2`, which starts with `IAudioSessionControl`.
#[repr(C)]
struct SessionVtbl {
    base: UnknownVtbl,
    state: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    _names_and_notifications: [Method; 8],
    _identifiers: [Method; 2],
    process: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    _rest: [Method; 2],
}

const CLSID_DEVICES: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_DEVICES: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const IID_MANAGER: GUID = GUID::from_u128(0x77aa99a0_1bd6_484f_8bc7_2c654c9a9b6f);
const IID_SESSION: GUID = GUID::from_u128(0xbfb7ff88_7239_4fc9_8fa2_07c950be9c6d);

/// Speakers and microphones.
const ALL: i32 = 2;
const CONNECTED: u32 = 1;
const SESSION_ACTIVE: i32 = 1;
/// `AUDCLNT_E_SERVICE_NOT_RUNNING`: without the service nothing can play.
const NO_AUDIO_SERVICE: i32 = 0x8889_0010_u32 as i32;

/// PIDs with an active audio session on any connected device. An error means
/// that Windows did not answer, not that everything is silent.
pub fn active() -> io::Result<Vec<u32>> {
    match sessions() {
        Err(e) if e.raw_os_error() == Some(NO_AUDIO_SERVICE) => Ok(Vec::new()),
        result => result,
    }
}

fn sessions() -> io::Result<Vec<u32>> {
    let mut active = Vec::new();
    // SAFETY: the method tables above match the interfaces they are asked for,
    // each call gets the interface it belongs to, and every output is live.
    unsafe {
        let devices: Interface<DevicesVtbl> = Interface::create(&CLSID_DEVICES, &IID_DEVICES)?;
        let endpoints: Interface<CollectionVtbl> =
            Interface::from(|out| (devices.table().endpoints)(devices.raw(), ALL, CONNECTED, out))?;
        let mut count = 0;
        check((endpoints.table().count)(endpoints.raw(), &mut count))?;
        for index in 0..count {
            let device: Interface<DeviceVtbl> =
                Interface::from(|out| (endpoints.table().item)(endpoints.raw(), index, out))?;
            let manager: Interface<ManagerVtbl> = Interface::from(|out| {
                let activate = device.table().activate;
                activate(device.raw(), &IID_MANAGER, CLSCTX_INPROC_SERVER, null_mut(), out)
            })?;
            let sessions: Interface<SessionsVtbl> =
                Interface::from(|out| (manager.table().sessions)(manager.raw(), out))?;
            let mut count = 0;
            check((sessions.table().count)(sessions.raw(), &mut count))?;
            for index in 0..count {
                let control: Interface<UnknownVtbl> =
                    Interface::from(|out| (sessions.table().session)(sessions.raw(), index, out))?;
                let session: Interface<SessionVtbl> = control.query(&IID_SESSION)?;
                let (mut state, mut process) = (0, 0);
                check((session.table().state)(session.raw(), &mut state))?;
                if state == SESSION_ACTIVE {
                    check((session.table().process)(session.raw(), &mut process))?;
                    active.push(process);
                }
            }
        }
    }
    active.sort_unstable();
    active.dedup();
    Ok(active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::com::Com;

    #[test]
    fn asking_for_active_sessions_is_repeatable() {
        let _com = Com::new();
        // What is playing depends on the PC. This checks the hand-written method
        // tables: a wrong one would crash or return a PID that does not exist.
        for _ in 0..3 {
            if let Ok(active) = active() {
                let running = crate::process::snapshot().unwrap();
                assert!(active.iter().all(|a| *a == 0 || running.iter().any(|p| p.pid == *a)));
            }
        }
    }
}
