@echo off
rem One Salin build, the same way watch.bat builds. Log: target\build.log
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0auto_build.ps1"
exit /b %ERRORLEVEL%
