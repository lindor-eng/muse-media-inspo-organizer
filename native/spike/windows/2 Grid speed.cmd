@echo off
rem Scrolls 10,000 tiles for ten seconds, then prints how smooth it was.
cd /d "%~dp0"
set MUSE_SPIKE_BENCH=10
muse-spike.exe grid pictures
pause
