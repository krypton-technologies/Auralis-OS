//! Pure validation of the Limine configuration used by boot images.

/// File name of the kernel ELF inside the boot filesystem (8.3 form).
pub const KERNEL_FILE_NAME: &str = "KERNEL.ELF";
/// Limine path of the kernel ELF.
pub const KERNEL_PATH: &str = "boot():/KERNEL.ELF";
/// Limine configuration file name.
pub const LIMINE_CONFIG_FILE: &str = "limine.conf";
/// Limine BIOS stage 2 file name required on the boot volume for BIOS boot.
pub const LIMINE_BIOS_SYS_FILE: &str = "limine-bios.sys";
/// Limine UEFI x86_64 executable file name.
pub const BOOTX64_FILE_NAME: &str = "BOOTX64.EFI";
/// Path of the Limine UEFI executable inside the boot filesystem.
pub const UEFI_BOOT_PATH: &str = "EFI/BOOT/BOOTX64.EFI";

/// Canonical Limine configuration generated into both boot images.
///
/// Written with `concat!` so the four-space option indentation is part of the
/// emitted file; Rust's `\` line continuation strips leading whitespace.
pub const AURALIS_CONFIG_TEXT: &str = concat!(
    "# Auralis OS Phase 4.5 QEMU boot configuration.\n",
    "timeout: 0\n",
    "serial: yes\n",
    "verbose: yes\n",
    "\n",
    "/Auralis OS\n",
    "    protocol: limine\n",
    "    path: boot():/KERNEL.ELF\n",
);

/// Reason a Limine configuration failed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    /// The configuration is empty.
    Empty,
    /// `timeout` is missing or is not `0`.
    TimeoutNotZero,
    /// `serial` is missing or is not `yes`.
    SerialNotEnabled,
    /// No `/Title` menu entry was present.
    NoMenuEntry,
    /// A non-comment line was not `option: value` or a menu entry.
    MalformedLine,
    /// A global option appeared after the first menu entry.
    GlobalOptionAfterMenuEntry,
    /// An option name is not allowed in the current context.
    UnknownOption,
    /// An option was specified more than once for the same scope.
    DuplicateOption,
    /// An entry did not select the Limine boot protocol.
    UnsupportedProtocol,
    /// An entry did not specify the expected kernel path.
    InvalidKernelPath,
    /// An entry enabled KASLR for the fixed higher-half non-relocatable ELF.
    KaslrEnabled,
    /// An entry was missing `protocol`.
    MissingProtocol,
    /// An entry was missing `path`/`kernel_path`.
    MissingKernelPath,
    /// A numeric option value was not valid for the controlled boot config.
    InvalidOptionValue,
}

fn split_option(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_once(':')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some((name, value.trim()))
}

/// Validate the controlled Limine configuration used by Phase 4.5 QEMU boot
/// images. Returns `Ok(())` only when the config auto-boots one Limine-protocol
/// entry pointing at the expected kernel with serial diagnostics enabled and
/// no unsupported options.
pub fn validate_limine_config(text: &str) -> Result<(), ConfigError> {
    let mut saw_content = false;
    let mut saw_timeout = false;
    let mut saw_serial = false;
    let mut saw_entry = false;

    let mut current_entry: Option<EntryState> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        saw_content = true;

        if let Some(title) = line.strip_prefix('/') {
            if let Some(entry) = current_entry.take() {
                entry.finish()?;
            }
            if title.trim().is_empty() {
                return Err(ConfigError::MalformedLine);
            }
            current_entry = Some(EntryState::default());
            saw_entry = true;
            continue;
        }

        let (name, value) = split_option(line).ok_or(ConfigError::MalformedLine)?;
        if let Some(entry) = current_entry.as_mut() {
            if name.eq_ignore_ascii_case("protocol") {
                if entry.saw_protocol {
                    return Err(ConfigError::DuplicateOption);
                }
                entry.saw_protocol = true;
                if !value.eq_ignore_ascii_case("limine") {
                    return Err(ConfigError::UnsupportedProtocol);
                }
                entry.protocol_limine = true;
            } else if name.eq_ignore_ascii_case("path") || name.eq_ignore_ascii_case("kernel_path")
            {
                let key = if name.eq_ignore_ascii_case("path") {
                    &mut entry.saw_path
                } else {
                    &mut entry.saw_kernel_path
                };
                if *key {
                    return Err(ConfigError::DuplicateOption);
                }
                *key = true;
                if value != KERNEL_PATH {
                    return Err(ConfigError::InvalidKernelPath);
                }
            } else if name.eq_ignore_ascii_case("kaslr") {
                if entry.saw_kaslr {
                    return Err(ConfigError::DuplicateOption);
                }
                entry.saw_kaslr = true;
                if !value.eq_ignore_ascii_case("no") {
                    return Err(ConfigError::KaslrEnabled);
                }
            } else if name.eq_ignore_ascii_case("cmdline")
                || name.eq_ignore_ascii_case("kernel_cmdline")
                || name.eq_ignore_ascii_case("comment")
                || name.eq_ignore_ascii_case("if_fw_type")
                || name.eq_ignore_ascii_case("if_arch")
                || name.eq_ignore_ascii_case("if_loader_arch")
            {
                // Allowed but unused by the minimal boot configuration.
            } else {
                return Err(ConfigError::UnknownOption);
            }
        } else {
            if name.eq_ignore_ascii_case("timeout") {
                if saw_timeout {
                    return Err(ConfigError::DuplicateOption);
                }
                saw_timeout = true;
                if value != "0" {
                    return Err(ConfigError::TimeoutNotZero);
                }
            } else if name.eq_ignore_ascii_case("serial") {
                if saw_serial {
                    return Err(ConfigError::DuplicateOption);
                }
                saw_serial = true;
                if !value.eq_ignore_ascii_case("yes") {
                    return Err(ConfigError::SerialNotEnabled);
                }
            } else if name.eq_ignore_ascii_case("verbose") {
                if !value.eq_ignore_ascii_case("yes") && !value.eq_ignore_ascii_case("no") {
                    return Err(ConfigError::InvalidOptionValue);
                }
            } else if name.eq_ignore_ascii_case("quiet") {
                if !value.eq_ignore_ascii_case("yes") && !value.eq_ignore_ascii_case("no") {
                    return Err(ConfigError::InvalidOptionValue);
                }
            } else if name.eq_ignore_ascii_case("timeout")
                || name.eq_ignore_ascii_case("serial_baudrate")
                || name.eq_ignore_ascii_case("default_entry")
                || name.eq_ignore_ascii_case("graphics")
            {
                // Recognized global option controlled by defaults.
            } else if name.eq_ignore_ascii_case("protocol") || name.eq_ignore_ascii_case("path") {
                // Handled below; placed after an entry, so invalid placement.
                return Err(ConfigError::GlobalOptionAfterMenuEntry);
            } else {
                return Err(ConfigError::UnknownOption);
            }
        }
    }

    if let Some(entry) = current_entry.take() {
        entry.finish()?;
    }
    if !saw_content {
        return Err(ConfigError::Empty);
    }
    if !saw_timeout {
        return Err(ConfigError::TimeoutNotZero);
    }
    if !saw_serial {
        return Err(ConfigError::SerialNotEnabled);
    }
    if !saw_entry {
        return Err(ConfigError::NoMenuEntry);
    }
    Ok(())
}

#[derive(Default)]
struct EntryState {
    saw_protocol: bool,
    protocol_limine: bool,
    saw_path: bool,
    saw_kernel_path: bool,
    saw_kaslr: bool,
}

impl EntryState {
    fn finish(&self) -> Result<(), ConfigError> {
        if !self.saw_protocol {
            return Err(ConfigError::MissingProtocol);
        }
        if !self.protocol_limine {
            return Err(ConfigError::UnsupportedProtocol);
        }
        if !self.saw_path && !self.saw_kernel_path {
            return Err(ConfigError::MissingKernelPath);
        }
        Ok(())
    }
}
