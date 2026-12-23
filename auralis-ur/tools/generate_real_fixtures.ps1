# Builds the "real toolchain output" fixtures (genuine ELF64 and PE32+
# binaries emitted by rustc/LLD, as opposed to the synthetic header fixtures
# from generate_fixtures.ps1).
#
# Requires rustc with the x86_64-unknown-none and x86_64-pc-windows-gnu
# targets installed. Works on Windows PowerShell 5.1+.
#
# Usage (from repository root):
#   powershell -NoProfile -ExecutionPolicy Bypass -File auralis-ur\tools\generate_real_fixtures.ps1

param([string]$OutDir = (Join-Path $PSScriptRoot '..\tests\fixtures'))

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$sysroot = (& rustc --print sysroot).Trim()
$lld = Get-ChildItem -Path (Join-Path $sysroot 'lib\rustlib') -Recurse -Filter 'rust-lld.exe' |
    Select-Object -First 1
if (-not $lld) {
    throw 'rust-lld.exe not found under the rustc sysroot'
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ('aur-real-fixtures-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tmp | Out-Null

try {
    $elfObj = Join-Path $tmp 'elf64_x86_64_real.o'
    & rustc --target x86_64-unknown-none --emit=obj -C panic=abort -O `
        -o $elfObj (Join-Path $PSScriptRoot 'real_elf.rs')
    if ($LASTEXITCODE -ne 0) { throw 'rustc failed for real_elf.rs' }
    & $lld.FullName -flavor gnu -m elf_x86_64 -o (Join-Path $OutDir 'elf64_x86_64_real_executable') $elfObj -e _start
    if ($LASTEXITCODE -ne 0) { throw 'rust-lld failed for ELF executable' }
    & $lld.FullName -flavor gnu -m elf_x86_64 -shared -o (Join-Path $OutDir 'elf64_x86_64_real_shared.so') $elfObj
    if ($LASTEXITCODE -ne 0) { throw 'rust-lld failed for ELF shared object' }
    Copy-Item $elfObj (Join-Path $OutDir 'elf64_x86_64_real.o') -Force

    $peObj = Join-Path $tmp 'pe64_real.obj'
    & rustc --target x86_64-pc-windows-gnu --emit=obj -C panic=abort -O `
        -o $peObj (Join-Path $PSScriptRoot 'real_pe.rs')
    if ($LASTEXITCODE -ne 0) { throw 'rustc failed for real_pe.rs' }
    & $lld.FullName -flavor link /entry:mainCRTStartup /subsystem:console /nodefaultlib `
        "/out:$(Join-Path $OutDir 'pe32plus_x86_64_real.exe')" $peObj
    if ($LASTEXITCODE -ne 0) { throw 'rust-lld failed for PE executable' }
    & $lld.FullName -flavor link /dll /noentry /nodefaultlib `
        "/out:$(Join-Path $OutDir 'pe32plus_x86_64_real.dll')" $peObj
    if ($LASTEXITCODE -ne 0) { throw 'rust-lld failed for PE DLL' }
    # lld emits an import library alongside /dll output; not needed as a fixture.
    Remove-Item (Join-Path $OutDir 'pe32plus_x86_64_real.lib') -ErrorAction SilentlyContinue

    # AppImage is an ELF image carrying "AI" + type byte at EI_PAD offset 8.
    # This fixture is a real ELF64 executable with only that marker patched in;
    # it is not a runnable AppImage (no embedded SquashFS payload).
    $appImage = [IO.File]::ReadAllBytes((Join-Path $OutDir 'elf64_x86_64_real_executable'))
    $appImage[8] = 0x41; $appImage[9] = 0x49; $appImage[10] = 0x02
    [IO.File]::WriteAllBytes((Join-Path $OutDir 'appimage64_x86_64_synthetic.appimage'), $appImage)
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

Write-Output "real fixtures written to $OutDir"
