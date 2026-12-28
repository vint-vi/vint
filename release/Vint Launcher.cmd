@echo off
setlocal
if not exist "%~dp0vint-launcher.exe" (
    echo Missing vint-launcher.exe. Extract the complete VINT package.
    pause
    exit /b 1
)
start "" "%~dp0vint-launcher.exe"
exit /b %errorlevel%
