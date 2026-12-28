@echo off
rem Gathers everything a Linux server needs into one folder. Close AlignLyrics first.
cd /d "%~dp0"
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\alignlyrics-target"
set "OUT=%USERPROFILE%\alignlyrics-move"
echo Close AlignLyrics if it is running, then
pause
cargo build --release || goto :failed
mkdir "%OUT%\settings\helpers" 2>nul
rem The program's source, which the server builds.
for %%D in (src web data examples tests) do robocopy "%%D" "%OUT%\app\%%D" /e /xd node_modules >nul
robocopy . "%OUT%\app" Cargo.toml Cargo.lock build.rs install-server.sh start.sh LINUX.md >nul
robocopy library "%OUT%\library" /e >nul
if errorlevel 8 goto :failed
robocopy "%APPDATA%\alignlyrics" "%OUT%\settings" /e >nul
if errorlevel 8 goto :failed
robocopy "%USERPROFILE%\Downloads\hubertfa-model" "%OUT%\models" hubertfa_pt_mm_s12000_line1_bg1_fp32_webgpu_v2.onnx hubertfa_v007_cmudict.txt mel-roformer.fp16.onnx htdemucs_ft_vocals.onnx >nul
if errorlevel 8 goto :failed
if exist discord-app-id.txt copy /y discord-app-id.txt "%OUT%\settings\" >nul
if exist undertow-url.txt copy /y undertow-url.txt "%OUT%\settings\" >nul
rem So the server can hand Windows members their helper.
"%CARGO_TARGET_DIR%\release\alignlyrics.exe" pack-helper "%OUT%\settings\helpers\alignlyrics-helper-windows.zip" || goto :failed
echo.
echo Done: %OUT%
echo It holds your passwords and keys, so only copy it to your own server. LINUX.md says how.
pause
exit /b 0
:failed
echo.
echo Something went wrong. See the messages above.
pause
exit /b 1
