/*
######################################################
||                                                  ||
||  File:       job_object.rs                       ||
||  Abstract:   Windows Job Object for daemons.     ||
||  Date:       12/21/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Binds spawned daemon child processes (`llama-server`, `gremlin-radio-mcp`) to a
//! Windows Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (`WG-PAT-022`),
//! ensuring child processes are terminated by the OS even if the host exits abruptly.

use std::process::Child;

/// Assigns `child` to the process-wide Windows Job Object so it is terminated when
/// the host process exits. No-op on non-Windows platforms.
#[cfg_attr(not(windows), allow(clippy::missing_const_for_fn))]
pub fn assign_child_to_daemon_job(child: &Child) {
    #[cfg(windows)]
    windows_impl::assign(child);
    #[cfg(not(windows))]
    let _ = child;
}

#[cfg(windows)]
mod windows_impl {
    use crate::win32_ffi::{
        AssignProcessToJobObject, CloseHandle, CreateJobObjectW,
        JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr;
    use std::sync::OnceLock;

    pub struct DaemonJobObject {
        handle: *mut c_void,
    }

    // SAFETY: Win32 Job Object kernel handles are thread-safe for `AssignProcessToJobObject`
    // and live for the duration of the host process.
    unsafe impl Send for DaemonJobObject {}
    // SAFETY: All operations taking `&self` pass the immutable kernel handle directly to
    // thread-safe Win32 Job Object APIs without unsynchronized interior mutation.
    unsafe impl Sync for DaemonJobObject {}

    impl Drop for DaemonJobObject {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: `self.handle` is a valid owned Win32 Job Object handle.
                unsafe {
                    CloseHandle(self.handle as isize);
                }
            }
        }
    }

    impl DaemonJobObject {
        pub fn new() -> Result<Self, std::io::Error> {
            // SAFETY: Passing NULL security attributes and NULL name creates an anonymous Job Object.
            let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }

            // SAFETY: `JobObjectExtendedLimitInformation` is a plain C ABI struct; zero-init is valid.
            let mut info: JobObjectExtendedLimitInformation = unsafe { zeroed() };
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let info_size =
                u32::try_from(size_of::<JobObjectExtendedLimitInformation>()).unwrap_or(u32::MAX);
            // SAFETY: `handle` is valid and `info` points to `info_size` initialized bytes.
            let ok = unsafe {
                SetInformationJobObject(
                    handle,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    ptr::addr_of!(info).cast::<c_void>(),
                    info_size,
                )
            };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                // SAFETY: Close the newly created handle before returning the error.
                unsafe {
                    CloseHandle(handle as isize);
                }
                return Err(err);
            }

            Ok(Self { handle })
        }

        pub fn assign_child(&self, child: &Child) -> Result<(), std::io::Error> {
            let proc_handle = child.as_raw_handle().cast::<c_void>();
            // SAFETY: Both `self.handle` and `proc_handle` are valid Win32 kernel handles.
            let ok = unsafe { AssignProcessToJobObject(self.handle, proc_handle) };
            if ok == 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    }

    fn global_job() -> Option<&'static DaemonJobObject> {
        static JOB: OnceLock<Option<DaemonJobObject>> = OnceLock::new();
        JOB.get_or_init(|| match DaemonJobObject::new() {
            Ok(job) => Some(job),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Failed to create Windows Job Object for child daemons"
                );
                None
            }
        })
        .as_ref()
    }

    pub fn assign(child: &Child) {
        if let Some(job) = global_job()
            && let Err(err) = job.assign_child(child)
        {
            tracing::warn!(
                pid = child.id(),
                error = %err,
                "Failed to assign child daemon to Windows Job Object"
            );
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::windows_impl::DaemonJobObject;
    use crate::win32_ffi::JobObjectExtendedLimitInformation;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn extended_limit_info_matches_win64_abi_size() {
        assert_eq!(
            std::mem::size_of::<JobObjectExtendedLimitInformation>(),
            144
        );
    }

    #[test]
    fn dropping_job_object_terminates_assigned_child() {
        let job = DaemonJobObject::new().expect("create job object");
        let mut child = Command::new("cmd")
            .args(["/C", "ping", "-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn child process");

        job.assign_child(&child).expect("assign child to job");
        drop(job);

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut exited = false;
        while Instant::now() < deadline {
            if child.try_wait().expect("try_wait").is_some() {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !exited {
            let _ = child.kill();
        }
        let _ = child.wait();
        assert!(
            exited,
            "child process should terminate when Job Object handle closes"
        );
    }
}
