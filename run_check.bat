@echo off
cd /d "F:\Auralis OS"
cargo check --workspace 2>&1
echo EXIT_CODE=%ERRORLEVEL%
