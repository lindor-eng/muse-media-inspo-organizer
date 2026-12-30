@echo off
rem Plays the sample, or a clip dropped onto this file. Prints how fast frames came on closing.
set "CLIP=%~1"
if not defined CLIP set "CLIP=%~dp0red-then-blue.mp4"
"%~dp0muse-spike.exe" video "%CLIP%"
pause
