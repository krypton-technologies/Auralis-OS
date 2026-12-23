# Generates deterministic synthetic test fixtures for auralis-ur detection tests.
#
# Most fixtures are minimal structural examples built directly from format
# specifications (marked "synthetic" in tests/fixtures/README.md). ZIP-based
# fixtures are produced with .NET's ZipArchive so their central directory and
# local headers are genuine ZIP structures.
#
# Usage (from repository root):
#   pwsh -NoProfile -File auralis-ur\tools\generate_fixtures.ps1

param([string]$OutDir = (Join-Path $PSScriptRoot '..\tests\fixtures'))

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Set-U16LE([byte[]]$b, [int]$o, [uint64]$v) {
    $b[$o] = [byte]($v -band 0xFF)
    $b[$o + 1] = [byte](($v -shr 8) -band 0xFF)
}
function Set-U16BE([byte[]]$b, [int]$o, [uint64]$v) {
    $b[$o] = [byte](($v -shr 8) -band 0xFF)
    $b[$o + 1] = [byte]($v -band 0xFF)
}
function Set-U32LE([byte[]]$b, [int]$o, [long]$v) {
    $u = [uint64]($v -band [long]4294967295)
    for ($i = 0; $i -lt 4; $i++) { $b[$o + $i] = [byte](($u -shr (8 * $i)) -band 0xFF) }
}
function Set-U32BE([byte[]]$b, [int]$o, [long]$v) {
    $u = [uint64]($v -band [long]4294967295)
    for ($i = 0; $i -lt 4; $i++) { $b[$o + $i] = [byte](($u -shr (8 * (3 - $i))) -band 0xFF) }
}
function Set-U64LE([byte[]]$b, [int]$o, [uint64]$v) {
    for ($i = 0; $i -lt 8; $i++) { $b[$o + $i] = [byte](($v -shr (8 * $i)) -band 0xFF) }
}
function Set-U64BE([byte[]]$b, [int]$o, [uint64]$v) {
    for ($i = 0; $i -lt 8; $i++) { $b[$o + $i] = [byte](($v -shr (8 * (7 - $i))) -band 0xFF) }
}
function Set-Ascii([byte[]]$b, [int]$o, [string]$s) {
    $bytes = [Text.Encoding]::ASCII.GetBytes($s)
    [Array]::Copy($bytes, 0, $b, $o, $bytes.Length)
}
function Write-Fixture([string]$name, [byte[]]$bytes) {
    [IO.File]::WriteAllBytes((Join-Path $OutDir $name), $bytes)
}

# --- PE -------------------------------------------------------------------

function New-PeImage([bool]$is64, [int]$machine, [int]$characteristics, [int]$entryRva) {
    $pe = 0x80
    $opt = $pe + 24
    $optSize = if ($is64) { 240 } else { 224 }
    $sec = $opt + $optSize
    $b = [byte[]]::new(0x600)
    Set-Ascii $b 0 'MZ'
    Set-U32LE $b 0x3C $pe
    Set-Ascii $b $pe 'PE'
    Set-U16LE $b ($pe + 4) $machine
    Set-U16LE $b ($pe + 6) 1
    Set-U16LE $b ($pe + 20) $optSize
    Set-U16LE $b ($pe + 22) $characteristics
    Set-U16LE $b $opt $(if ($is64) { 0x20B } else { 0x10B })
    Set-U32LE $b ($opt + 16) $entryRva
    if ($is64) {
        Set-U64LE $b ($opt + 24) 0x140000000
    } else {
        Set-U32LE $b ($opt + 28) 0x400000
    }
    Set-U32LE $b ($opt + 32) 0x1000
    Set-U32LE $b ($opt + 36) 0x200
    Set-U32LE $b ($opt + 56) 0x2000
    Set-U32LE $b ($opt + 60) 0x400
    Set-U16LE $b ($opt + 68) 3
    if ($is64) {
        Set-U32LE $b ($opt + 108) 16
    } else {
        Set-U32LE $b ($opt + 92) 16
    }
    Set-Ascii $b $sec '.text'
    Set-U32LE $b ($sec + 8) 0x100
    Set-U32LE $b ($sec + 12) 0x1000
    Set-U32LE $b ($sec + 16) 0x200
    Set-U32LE $b ($sec + 20) 0x400
    Set-U32LE $b ($sec + 36) 0x60000020
    return ,$b
}

$pe32 = New-PeImage $false 0x14c 0x0102 0x1000
$pe64 = New-PeImage $true 0x8664 0x0022 0x1000
$peDll = New-PeImage $true 0xaa64 0x2022 0x1000
Write-Fixture 'pe32_x86.exe' $pe32
Write-Fixture 'pe32plus_x86_64_synthetic.exe' $pe64
Write-Fixture 'pe32plus_arm64_dll.dll' $peDll

$truncatedPe = [byte[]]::new(0x90)
[Array]::Copy($pe32, 0, $truncatedPe, 0, $truncatedPe.Length)
Write-Fixture 'malformed_pe_truncated_header.exe' $truncatedPe

$badMagicPe = [byte[]]$pe32.Clone()
Set-U16LE $badMagicPe (0x80 + 24) 0x999
Write-Fixture 'malformed_pe_bad_optional_magic.exe' $badMagicPe

$badSectionPe = [byte[]]$pe64.Clone()
$sec = 0x80 + 24 + 240
Set-U32LE $badSectionPe ($sec + 20) 0x500
Write-Fixture 'malformed_pe_section_out_of_bounds.exe' $badSectionPe

# --- ELF ------------------------------------------------------------------

# Synthetic ELF32 ARM executable with one PT_LOAD program header.
$elf32 = [byte[]]::new(0x100)
$elf32[0] = 0x7F; $elf32[1] = 0x45; $elf32[2] = 0x4C; $elf32[3] = 0x46
$elf32[4] = 1; $elf32[5] = 1; $elf32[6] = 1
Set-U16LE $elf32 16 2
Set-U16LE $elf32 18 40
Set-U32LE $elf32 20 1
Set-U32LE $elf32 24 0x10000
Set-U32LE $elf32 28 52
Set-U16LE $elf32 40 52
Set-U16LE $elf32 42 32
Set-U16LE $elf32 44 1
Set-U16LE $elf32 46 40
Set-U32LE $elf32 52 1
Set-U32LE $elf32 56 0
Set-U32LE $elf32 60 0x10000
Set-U32LE $elf32 64 0x10000
Set-U32LE $elf32 68 0x100
Set-U32LE $elf32 72 0x100
Set-U32LE $elf32 76 5
Set-U32LE $elf32 80 0x1000
Write-Fixture 'elf32_arm' $elf32

# Synthetic big-endian ELF64 PowerPC64 relocatable object.
$elf64be = [byte[]]::new(64)
$elf64be[0] = 0x7F; $elf64be[1] = 0x45; $elf64be[2] = 0x4C; $elf64be[3] = 0x46
$elf64be[4] = 2; $elf64be[5] = 2; $elf64be[6] = 1
Set-U16BE $elf64be 16 1
Set-U16BE $elf64be 18 21
Set-U32BE $elf64be 20 1
Set-U16BE $elf64be 52 64
Write-Fixture 'elf64_ppc64_be.o' $elf64be

# Synthetic ELF64 whose program header table extends past EOF.
$badElfPh = [byte[]]::new(70)
$badElfPh[0] = 0x7F; $badElfPh[1] = 0x45; $badElfPh[2] = 0x4C; $badElfPh[3] = 0x46
$badElfPh[4] = 2; $badElfPh[5] = 1; $badElfPh[6] = 1
Set-U16LE $badElfPh 16 2
Set-U16LE $badElfPh 18 62
Set-U32LE $badElfPh 20 1
Set-U64LE $badElfPh 24 0x401000
Set-U64LE $badElfPh 32 64
Set-U16LE $badElfPh 52 64
Set-U16LE $badElfPh 54 56
Set-U16LE $badElfPh 56 1
Set-U16LE $badElfPh 58 64
Write-Fixture 'malformed_elf_truncated_program_headers' $badElfPh

$badElfClass = [byte[]]::new(64)
$badElfClass[0] = 0x7F; $badElfClass[1] = 0x45; $badElfClass[2] = 0x4C; $badElfClass[3] = 0x46
$badElfClass[4] = 3; $badElfClass[5] = 1; $badElfClass[6] = 1
Write-Fixture 'malformed_elf_bad_class' $badElfClass

# --- Mach-O ---------------------------------------------------------------

function New-MachoThin64LE([uint32]$cputype, [uint32]$filetype, [bool]$withMain) {
    $len = if ($withMain) { 56 } else { 32 }
    $b = [byte[]]::new($len)
    $b[0] = 0xCF; $b[1] = 0xFA; $b[2] = 0xED; $b[3] = 0xFE
    Set-U32LE $b 4 $cputype
    Set-U32LE $b 8 3
    Set-U32LE $b 12 $filetype
    if ($withMain) {
        Set-U32LE $b 16 1
        Set-U32LE $b 20 24
        Set-U32LE $b 32 0x80000028
        Set-U32LE $b 36 24
        Set-U64LE $b 40 0x1000
        Set-U64LE $b 48 0x800000
    }
    return ,$b
}

$macho64x64 = New-MachoThin64LE 0x01000007 2 $true
$macho64arm = New-MachoThin64LE 0x0100000C 2 $true
$macho64dylib = New-MachoThin64LE 0x0100000C 6 $false
Write-Fixture 'macho64_x86_64_exec_synthetic' $macho64x64
Write-Fixture 'macho64_arm64_dylib_synthetic' $macho64dylib

$macho32be = [byte[]]::new(28)
$macho32be[0] = 0xFE; $macho32be[1] = 0xED; $macho32be[2] = 0xFA; $macho32be[3] = 0xCE
Set-U32BE $macho32be 4 18
Set-U32BE $macho32be 12 1
Write-Fixture 'macho32_ppc_be.o' $macho32be

$badMachoCmds = [byte[]]$macho64x64.Clone()
Set-U32LE $badMachoCmds 36 16
Write-Fixture 'malformed_macho_bad_load_commands' $badMachoCmds

# Synthetic fat Mach-O wrapping the two x86_64/arm64 executable slices.
$fat = [byte[]]::new(0x238)
$fat[0] = 0xCA; $fat[1] = 0xFE; $fat[2] = 0xBA; $fat[3] = 0xBE
Set-U32BE $fat 4 2
Set-U32BE $fat 8 0x01000007
Set-U32BE $fat 12 3
Set-U32BE $fat 16 0x100
Set-U32BE $fat 20 $macho64x64.Length
Set-U32BE $fat 24 12
Set-U32BE $fat 28 0x0100000C
Set-U32BE $fat 32 3
Set-U32BE $fat 36 0x200
Set-U32BE $fat 40 $macho64arm.Length
Set-U32BE $fat 44 12
[Array]::Copy($macho64x64, 0, $fat, 0x100, $macho64x64.Length)
[Array]::Copy($macho64arm, 0, $fat, 0x200, $macho64arm.Length)
Write-Fixture 'macho_fat_universal' $fat

$javaClass = [byte[]]::new(16)
$javaClass[0] = 0xCA; $javaClass[1] = 0xFE; $javaClass[2] = 0xBA; $javaClass[3] = 0xBE
$javaClass[6] = 0x00; $javaClass[7] = 0x34
Set-U16BE $javaClass 8 0x10
Write-Fixture 'java_class.cafebabe' $javaClass

# --- ZIP / APK / APKS / XAPK ---------------------------------------------

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function New-ZipFixture([string]$name, $entries) {
    $path = Join-Path $OutDir $name
    $fs = [IO.File]::Open($path, [IO.FileMode]::Create)
    try {
        $zip = [IO.Compression.ZipArchive]::new($fs, [IO.Compression.ZipArchiveMode]::Create, $false)
        try {
            foreach ($entry in $entries) {
                $item = $zip.CreateEntry($entry.Name, [IO.Compression.CompressionLevel]::Optimal)
                $stream = $item.Open()
                try {
                    $data = [byte[]]$entry.Data
                    $stream.Write($data, 0, $data.Length)
                } finally {
                    $stream.Dispose()
                }
            }
        } finally {
            $zip.Dispose()
        }
    } finally {
        $fs.Dispose()
    }
}

function Ascii-Bytes([string]$s) { return ,([Text.Encoding]::ASCII.GetBytes($s)) }
function Bytes([int[]]$values) {
    $b = [byte[]]::new($values.Length)
    for ($i = 0; $i -lt $values.Length; $i++) { $b[$i] = [byte]$values[$i] }
    return ,$b
}

New-ZipFixture 'apk_valid.apk' @(
    @{ Name = 'AndroidManifest.xml'; Data = (Bytes @(0x03, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00)) }
    @{ Name = 'classes.dex'; Data = (Ascii-Bytes "dex`n035`0") }
    @{ Name = 'resources.arsc'; Data = (Bytes @(0x02, 0x00, 0x0C, 0x00)) }
    @{ Name = 'META-INF/MANIFEST.MF'; Data = (Ascii-Bytes "Manifest-Version: 1.0`n") }
)

New-ZipFixture 'apks_valid.apks' @(
    @{ Name = 'toc.pb'; Data = (Bytes @(0x0A, 0x04, 0x08, 0x01, 0x10, 0x02)) }
    @{ Name = 'base.apk'; Data = (Ascii-Bytes 'dummy base apk entry') }
    @{ Name = 'split_config.arm64_v8a.apk'; Data = (Ascii-Bytes 'dummy split apk entry') }
)

New-ZipFixture 'xapk_valid.xapk' @(
    @{ Name = 'manifest.json'; Data = (Ascii-Bytes '{"package_name":"com.example.app"}') }
    @{ Name = 'com.example.app.apk'; Data = (Ascii-Bytes 'dummy apk entry') }
    @{ Name = 'icon.png'; Data = (Bytes @(0x89, 0x50, 0x4E, 0x47)) }
)

New-ZipFixture 'zip_plain.zip' @(
    @{ Name = 'readme.txt'; Data = (Ascii-Bytes 'plain zip fixture') }
    @{ Name = 'notes/data.bin'; Data = (Bytes @(1, 2, 3, 4, 5)) }
)

New-ZipFixture 'zip_empty.zip' @()

$apkBytes = [IO.File]::ReadAllBytes((Join-Path $OutDir 'apk_valid.apk'))
$truncatedZip = [byte[]]::new(20)
[Array]::Copy($apkBytes, 0, $truncatedZip, 0, $truncatedZip.Length)
Write-Fixture 'malformed_zip_truncated.apk' $truncatedZip

$zipBytes = [IO.File]::ReadAllBytes((Join-Path $OutDir 'zip_plain.zip'))
$badZip = [byte[]]$zipBytes.Clone()
$eocd = $badZip.Length - 22
# Corrupt the central directory offset in the EOCD record.
Set-U32LE $badZip ($eocd + 16) 0xFFFF0000
Write-Fixture 'malformed_zip_bad_central_directory.zip' $badZip

# --- ar / Debian package --------------------------------------------------

function ConvertTo-ArMember([string]$name, [byte[]]$data) {
    $header = $name.PadRight(16) + '0'.PadRight(12) + '0'.PadRight(6) + '0'.PadRight(6) +
        '100644  ' + $data.Length.ToString().PadLeft(10) + '`' + "`n"
    $headerBytes = [Text.Encoding]::ASCII.GetBytes($header)
    $padded = $data.Length % 2
    $result = [byte[]]::new($headerBytes.Length + $data.Length + $padded)
    [Array]::Copy($headerBytes, 0, $result, 0, $headerBytes.Length)
    [Array]::Copy($data, 0, $result, $headerBytes.Length, $data.Length)
    if ($padded -eq 1) { $result[$result.Length - 1] = 0x0A }
    return ,$result
}

$ms = [IO.MemoryStream]::new()
$arMagic = [Text.Encoding]::ASCII.GetBytes("!<arch>`n")
$ms.Write($arMagic, 0, $arMagic.Length)
$debMembers = @(
    (ConvertTo-ArMember 'debian-binary' (Ascii-Bytes "2.0`n"))
    (ConvertTo-ArMember 'control.tar.gz' (Bytes @(0x1F, 0x8B, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00)))
    (ConvertTo-ArMember 'data.tar.xz' (Bytes @(0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00, 0x00, 0x04)))
)
foreach ($member in $debMembers) { $ms.Write($member, 0, $member.Length) }
Write-Fixture 'deb_valid.deb' $ms.ToArray()
$ms.Dispose()

# Valid ar archive that is not a Debian package.
$ms = [IO.MemoryStream]::new()
$ms.Write($arMagic, 0, $arMagic.Length)
$member = ConvertTo-ArMember 'readme.txt' (Ascii-Bytes 'plain ar member')
$ms.Write($member, 0, $member.Length)
Write-Fixture 'ar_valid_non_deb.a' $ms.ToArray()
$ms.Dispose()

# Deb-like archive whose debian-binary member declares an unsupported version.
$ms = [IO.MemoryStream]::new()
$ms.Write($arMagic, 0, $arMagic.Length)
$debBadMembers = @(
    (ConvertTo-ArMember 'debian-binary' (Ascii-Bytes "3.0`n"))
    (ConvertTo-ArMember 'control.tar.gz' (Bytes @(0x1F, 0x8B, 0x08, 0x00)))
    (ConvertTo-ArMember 'data.tar.gz' (Bytes @(0x1F, 0x8B, 0x08, 0x00)))
)
foreach ($member in $debBadMembers) { $ms.Write($member, 0, $member.Length) }
Write-Fixture 'malformed_deb_bad_version.deb' $ms.ToArray()
$ms.Dispose()

# Empty ar archive (valid zero-member archive, not a Debian package).
Write-Fixture 'ar_empty_valid.a' (Ascii-Bytes "!<arch>`n")

# Truncated ar archive: magic followed by an incomplete member header.
Write-Fixture 'malformed_ar_partial_header.a' (Ascii-Bytes "!<arch>`npartial")

# --- RPM ------------------------------------------------------------------

$rpm = [byte[]]::new(112)
$rpm[0] = 0xED; $rpm[1] = 0xAB; $rpm[2] = 0xEE; $rpm[3] = 0xDB
$rpm[4] = 3
$rpm[5] = 0
Set-U16BE $rpm 6 0
Set-U16BE $rpm 8 1
Set-Ascii $rpm 10 'fixture-1.0-1'
Set-U16BE $rpm 76 1
Set-U16BE $rpm 78 5
$rpm[96] = 0x8E; $rpm[97] = 0xAD; $rpm[98] = 0xE8; $rpm[99] = 0x01
Set-U32BE $rpm (96 + 8) 0
Set-U32BE $rpm (96 + 12) 0
Write-Fixture 'rpm_valid.rpm' $rpm

# --- OLE Compound File Binary ---------------------------------------------

$cfb = [byte[]]::new(1536)
for ($i = 0; $i -lt $cfb.Length; $i++) { $cfb[$i] = 0xFF }
$sig = Bytes @(0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1)
[Array]::Copy($sig, 0, $cfb, 0, 8)
for ($i = 8; $i -lt 76; $i++) { $cfb[$i] = 0 }
Set-U16LE $cfb 24 0x003E
Set-U16LE $cfb 26 3
Set-U16LE $cfb 28 0xFFFE
Set-U16LE $cfb 30 9
Set-U16LE $cfb 32 6
Set-U32LE $cfb 40 0
Set-U32LE $cfb 44 1
Set-U32LE $cfb 48 1
Set-U32LE $cfb 52 0
Set-U32LE $cfb 56 4096
Set-U32LE $cfb 60 0xFFFFFFFE
Set-U32LE $cfb 64 0
Set-U32LE $cfb 68 0xFFFFFFFE
Set-U32LE $cfb 72 0
Set-U32LE $cfb 76 0
for ($i = 1; $i -lt 109; $i++) { Set-U32LE $cfb (76 + $i * 4) 0xFFFFFFFF }
# FAT sector (sector 0 at offset 512).
Set-U32LE $cfb 512 0xFFFFFFFD
Set-U32LE $cfb 516 0xFFFFFFFE
# Directory sector (sector 1 at offset 1024) with a Root Entry.
$rootName = [Text.Encoding]::Unicode.GetBytes("Root Entry`0")
[Array]::Copy($rootName, 0, $cfb, 1024, $rootName.Length)
Set-U16LE $cfb (1024 + 64) 22
$cfb[1024 + 66] = 5
$cfb[1024 + 67] = 1
Set-U32LE $cfb (1024 + 116) 0xFFFFFFFE
Write-Fixture 'cfb_valid.cfb' $cfb

# --- XAR ------------------------------------------------------------------

$xar = [byte[]]::new(36)
Set-Ascii $xar 0 'xar!'
Set-U16BE $xar 4 28
Set-U16BE $xar 6 1
Set-U64BE $xar 8 8
Set-U64BE $xar 16 128
Set-U32BE $xar 24 0
Set-Ascii $xar 28 'tocbytes'
Write-Fixture 'xar_valid.pkg' $xar

# --- DMG ------------------------------------------------------------------

$dmg = [byte[]]::new(1024)
$trailer = 512
Set-Ascii $dmg $trailer 'koly'
Set-U32BE $dmg ($trailer + 4) 4
Set-U32BE $dmg ($trailer + 8) 512
Set-U64BE $dmg ($trailer + 24) 0
Set-U64BE $dmg ($trailer + 32) 512
Set-U64BE $dmg ($trailer + 216) 0
Set-U64BE $dmg ($trailer + 224) 0
Set-U64BE $dmg ($trailer + 492) 1
Write-Fixture 'dmg_valid.dmg' $dmg

$badDmg = [byte[]]$dmg.Clone()
Set-U32BE $badDmg ($trailer + 4) 3
Write-Fixture 'malformed_dmg_bad_version.dmg' $badDmg

# --- Unknown / empty / extension spoofing --------------------------------

$unknown = [byte[]]::new(64)
for ($i = 0; $i -lt $unknown.Length; $i++) { $unknown[$i] = [byte]((0xA0 + $i) -band 0xFF) }
Write-Fixture 'unknown.bin' $unknown
Write-Fixture 'empty.bin' ([byte[]]::new(0))

# Detection must ignore file extensions: valid PE bytes with a .txt name and
# plain text with an .exe name.
Write-Fixture 'spoofed_pe_as_text.txt' $pe64
Write-Fixture 'spoofed_text_as_exe.exe' (Ascii-Bytes "This is not an executable.`n")

Write-Output "fixtures written to $OutDir"
