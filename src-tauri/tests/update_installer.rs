// Test the production script builder without loading the GUI crate or an installer.
#[path = "../src/update_installer.rs"]
mod update_installer;

use std::path::Path;
use update_installer::installer_script;

#[test]
fn paths_are_literal_and_parent_wait_precedes_shell_execute() {
    let script = installer_script(1234, Path::new(r"C:\临时 空间\O'Brien & %TEMP% $x ` (setup).exe"),
        Path::new(r"D:\应用 & tools\SessionDock.exe"), true, Path::new(r"C:\日志\app.log"));
    assert!(script.contains("$setup.FileName = 'C:\\临时 空间\\O''Brien & %TEMP% $x ` (setup).exe'"));
    assert!(script.contains("$restart.FileName = 'D:\\应用 & tools\\SessionDock.exe'"));
    assert!(script.contains("$setup.UseShellExecute = $true"));
    assert!(script.contains("$setup.Arguments = '/S'"));
    assert!(script.find("Get-Process -Id 1234").unwrap() < script.find("$parent.WaitForExit()").unwrap());
    assert!(script.find("$parent.WaitForExit()").unwrap() < script.find("::Start($setup)").unwrap());
    assert!(script.find("$process.WaitForExit()").unwrap() < script.find("$process.ExitCode -ne 0").unwrap());
    assert!(script.find("$process.ExitCode -ne 0").unwrap() < script.find("::Start($restart)").unwrap());
    assert!(script.contains("Add-Content -LiteralPath $log"));
    assert!(!script.contains("cmd.exe"));
}

#[test]
fn setup_fallback_waits_and_logs_but_preserves_interactive_install() {
    let script = installer_script(42, Path::new(r"C:\setup.exe"), Path::new(r"C:\app.exe"), false, Path::new(r"C:\app.log"));
    assert!(script.contains("$parent.WaitForExit()"));
    assert!(script.contains("$setup.UseShellExecute = $true"));
    assert!(script.contains("$process.WaitForExit()"));
    assert!(!script.contains("/S"));
    assert!(!script.contains("$restart"));
    assert!(script.contains("Installer exited with code"));
    assert!(script.contains("exit 1"));
}

// Run the generated PowerShell with fake process objects. This exercises literal parsing,
// ordering and exception/exit-code handling without starting an installer or exiting the app.
#[cfg(windows)]
#[test]
fn powershell_executes_literals_and_only_restarts_after_success() {
    use std::{fs, process::Command};
    let dir = std::env::temp_dir().join(format!("sessiondock-installer-test-{}-{}",
        std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let _cleanup = Cleanup(dir.clone());
    for (silent, code, fail_start, fail_restart, expected_success, expected_restart) in [
        (true, 0, false, false, true, true),
        (true, 2, false, false, false, false),
        (true, 0, true, false, false, false),
        (true, 0, false, true, false, false),
        (false, 0, false, false, true, false),
        (false, 7, false, false, false, false),
    ] {
        let log = dir.join("failure.log");
        let _ = fs::remove_file(&log);
        let generated = installer_script(1234,
            Path::new(r"C:\临时 空间\O'Brien & %TEMP% $x ` (setup).exe"),
            Path::new(r"D:\应用 & tools\SessionDock.exe"), silent, &log)
            .replace("Get-Process", "Get-TestParent")
            .replace("[void][System.Diagnostics.Process]::Start($restart)", "[void](Start-TestProcess $restart)")
            .replace("[System.Diagnostics.Process]::Start", "Start-TestProcess");
        let harness = r#"
$ErrorActionPreference = 'Stop'
$global:parentWaited = $false
$global:installerWaited = $false
function Get-TestParent {
    param($Id, $ErrorAction)
    if ($Id -ne 1234) { throw 'wrong PID' }
    $parent = New-Object PSObject
    $parent | Add-Member ScriptMethod WaitForExit { $global:parentWaited = $true }
    return $parent
}
function Start-TestProcess($info) {
    if (!$global:parentWaited) { throw 'parent still running' }
    if (!$info.UseShellExecute) { throw 'ShellExecute required for UAC' }
    if ($info.FileName -eq 'D:\应用 & tools\SessionDock.exe') {
        if (!$global:installerWaited) { throw 'installer still running' }
        if (@FAIL_RESTART@) { throw 'mock restart failure' }
        Write-Host 'RESTARTED'
        return $null
    }
    if ($info.FileName -cne 'C:\临时 空间\O''Brien & %TEMP% $x ` (setup).exe') { throw 'path corrupted' }
    if ($info.Arguments -cne '@ARGS@') { throw 'wrong installer arguments' }
    if (@FAIL_START@) { throw 'mock launch failure' }
    $process = New-Object PSObject -Property @{ ExitCode = @CODE@ }
    $process | Add-Member ScriptMethod WaitForExit { $global:installerWaited = $true }
    return $process
}
"#.replace("@CODE@", &code.to_string())
            .replace("@FAIL_START@", if fail_start { "$true" } else { "$false" })
            .replace("@FAIL_RESTART@", if fail_restart { "$true" } else { "$false" })
            .replace("@ARGS@", if silent { "/S" } else { "" });
        let file = dir.join("test.ps1");
        fs::write(&file, format!("\u{feff}{harness}\n{generated}")).unwrap();
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&file).output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.success(), expected_success,
            "silent={silent}, code={code}, start={fail_start}, restart={fail_restart}: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr));
        assert_eq!(stdout.contains("RESTARTED"), expected_restart);
        assert_eq!(log.exists(), !expected_success);
        if !expected_success {
            let message = fs::read_to_string(&log).unwrap();
            let expected = if fail_start { "mock launch failure" }
                else if fail_restart { "mock restart failure" }
                else { "Installer exited with code" };
            assert!(message.contains(expected), "{message}");
        }
    }
}
