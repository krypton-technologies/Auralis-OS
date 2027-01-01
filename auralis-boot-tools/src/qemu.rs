//! Bounded-time QEMU boot runner for BIOS and UEFI images.
//!
//! The runner captures COM1 serial, QEMU debugcon, and QEMU stdout/stderr
//! independently. Timeouts are explicit and never treated as success; final
//! classification is derived from captured kernel diagnostics.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use auralis_boot::{
    classify_boot_observation, log_contains_marker, parse_memory_stats_line, BootClassification,
    BootStatistics, MARKER_BOOT_ENTRY, PREFIX_MEMORY_STATS,
};

use crate::image::ImageMode;

/// Debug-exit port base configured on QEMU's `isa-debug-exit` device.
pub const ISA_DEBUG_EXIT_IOBASE: u16 = 0x501;
/// Debug-exit port width.
pub const ISA_DEBUG_EXIT_IOSIZE: u8 = 0x04;

/// Default bound for an individual boot attempt.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Inputs and limits for one QEMU boot attempt.
#[derive(Debug, Clone)]
pub struct QemuConfig {
    /// Path to `qemu-system-x86_64`.
    pub qemu_binary: PathBuf,
    /// Raw GPT boot image.
    pub image: PathBuf,
    /// Firmware mode to boot.
    pub mode: ImageMode,
    /// Guest RAM size in MiB.
    pub memory_mib: u32,
    /// Wall-clock timeout for the boot attempt.
    pub timeout: Duration,
    /// Directory where all logs and metadata for this attempt are retained.
    pub output_dir: PathBuf,
    /// Number of virtual CPUs (must be 1 for deterministic diagnostics).
    pub cpus: u32,
    /// OVMF/UEFI firmware code flash image (UEFI mode only).
    pub uefi_code: Option<PathBuf>,
    /// OVMF/UEFI firmware variable-store template (UEFI mode only).
    pub uefi_vars: Option<PathBuf>,
}

/// Expected outcome for an automated boot scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootExpectation {
    /// All markers, statistics, and verification marker must be present.
    Success,
    /// The kernel must explicitly reject the memory map for capacity overflow.
    CapacityRejected,
}

impl BootExpectation {
    /// Parse CLI expectation labels.
    pub fn parse(label: &str) -> Result<Self, String> {
        match label {
            "success" => Ok(Self::Success),
            "capacity-rejection" | "capacity_rejected" => Ok(Self::CapacityRejected),
            other => Err(format!(
                "unknown boot expectation '{other}' (expected success or capacity-rejection)"
            )),
        }
    }
}

/// Captured result of one QEMU boot attempt with all logs retained on disk.
#[derive(Debug, Clone)]
pub struct QemuRunResult {
    /// Command line arguments passed to QEMU (including the binary path).
    pub command: Vec<String>,
    /// Path to the captured COM1 serial log.
    pub serial_path: PathBuf,
    /// Path to the captured debugcon log.
    pub debugcon_path: PathBuf,
    /// Path to QEMU stdout/stderr/command metadata logs.
    pub stdout_path: PathBuf,
    /// Path to QEMU stderr log.
    pub stderr_path: PathBuf,
    /// Path to the per-run metadata summary.
    pub run_info_path: PathBuf,
    /// Complete COM1 serial capture.
    pub serial_log: String,
    /// Complete debugcon capture.
    pub debugcon_log: String,
    /// QEMU stdout capture.
    pub qemu_stdout: String,
    /// QEMU stderr capture.
    pub qemu_stderr: String,
    /// Host-observed QEMU exit status code, if the process was waited on.
    pub exit_code: Option<i32>,
    /// True only when the timeout expired and QEMU was killed.
    pub timed_out: bool,
    /// Set when the harness could not satisfy prerequisites or launch QEMU.
    pub infrastructure_error: Option<String>,
}

impl QemuRunResult {
    /// Classify the captured boot using the shared diagnostic classifier.
    ///
    /// Serial is authoritative for bootloader/firmware output. Once the kernel
    /// entry marker is observed on COM1, the debugcon channel must agree with
    /// the serial classification; disagreement is reported as conflicting
    /// markers rather than success.
    pub fn classify(&self) -> BootClassification<'_> {
        if self.infrastructure_error.is_some() {
            return BootClassification::InfrastructureFailure;
        }
        let serial_classification =
            classify_boot_observation(&self.serial_log, self.timed_out, false);
        if self.serial_log.trim().is_empty() && !self.debugcon_log.trim().is_empty() {
            return classify_boot_observation(&self.debugcon_log, self.timed_out, false);
        }
        let serial_has_entry = log_contains_marker(&self.serial_log, MARKER_BOOT_ENTRY);
        if serial_has_entry {
            let debug_classification =
                classify_boot_observation(&self.debugcon_log, self.timed_out, false);
            if serial_classification != debug_classification {
                return BootClassification::ConflictingMarkers;
            }
        }
        serial_classification
    }

    /// Parse and cross-check the statistics records from both diagnostic
    /// channels. Fails unless both channels carry valid, identical statistics.
    pub fn verified_statistics(&self) -> Result<BootStatistics, String> {
        let serial = parse_memory_stats_line(&self.serial_log)
            .map_err(|error| format!("serial statistics invalid: {error:?}"))?;
        let debugcon = parse_memory_stats_line(&self.debugcon_log)
            .map_err(|error| format!("debugcon statistics invalid: {error:?}"))?;
        if serial != debugcon {
            return Err("serial and debugcon statistics records differ".into());
        }
        Ok(serial)
    }

    /// Check whether this run satisfies `expected`, including statistics
    /// verification for successful boots. Returns a human-readable failure
    /// reason when it does not.
    pub fn verify_expectation(&self, expected: BootExpectation) -> Result<(), String> {
        if self.infrastructure_error.is_some() {
            return Err(format!(
                "infrastructure failure: {}",
                self.infrastructure_error.as_deref().unwrap_or("unknown")
            ));
        }
        if self.timed_out {
            return Err("QEMU exceeded the bounded timeout and was killed".into());
        }
        let classification = self.classify();
        match expected {
            BootExpectation::Success => {
                if classification != BootClassification::Success {
                    return Err(format!(
                        "expected SUCCESS, classified as {}",
                        classification.label()
                    ));
                }
                let stats = self.verified_statistics()?;
                let mut problems = Vec::new();
                if stats.total_tracked_frames == 0
                    || stats.available_frames == 0
                    || stats.allocatable_frames == 0
                {
                    problems
                        .push("successful boot reported zero tracked/available/allocatable frames");
                }
                if self.exit_code != Some(1) {
                    problems.push("QEMU exit status does not match debug-exit success value");
                }
                if !problems.is_empty() {
                    return Err(problems.join("; "));
                }
                Ok(())
            }
            BootExpectation::CapacityRejected => {
                if classification != BootClassification::ExpectedCapacityRejection {
                    return Err(format!(
                        "expected EXPECTED_CAPACITY_REJECTION, classified as {}",
                        classification.label()
                    ));
                }
                if self.serial_log.contains(PREFIX_MEMORY_STATS)
                    || self.debugcon_log.contains(PREFIX_MEMORY_STATS)
                {
                    return Err("capacity rejection unexpectedly emitted memory statistics".into());
                }
                if self.exit_code != Some(5) {
                    return Err(format!(
                        "QEMU exit status {:?} does not match debug-exit capacity-rejection value",
                        self.exit_code
                    ));
                }
                Ok(())
            }
        }
    }
}

fn option_path(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("path {} is not valid Unicode", path.display()))?
        .to_string();
    if text.contains(',') {
        return Err(format!(
            "path '{}' contains a comma, which QEMU drive options cannot represent safely",
            path.display()
        ));
    }
    Ok(text)
}

/// Build the deterministic QEMU argument vector for `config`.
///
/// `vars_copy` must name the writable per-run copy of the UEFI variable store
/// when `config.uefi_vars` is set. Arguments are returned without the program
/// path so host unit tests can validate firmware/device selection directly.
pub fn build_qemu_args(
    config: &QemuConfig,
    vars_copy: Option<&Path>,
) -> Result<Vec<String>, String> {
    if config.memory_mib == 0 {
        return Err("memory size must be greater than zero".into());
    }
    if config.cpus != 1 {
        return Err("boot verification requires exactly one virtual CPU".into());
    }
    if config.timeout.is_zero() {
        return Err("timeout must be greater than zero".into());
    }
    let image = option_path(&config.image)?;
    let serial = option_path(&config.output_dir.join("serial.log"))?;
    let debugcon = option_path(&config.output_dir.join("debugcon.log"))?;
    let mut args: Vec<String> = vec![
        "-machine".into(),
        "pc".into(),
        "-accel".into(),
        "tcg".into(),
        "-m".into(),
        format!("{}M", config.memory_mib),
        "-smp".into(),
        config.cpus.to_string(),
        "-display".into(),
        "none".into(),
        "-monitor".into(),
        "none".into(),
        "-serial".into(),
        format!("file:{serial}"),
        "-debugcon".into(),
        format!("file:{debugcon}"),
        "-no-reboot".into(),
        "-nic".into(),
        "none".into(),
        "-device".into(),
        format!("isa-debug-exit,iobase={ISA_DEBUG_EXIT_IOBASE:#x},iosize={ISA_DEBUG_EXIT_IOSIZE}"),
    ];
    match config.mode {
        ImageMode::Bios => {
            args.push("-drive".into());
            args.push(format!("if=ide,format=raw,file={image},index=0,media=disk"));
        }
        ImageMode::Uefi => {
            let code = config
                .uefi_code
                .as_ref()
                .ok_or_else(|| "UEFI mode requires a firmware code image".to_string())?;
            if config.uefi_vars.is_some() {
                let vars = vars_copy.ok_or_else(|| {
                    "UEFI mode with a variable-store template requires a per-run writable copy"
                        .to_string()
                })?;
                args.push("-drive".into());
                args.push(format!(
                    "if=pflash,format=raw,unit=0,readonly=on,file={}",
                    option_path(code)?
                ));
                args.push("-drive".into());
                args.push(format!(
                    "if=pflash,format=raw,unit=1,file={}",
                    option_path(vars)?
                ));
            } else {
                args.push("-drive".into());
                args.push(format!(
                    "if=pflash,format=raw,unit=0,readonly=on,file={}",
                    option_path(code)?
                ));
            }
            args.push("-drive".into());
            args.push(format!("if=ide,format=raw,file={image},index=0,media=disk"));
        }
    }
    Ok(args)
}

fn read_lossy_or_empty(path: &Path) -> String {
    let mut bytes = Vec::new();
    match File::open(path) {
        Ok(mut file) => {
            if file.read_to_end(&mut bytes).is_err() {
                return String::new();
            }
        }
        Err(_) => return String::new(),
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn file_exists(path: &Path) -> bool {
    path.is_file()
}

fn quote_arg(arg: &str) -> String {
    if arg.is_empty() || arg.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        arg.to_string()
    }
}

fn write_text(path: &Path, text: &str) {
    let _ = fs::write(path, text);
}

/// Run one bounded QEMU boot attempt and retain every log under
/// `config.output_dir`.
pub fn run_qemu(config: &QemuConfig) -> QemuRunResult {
    let output_dir = &config.output_dir;
    let serial_path = output_dir.join("serial.log");
    let debugcon_path = output_dir.join("debugcon.log");
    let stdout_path = output_dir.join("qemu-stdout.log");
    let stderr_path = output_dir.join("qemu-stderr.log");
    let command_path = output_dir.join("qemu-command.txt");
    let run_info_path = output_dir.join("run-info.txt");
    let vars_copy_path = output_dir.join("ovmf-vars.fd");

    let mut result = QemuRunResult {
        command: Vec::new(),
        serial_path: serial_path.clone(),
        debugcon_path: debugcon_path.clone(),
        stdout_path: stdout_path.clone(),
        stderr_path: stderr_path.clone(),
        run_info_path: run_info_path.clone(),
        serial_log: String::new(),
        debugcon_log: String::new(),
        qemu_stdout: String::new(),
        qemu_stderr: String::new(),
        exit_code: None,
        timed_out: false,
        infrastructure_error: None,
    };

    let fail_infra = |result: &mut QemuRunResult, message: String| {
        result.infrastructure_error = Some(message.clone());
        for path in [
            &result.serial_path,
            &result.debugcon_path,
            &result.stdout_path,
            &result.stderr_path,
        ] {
            if !path.exists() {
                let _ = File::create(path);
            }
        }
        result.serial_log = read_lossy_or_empty(&result.serial_path);
        result.debugcon_log = read_lossy_or_empty(&result.debugcon_path);
        result.qemu_stdout = read_lossy_or_empty(&result.stdout_path);
        result.qemu_stderr = read_lossy_or_empty(&result.stderr_path);
        write_text(
            &result.run_info_path,
            &format!("infrastructure_error={message}\n"),
        );
    };

    if let Err(error) = fs::create_dir_all(output_dir) {
        // Cannot write logs into an unusable directory; still return paths and
        // the error so the harness can distinguish infrastructure failure.
        result.infrastructure_error = Some(format!(
            "failed to create output directory {}: {error}",
            output_dir.display()
        ));
        return result;
    }
    // Clear stale per-attempt files so retained logs always belong to this run.
    for path in [
        &serial_path,
        &debugcon_path,
        &stdout_path,
        &stderr_path,
        &command_path,
        &run_info_path,
        &vars_copy_path,
    ] {
        let _ = fs::remove_file(path);
    }

    if !file_exists(&config.qemu_binary) {
        fail_infra(
            &mut result,
            format!(
                "QEMU binary {} does not exist",
                config.qemu_binary.display()
            ),
        );
        return result;
    }
    if !file_exists(&config.image) {
        fail_infra(
            &mut result,
            format!("boot image {} does not exist", config.image.display()),
        );
        return result;
    }

    let mut vars_copy: Option<PathBuf> = None;
    if config.mode == ImageMode::Uefi {
        match &config.uefi_code {
            Some(code) if file_exists(code) => {}
            Some(code) => {
                fail_infra(
                    &mut result,
                    format!("UEFI firmware code {} does not exist", code.display()),
                );
                return result;
            }
            None => {
                fail_infra(
                    &mut result,
                    "UEFI mode requires a firmware code image".to_string(),
                );
                return result;
            }
        }
        if let Some(template) = &config.uefi_vars {
            if !file_exists(template) {
                fail_infra(
                    &mut result,
                    format!(
                        "UEFI variable-store template {} does not exist",
                        template.display()
                    ),
                );
                return result;
            }
            if let Err(error) = fs::copy(template, &vars_copy_path) {
                fail_infra(
                    &mut result,
                    format!(
                        "failed to copy UEFI variable-store template to {}: {error}",
                        vars_copy_path.display()
                    ),
                );
                return result;
            }
            vars_copy = Some(vars_copy_path.clone());
        }
    }

    let args = match build_qemu_args(config, vars_copy.as_deref()) {
        Ok(args) => args,
        Err(error) => {
            fail_infra(&mut result, error);
            return result;
        }
    };
    result.command = std::iter::once(config.qemu_binary.to_string_lossy().into_owned())
        .chain(args.iter().cloned())
        .collect();
    write_text(
        &command_path,
        &format!(
            "{}\n",
            result
                .command
                .iter()
                .map(|arg| quote_arg(arg))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    );

    let stdout_file = match File::create(&stdout_path) {
        Ok(file) => file,
        Err(error) => {
            fail_infra(
                &mut result,
                format!("failed to create {}: {error}", stdout_path.display()),
            );
            return result;
        }
    };
    let stderr_file = match File::create(&stderr_path) {
        Ok(file) => file,
        Err(error) => {
            fail_infra(
                &mut result,
                format!("failed to create {}: {error}", stderr_path.display()),
            );
            return result;
        }
    };

    let mut command = Command::new(&config.qemu_binary);
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            fail_infra(
                &mut result,
                format!(
                    "failed to start QEMU {}: {error}",
                    config.qemu_binary.display()
                ),
            );
            return result;
        }
    };

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(exited)) => break Some(exited),
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                fail_infra(&mut result, format!("failed to poll QEMU process: {error}"));
                return result;
            }
        }
        if start.elapsed() >= config.timeout {
            result.timed_out = true;
            let _ = child.kill();
            break child.wait().ok();
        }
        thread::sleep(Duration::from_millis(20));
    };

    result.exit_code = status.and_then(|status| status.code());
    result.serial_log = read_lossy_or_empty(&result.serial_path);
    result.debugcon_log = read_lossy_or_empty(&result.debugcon_path);
    result.qemu_stdout = read_lossy_or_empty(&result.stdout_path);
    result.qemu_stderr = read_lossy_or_empty(&result.stderr_path);

    let logs_both_empty =
        result.serial_log.trim().is_empty() && result.debugcon_log.trim().is_empty();
    if logs_both_empty && !result.timed_out && !result.qemu_stderr.trim().is_empty() {
        // A QEMU invocation/configuration error is an infrastructure failure,
        // not a kernel boot result. QEMU prints such errors to stderr and
        // exits before producing any guest diagnostics.
        result.infrastructure_error = Some(format!(
            "QEMU reported an execution error without guest diagnostics: {}",
            result.qemu_stderr.trim().lines().next().unwrap_or("")
        ));
    }

    let classification_label = result.classify().label();
    let stats_summary = match result.verified_statistics() {
        Ok(stats) => format!(
            "statistics=PASS entries={} usable_bytes={} tracked_frames={} available_frames={} reserved_frames={} allocatable_frames={} capacity_frames={}",
            stats.entry_count,
            stats.usable_bytes,
            stats.total_tracked_frames,
            stats.available_frames,
            stats.reserved_frames,
            stats.allocatable_frames,
            stats.capacity_frames
        ),
        Err(error) => format!("statistics=UNAVAILABLE ({error})"),
    };
    write_text(
        &result.run_info_path,
        &format!(
            "mode={}\nmemory_mib={}\ntimeout_ms={}\nexit_code={:?}\ntimed_out={}\ninfrastructure_error={}\nclassification={}\n{}\n",
            config.mode.label(),
            config.memory_mib,
            config.timeout.as_millis(),
            result.exit_code,
            result.timed_out,
            result
                .infrastructure_error
                .as_deref()
                .unwrap_or("none"),
            classification_label,
            stats_summary
        ),
    );
    result
}
