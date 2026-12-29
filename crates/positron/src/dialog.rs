//! Native task dialogs. Needs the version 6 common controls, which every
//! Positron program with a window requests in its manifest.

use std::mem::size_of;
use std::ptr::{null, null_mut};

use windows_sys::core::HRESULT;
use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION,
    TDF_VERIFICATION_FLAG_CHECKED, TDN_CREATED,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

use crate::win::wide;

/// Returned when the dialog is dismissed or cannot be shown. Always the safe answer.
pub const CANCEL: i32 = 2;

pub struct Dialog<'a> {
    pub heading: &'a str,
    pub text: &'a str,
    /// Identifier and label. The last button is the default, so list the safe one last.
    pub buttons: &'a [(i32, &'a str)],
    /// Label and initial state of an optional checkbox.
    pub checkbox: Option<(&'a str, bool)>,
}

unsafe extern "system" fn bring_forward(
    window: HWND,
    message: u32,
    _: WPARAM,
    _: LPARAM,
    _: isize,
) -> HRESULT {
    if message == TDN_CREATED as u32 {
        // SAFETY: the dialog passes its own live window.
        unsafe { SetForegroundWindow(window) };
    }
    0
}

impl Dialog<'_> {
    /// Shows the dialog and returns the chosen button and the checkbox state.
    pub fn show(&self) -> (i32, bool) {
        let title = wide("Positron");
        let heading = wide(self.heading);
        let text = wide(self.text);
        let labels: Vec<Vec<u16>> = self.buttons.iter().map(|(_, label)| wide(label)).collect();
        let buttons: Vec<TASKDIALOG_BUTTON> = self
            .buttons
            .iter()
            .zip(&labels)
            .map(|((id, _), label)| TASKDIALOG_BUTTON {
                nButtonID: *id,
                pszButtonText: label.as_ptr(),
            })
            .collect();
        let checkbox = self.checkbox.map(|(label, on)| (wide(label), on));

        let mut config = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            // SAFETY: a null name returns this program's own module.
            hInstance: unsafe { GetModuleHandleW(null()) },
            dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
            pszWindowTitle: title.as_ptr(),
            pszMainInstruction: heading.as_ptr(),
            pszContent: text.as_ptr(),
            cButtons: buttons.len() as u32,
            pButtons: buttons.as_ptr(),
            nDefaultButton: self.buttons.last().map_or(0, |b| b.0),
            pfCallback: Some(bring_forward),
            ..Default::default()
        };
        config.Anonymous1.pszMainIcon = resource(1); // Positron's icon.
        if let Some((label, on)) = &checkbox {
            config.pszVerificationText = label.as_ptr();
            if *on {
                config.dwFlags |= TDF_VERIFICATION_FLAG_CHECKED;
            }
        }
        let (mut button, mut checked) = (CANCEL, 0);
        // SAFETY: every string and array in `config` outlives this modal call.
        let status = unsafe { TaskDialogIndirect(&config, &mut button, null_mut(), &mut checked) };
        if status < 0 {
            return (CANCEL, false);
        }
        (button, checked != 0)
    }
}

/// Names a numbered resource, like the `MAKEINTRESOURCE` macro.
pub fn resource(id: u16) -> *const u16 {
    std::ptr::without_provenance(usize::from(id))
}

/// A message with a single Close button.
pub fn tell(heading: &str, text: &str) {
    Dialog { heading, text, buttons: &[(CANCEL, "Close")], checkbox: None }.show();
}
