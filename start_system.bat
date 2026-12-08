@echo off
title Smart Timetable System Launcher
cd /d "%~dp0"

echo Starting Rust Backend (http://127.0.0.1:8080)...
if exist "backend\target\debug\timetable-backend.exe" (
    start "Timetable Rust Backend" cmd /k "cd /d ""%~dp0backend"" && target\debug\timetable-backend.exe"
) else (
    start "Timetable Rust Backend" powershell -NoExit -Command "$gcc = Get-ChildItem \"$env:LOCALAPPDATA\Microsoft\WinGet\Packages\" -Recurse -Filter 'gcc.exe' -ErrorAction SilentlyContinue | Select-Object -First 1; if ($gcc) { $env:PATH = \"$($gcc.DirectoryName);$env:PATH\" }; Set-Location '%~dp0backend'; cargo +stable-x86_64-pc-windows-gnu run"
)

echo Starting Standalone Frontend (http://127.0.0.1:3000)...
if exist ".venv\Scripts\python.exe" (
    start "Timetable Frontend" cmd /k "cd /d ""%~dp0"" && .venv\Scripts\python.exe -m http.server 3000 -d frontend"
) else (
    start "Timetable Frontend" cmd /k "cd /d ""%~dp0"" && python -m http.server 3000 -d frontend"
)

echo Waiting for servers to become ready...
powershell -NoProfile -Command "for ($i=0; $i -lt 30; $i++) { try { $r = Invoke-WebRequest -Uri 'http://127.0.0.1:3000' -UseBasicParsing -TimeoutSec 1; if ($r.StatusCode -eq 200) { break } } catch {}; Start-Sleep -Milliseconds 500 }"
echo Opening http://127.0.0.1:3000 in default browser...
powershell -NoProfile -Command "Start-Process 'http://127.0.0.1:3000'"
