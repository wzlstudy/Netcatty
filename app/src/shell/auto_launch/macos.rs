//! SMAppService for the app itself (macOS 13+), with a per-user LaunchAgent on
//! macOS 12 where SMAppService is unavailable. Never a helper.
use objc2::{
    class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSError, NSString};
use std::path::PathBuf;

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

fn bundled() -> bool {
    // SAFETY: NSBundle's mainBundle is process-global. An unbundled executable
    // has no matching CFBundleIdentifier and cannot be a login item.
    let bundle: Retained<AnyObject> = unsafe { msg_send![class!(NSBundle), mainBundle] };
    let id: Option<Retained<NSString>> = unsafe { msg_send![&bundle, bundleIdentifier] };
    id.is_some_and(|id| id.to_string() == "com.netcatty.app")
}

fn service() -> Result<Option<Retained<AnyObject>>, String> {
    let Some(class) = AnyClass::get(c"SMAppService") else {
        return Ok(None);
    };
    if !bundled() {
        return Ok(None);
    }
    // SAFETY: class lookup above gates the 13.0 API. This property is read-only.
    let service: Option<Retained<AnyObject>> = unsafe { msg_send![class, mainAppService] };
    service
        .map(Some)
        .ok_or_else(|| "SMAppService.mainAppService unavailable".to_owned())
}

/// LaunchAgent directory and executable for the macOS 12 login item.
fn launch_agent_target() -> Result<Option<(PathBuf, PathBuf)>, String> {
    if !bundled() {
        return Ok(None);
    }
    let dir = dirs::home_dir()
        .map(|home| home.join("Library/LaunchAgents"))
        .ok_or_else(|| "Home directory unavailable".to_owned())?;
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    Ok(Some((dir, executable)))
}

pub(super) fn read() -> Result<Option<bool>, String> {
    if let Some(service) = service()? {
        // SAFETY: SMAppServiceStatus is an NSInteger in SMAppService.h.
        return super::login_status(unsafe { msg_send![&service, status] }).map(Some);
    }
    let Some((dir, executable)) = launch_agent_target()? else {
        return Ok(None);
    };
    super::launch_agent_enabled(&dir, &executable).map(Some)
}

pub(super) fn write(enabled: bool) -> Result<(), String> {
    if let Some(service) = service()? {
        // SAFETY: objc2 supplies NSError** and verifies BOOL success for both methods.
        let result: Result<(), Retained<NSError>> = unsafe {
            if enabled {
                msg_send![&service, registerAndReturnError: _]
            } else {
                msg_send![&service, unregisterAndReturnError: _]
            }
        };
        return result.map_err(|error| error.localizedDescription().to_string());
    }
    let Some((dir, executable)) = launch_agent_target()? else {
        return Err(super::UNSUPPORTED.to_owned());
    };
    super::set_launch_agent(&dir, &executable, enabled)
}

/// Only valid during AppKit's didFinishLaunching callback. Ordinary Dock launches
/// also deliver 'oapp' but lack the login-item marker.
pub(super) fn opened_at_login() -> bool {
    // SAFETY: queried synchronously on the main thread. Apple Event codes and
    // keywords are four-byte OSType values, per AppleEvents.h and AERegistry.h.
    unsafe {
        let manager: Retained<AnyObject> =
            msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let event: Option<Retained<AnyObject>> = msg_send![&manager, currentAppleEvent];
        let Some(event) = event else { return false };
        let id: u32 = msg_send![&event, eventID];
        let marker: Option<Retained<AnyObject>> =
            msg_send![&event, paramDescriptorForKeyword: u32::from_be_bytes(*b"prdt")];
        let value = marker.map(|m| msg_send![&m, enumCodeValue]);
        super::login_event(id, value)
    }
}
