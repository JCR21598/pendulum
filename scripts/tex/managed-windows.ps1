# Runs the tests of the app's own TeX Live on a CI machine as a user who isn't an administrator, as the
# app's users are. The runner's own account is one, which would hide what needs those rights.
# Only for throwaway machines: it creates a user and opens the checkout to it.
$ErrorActionPreference = "Stop"
$tests = @{}
cargo test -p fake-latexmk --locked --no-run --test managed_tex --test real_tex --test security --message-format=json |
  ForEach-Object { $_ | ConvertFrom-Json } |
  Where-Object { $_.executable -and $_.profile.test } |
  ForEach-Object { $tests[$_.target.name] = $_.executable }
if ($LASTEXITCODE -ne 0 -or $tests.Count -lt 3) { throw "The tests don't compile" }

$password = ConvertTo-SecureString ("Aa1-" + [guid]::NewGuid().ToString("N").Substring(0, 16)) -AsPlainText -Force
New-LocalUser texuser -Password $password | Out-Null
Add-LocalGroupMember -Group Users -Member texuser
icacls $PWD /grant "texuser:(OI)(CI)RX" /Q | Out-Null
$shared = "C:\managed-tex"
New-Item -ItemType Directory $shared | Out-Null
icacls $shared /grant "texuser:(OI)(CI)M" /Q | Out-Null

# The new user gets the runner's environment, so what is personal in it is set again.
@"
@echo off
set USERPROFILE=C:\Users\texuser
set APPDATA=C:\Users\texuser\AppData\Roaming
set LOCALAPPDATA=C:\Users\texuser\AppData\Local
set TEMP=%LOCALAPPDATA%\Temp
set TMP=%TEMP%
set PATH=C:\msys64\ucrt64\bin;C:\Windows\System32;C:\Windows;C:\Windows\System32\WindowsPowerShell\v1.0
set PENDULUM_MANAGED_TEX=%LOCALAPPDATA%\Pendulum Test
set PENDULUM_REQUIRE_TEX=1
set PENDULUM_REQUIRE_BIBER=1
whoami /groups | findstr /C:"S-1-5-32-544" && echo The user is an administrator && exit /b 1
"$($tests.managed_tex)" installs --ignored --nocapture || exit /b 1
"$($tests.managed_tex)" extends --ignored --nocapture || exit /b 1
set FAILED=0
"$($tests.real_tex)" --nocapture || set FAILED=1
"$($tests.security)" --nocapture --include-ignored || set FAILED=1
"$($tests.managed_tex)" replaces --ignored --nocapture || set FAILED=1
exit /b %FAILED%
"@ | Set-Content -Encoding ascii "$shared\run.cmd"

$cred = New-Object pscredential("texuser", $password)
$run = Start-Process cmd.exe -ArgumentList "/c $shared\run.cmd > $shared\log.txt 2>&1" -Credential $cred `
  -LoadUserProfile -WorkingDirectory $PWD -Wait -PassThru
Get-Content "$shared\log.txt"
exit $run.ExitCode
