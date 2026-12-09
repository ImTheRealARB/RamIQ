//! Administrator checks, token privileges, and the UAC relaunch.

use super::*;

/// Returns `true` if the current process is running with Administrator privileges.
/// Uses the official Windows `CheckTokenMembership` check against the Administrators SID.
pub fn is_admin() -> bool {
    unsafe {
        let mut nt_authority = SECURITY_NT_AUTHORITY;
        let mut admin_sid = null_mut();
        let ok = AllocateAndInitializeSid(
            &mut nt_authority,
            2,
            SECURITY_BUILTIN_DOMAIN_RID,
            DOMAIN_ALIAS_RID_ADMINS,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut admin_sid,
        );
        if ok == 0 || admin_sid.is_null() {
            return false;
        }
        let mut is_member: i32 = 0;
        let checked = CheckTokenMembership(null_mut(), admin_sid, &mut is_member);
        FreeSid(admin_sid);
        checked != 0 && is_member != 0
    }
}

/// Enables a named Windows privilege (e.g. `SeProfileSingleProcessPrivilege`)
/// on the current process's security token.
/// Even Administrators have sensitive privileges disabled by default until enabled.
pub fn enable_privilege(privilege_name: &str) -> Result<(), String> {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        ) == 0
        {
            return Err(format!(
                "OpenProcessToken failed (Win32 error {})",
                GetLastError()
            ));
        }

        let wide_name = to_wide(privilege_name);
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        if LookupPrivilegeValueW(null(), wide_name.as_ptr(), &mut luid) == 0 {
            CloseHandle(token);
            return Err(format!(
                "LookupPrivilegeValueW({privilege_name}) failed (Win32 error {})",
                GetLastError()
            ));
        }

        let mut tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [windows_sys::Win32::Security::LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };

        let ok = AdjustTokenPrivileges(token, 0, &mut tp, 0, null_mut(), null_mut());
        let err = GetLastError();
        CloseHandle(token);

        // Windows quirk: AdjustTokenPrivileges returns non-zero even if the
        // privilege wasn't assigned! You MUST check GetLastError() == 0 (ERROR_SUCCESS).
        if ok == 0 || err != 0 {
            return Err(format!(
                "Could not enable {privilege_name} (Win32 error {err}). Click 'Unlock Full Control' in the RamIQ sidebar."
            ));
        }
        Ok(())
    }
}

/// Relaunches `ramiq.exe` with Windows UAC elevation ("runas") and `--elevated` handoff flag.
/// Returns `Ok(())` if Windows accepted the elevation request (caller should then exit).
pub fn relaunch_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve current executable path: {e}"))?;
    let verb = to_wide("runas");
    let file = to_wide(&exe.to_string_lossy());
    let params = to_wide("--elevated");

    // ShellExecuteW returns an HINSTANCE > 32 on success
    let res = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if (res as isize) <= 32 {
        return Err(
            "Administrator elevation was cancelled or blocked by Windows UAC.".to_string(),
        );
    }
    Ok(())
}
