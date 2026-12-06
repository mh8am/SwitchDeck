//! Whether the app runs from the Microsoft Store (an MSIX package) rather than a normal install.
//! The Store version is updated by the Store, so the in-app updater and the "start with my computer"
//! setting (which a packaged app can't do the usual way) are switched off there.

#[cfg(windows)]
pub fn is_packaged() -> bool {
    use windows_sys::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
    // 15700 (APPMODEL_ERROR_NO_PACKAGE) means "this process has no package"; anything else
    // (usually ERROR_INSUFFICIENT_BUFFER for a zero-length buffer) means it does.
    const APPMODEL_ERROR_NO_PACKAGE: u32 = 15700;
    let mut length: u32 = 0;
    // SAFETY: a zero length with a null buffer only asks for the size.
    let status = unsafe { GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) };
    status != APPMODEL_ERROR_NO_PACKAGE
}

#[cfg(not(windows))]
pub fn is_packaged() -> bool {
    false
}
