$ErrorActionPreference = 'Stop'
$launch = $env:RVX_OLD
try {
    Wait-Process -Id $env:RVX_PID -ErrorAction SilentlyContinue
    $components = 'standalone'
    $vst = "$env:LOCALAPPDATA\Programs\Common\VST3"
    if ((Test-Path "$vst\RynthVX Plugin.vst3") -or (Test-Path "$vst\RynthVX ARA.vst3")) {
        $components += ',vst3'
    }
    $setup = Start-Process -FilePath $env:RVX_SETUP -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS /COMPONENTS=$components" -WindowStyle Hidden -Wait -PassThru
    if ($setup.ExitCode -ne 0) { throw "Installer exited with code $($setup.ExitCode). Close your DAW and retry." }
    $installed = "$env:LOCALAPPDATA\Programs\RynthVX\rynthvx.exe"
    if ($launch -ne $installed) {
        Copy-Item -LiteralPath $installed -Destination $launch -Force
        Copy-Item -LiteralPath (Join-Path (Split-Path $installed) 'std-resources') -Destination (Split-Path $launch) -Recurse -Force
    }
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
