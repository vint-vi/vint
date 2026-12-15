@echo off
setlocal
if not "%~1"=="" goto classic
if not exist "%~dp0vint-launcher.exe" goto classic
start "" "%~dp0vint-launcher.exe"
exit /b %errorlevel%
:classic
powershell.exe -NoLogo -NoProfile -ExecutionPolicy RemoteSigned -File "%~dp0vint.ps1" %*
exit /b %errorlevel%
