$ErrorActionPreference = 'Stop'
$launch = $env:RVX_OLD
try {
    Wait-Process -Id $env:RVX_PID -ErrorAction SilentlyContinue
    $components = 'standalone'
    foreach ($vst in "$env:CommonProgramFiles\VST3", "$env:LOCALAPPDATA\Programs\Common\VST3") {
        if ((Test-Path "$vst\RynthVX Plugin.vst3") -or (Test-Path "$vst\RynthVX ARA.vst3")) {
            $components += ',vst3'
            break
        }
    }
    $setup = Start-Process -Verb RunAs -FilePath $env:RVX_SETUP -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS /COMPONENTS=$components" -WindowStyle Hidden -Wait -PassThru
    if ($setup.ExitCode -ne 0) { throw "Installer exited with code $($setup.ExitCode)." }
    $launch = "$env:ProgramFiles\RynthVX\rynthvx.exe"
} catch {
    (New-Object -ComObject WScript.Shell).Popup($_.Exception.Message, 0, 'RynthVX update failed', 16)
} finally {
    Remove-Item -LiteralPath $env:RVX_SETUP -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $env:RVX_DIR -ErrorAction SilentlyContinue
    if ($env:RVX_PROJECT) {
        Start-Process -FilePath $launch -ArgumentList ('"' + $env:RVX_PROJECT + '"')
    } else {
        Start-Process -FilePath $launch
    }
}
