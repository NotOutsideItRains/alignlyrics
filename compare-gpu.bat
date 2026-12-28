@echo off
rem Times one song on the processor and then on the graphics card. Close AlignLyrics first.
cd /d "%~dp0"
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\alignlyrics-target"
cargo run --release -- compare-gpu
pause
