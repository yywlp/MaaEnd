@echo off
setlocal
set "preview=%~dp0child-session\ParaDesk\ParaDesk.exe"
"%preview%" --start --wait --json | more
"%preview%" --topmost on --json | more
