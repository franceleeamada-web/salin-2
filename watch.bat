@echo off
rem Salin auto-builder: start it and leave it minimized. Builds when
rem target\.build_trigger changes or GitHub Desktop pulls. Log: target\build.log
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0auto_build.ps1" -Watch
