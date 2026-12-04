//! Post-exit installer script construction, independent of Tauri for integration tests.
use std::path::Path;

fn literal(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "''"))
}

pub fn installer_script(
    pid: u32,
    installer: &Path,
    current_exe: &Path,
    silent: bool,
    log: &Path,
) -> String {
    let arguments = if silent { "$setup.Arguments = '/S'" } else { "" };
    let restart = if silent {
        format!(
            "$restart = New-Object System.Diagnostics.ProcessStartInfo\n    $restart.FileName = {}\n    $restart.UseShellExecute = $true\n    [void][System.Diagnostics.Process]::Start($restart)",
            literal(current_exe)
        )
    } else {
        String::new()
    };
    format!(
        r#"$ErrorActionPreference = 'Stop'
$log = {log}
try {{
    # An already exited parent is safe.
    $parent = Get-Process -Id {pid} -ErrorAction SilentlyContinue
    if ($null -ne $parent) {{ $parent.WaitForExit() }}
    $setup = New-Object System.Diagnostics.ProcessStartInfo
    $setup.FileName = {installer}
    $setup.UseShellExecute = $true
    {arguments}
    $process = [System.Diagnostics.Process]::Start($setup)
    if ($null -eq $process) {{ throw 'Installer did not return a process handle' }}
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) {{ throw "Installer exited with code $($process.ExitCode)" }}
    {restart}
}} catch {{
    $line = '[{{0}}] Update installer/restart failed: {{1}}' -f [DateTime]::UtcNow.ToString('o'), $_.Exception.Message
    Add-Content -LiteralPath $log -Value $line -Encoding UTF8
    exit 1
}}
"#,
        log = literal(log),
        installer = literal(installer),
    )
}
