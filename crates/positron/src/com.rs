//! The little COM that Positron needs, by hand. Shared by the Start menu
//! shortcuts and the check for apps that play or record sound.

use std::ffi::c_void;
use std::io;
use std::marker::PhantomData;
use std::ptr::{null, null_mut};

use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};

pub fn check(status: HRESULT) -> io::Result<()> {
    if status >= 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status))
    }
}

/// Keeps COM initialised on this thread while alive.
pub struct Com(bool);

impl Com {
    pub fn new() -> Self {
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: balanced by CoUninitialize in `drop` when it succeeds.
        Self(unsafe { CoInitializeEx(null(), flags) } >= 0)
    }
}

impl Default for Com {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful call in `new`.
            unsafe { CoUninitialize() };
        }
    }
}

/// A method that Positron does not call.
pub type Method = *const c_void;

#[repr(C)]
pub struct UnknownVtbl {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// An owned COM interface pointer whose first field is a pointer to `V`.
pub struct Interface<V>(*mut c_void, PhantomData<V>);

impl<V> Interface<V> {
    /// Takes ownership of the pointer that `get` writes.
    ///
    /// # Safety
    /// On success, `get` must write a pointer whose method table is a `V` that
    /// starts with `UnknownVtbl`, and hand over one reference to it.
    pub unsafe fn from(get: impl FnOnce(*mut *mut c_void) -> HRESULT) -> io::Result<Self> {
        let mut pointer = null_mut();
        check(get(&mut pointer))?;
        if pointer.is_null() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(Self(pointer, PhantomData))
    }

    /// # Safety
    /// `V` must be the method table of the interface that `id` names.
    pub unsafe fn create(class: &GUID, id: &GUID) -> io::Result<Self> {
        // SAFETY: the output is live and the caller vouches for `V`.
        unsafe {
            Self::from(|out| CoCreateInstance(class, null_mut(), CLSCTX_INPROC_SERVER, id, out))
        }
    }

    /// Asks the same object for another interface.
    ///
    /// # Safety
    /// `T` must be the method table of the interface that `id` names.
    pub unsafe fn query<T>(&self, id: &GUID) -> io::Result<Interface<T>> {
        // SAFETY: every interface starts with IUnknown, and we hold a reference.
        unsafe {
            Interface::from(|out| ((**self.0.cast::<*const UnknownVtbl>()).query)(self.0, id, out))
        }
    }

    pub fn raw(&self) -> *mut c_void {
        self.0
    }

    pub fn table(&self) -> &V {
        // SAFETY: a COM object starts with a pointer to its method table, which
        // outlives the reference we hold.
        unsafe { &**self.0.cast::<*const V>() }
    }
}

impl<V> Drop for Interface<V> {
    fn drop(&mut self) {
        // SAFETY: every interface starts with IUnknown, and we own one reference.
        unsafe { ((**self.0.cast::<*const UnknownVtbl>()).release)(self.0) };
    }
}
