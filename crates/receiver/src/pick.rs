//! The Windows "Open" dialog for choosing a background picture.
//! FFI boundary module (IFileOpenDialog over COM).

use std::path::PathBuf;
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};

/// Blocks until the user picks a picture or cancels. Call it on its own thread.
pub fn picture() -> Option<PathBuf> {
    // SAFETY: COM is initialised for this thread before use; every pointer passed is
    // either a static wide string (w!) or owned by the windows crate's COM wrappers.
    // The path string from GetDisplayName is copied, then freed with CoTaskMemFree as
    // the API requires.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let types = [COMDLG_FILTERSPEC {
            pszName: w!("Pictures"),
            pszSpec: w!("*.jpg;*.jpeg;*.png;*.webp;*.gif;*.bmp"),
        }];
        dialog.SetFileTypes(&types).ok()?;
        dialog.SetTitle(w!("Choose a background picture")).ok()?;
        dialog.Show(HWND::default()).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        path.map(PathBuf::from)
    }
}
