@echo off
rem Builds AlignLyrics if needed, starts it and opens it in the browser.
cd /d "%~dp0"
rem Keeps the large build folder out of OneDrive.
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\alignlyrics-target"
cargo run --release -- serve --open --lan
pause
