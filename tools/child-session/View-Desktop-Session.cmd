@echo off
setlocal
set "preview=%~dp0child-session\ParaDesk\ParaDesk.exe"
"%preview%" --view-only on --json | more
"%preview%" --start --wait --json | more
"%preview%" --topmost on --json | more
