//! Command-line entry point for `auralis-boot-tool`.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use auralis_boot::{
    parse_memory_stats_line, BootClassification, CATEGORY_CAPACITY_EXCEEDED,
    MARKER_MEMORY_VERIFICATION_PASSED,
};
use auralis_boot_tools::assets::{
    load_verified_limine_assets, verify_limine_provenance, LIMINE_VERSION,
};
use auralis_boot_tools::image::{
    compose_boot_image, install_limine_bios, validate_boot_image_file, BootImageInfo, ImageMode,
};
use auralis_boot_tools::qemu::{
    run_qemu, BootExpectation, QemuConfig, QemuRunResult, DEFAULT_TIMEOUT,
};
use auralis_boot_tools::sha256::sha256_hex;

const USAGE: &str = "\
usage:
  auralis-boot-tool verify-provenance --limine-dir <dir>
  auralis-boot-tool build-images --kernel <elf> --limine-dir <dir> --limine-tool <path> --out-dir <dir> [--mode bios|uefi|both] [--manifest <file>]
  auralis-boot-tool validate-image --mode bios|uefi --image <img> --kernel <elf> --limine-dir <dir>
  auralis-boot-tool run-boot --mode bios|uefi --image <img> --qemu <qemu-system-x86_64> --memory-mib <N> --expect success|capacity-rejection --out-dir <dir> [--timeout-ms <ms>] [--uefi-code <fd>] [--uefi-vars <fd>]
  auralis-boot-tool run-suite --mode bios|uefi --image <img> --qemu <qemu-system-x86_64> --out-dir <dir> [--timeout-ms <ms>] [--uefi-code <fd>] [--uefi-vars <fd>]
";

struct Flags {
    values: BTreeMap<String, String>,
}

impl Flags {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut values = BTreeMap::new();
        let mut index = 0;
        while index < args.len() {
            let key = &args[index];
            if !key.starts_with("--") {
                return Err(format!("unexpected positional argument '{key}'"));
            }
            let value = args
                .get(index + 1)
                .ok_or_else(|| format!("missing value for {key}"))?;
            if values.insert(key.clone(), value.clone()).is_some() {
                return Err(format!("duplicate option {key}"));
            }
            index += 2;
        }
        Ok(Self { values })
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    fn require(&self, key: &str) -> Result<&str, String> {
        self.get(key)
            .ok_or_else(|| format!("missing required option {key}"))
    }

    fn required_path(&self, key: &str) -> Result<PathBuf, String> {
        Ok(PathBuf::from(self.require(key)?))
    }

    fn optional_path(&self, key: &str) -> Option<PathBuf> {
        self.get(key).map(PathBuf::from)
    }
}

fn parse_mode(text: &str) -> Result<ImageMode, String> {
    match text {
        "bios" => Ok(ImageMode::Bios),
        "uefi" => Ok(ImageMode::Uefi),
        other => Err(format!("unknown mode '{other}' (expected bios or uefi)")),
    }
}

fn command_verify_provenance(flags: &Flags) -> Result<(), String> {
    let limine_dir = flags.required_path("--limine-dir")?;
    let manifest = verify_limine_provenance(&limine_dir)?;
    print!("{manifest}");
    Ok(())
}

fn validate_and_describe(info: &BootImageInfo, mode: ImageMode, image_path: &Path) -> String {
    format!(
        "validated mode={} image={} size_bytes={} gpt_partitions={} kernel_entry={:#x} kernel_segments={} bios_installed={} uefi_loader_valid={} files={:?}",
        mode.label(),
        image_path.display(),
        info.gpt.total_sectors as u64 * 512,
        info.gpt.partitions.len(),
        info.kernel.entry,
        info.kernel.load_segments,
        info.bios_installed,
        info.uefi_loader_valid,
        info.files
    )
}

fn command_build_images(flags: &Flags) -> Result<(), String> {
    let kernel_path = flags.required_path("--kernel")?;
    let limine_dir = flags.required_path("--limine-dir")?;
    let limine_tool = flags.required_path("--limine-tool")?;
    let out_dir = flags.required_path("--out-dir")?;
    let manifest_path = flags
        .optional_path("--manifest")
        .unwrap_or_else(|| out_dir.join("manifest.txt"));
    let mode_arg = flags.get("--mode").unwrap_or("both");
    let modes: Vec<ImageMode> = match mode_arg {
        "both" => vec![ImageMode::Bios, ImageMode::Uefi],
        other => vec![parse_mode(other)?],
    };

    let provenance = verify_limine_provenance(&limine_dir)?;
    let assets = load_verified_limine_assets(&limine_dir)?;
    let kernel = fs::read(&kernel_path)
        .map_err(|error| format!("failed to read kernel {}: {error}", kernel_path.display()))?;
    let kernel_sha = sha256_hex(&kernel);
    fs::create_dir_all(&out_dir)
        .map_err(|error| format!("failed to create {}: {error}", out_dir.display()))?;

    let mut manifest = String::new();
    manifest.push_str("auralis_phase=4.5\n");
    manifest.push_str(&format!("kernel_sha256={kernel_sha}\n"));
    manifest.push_str(&format!("kernel_size_bytes={}\n", kernel.len()));
    manifest.push_str(&provenance);

    for mode in modes {
        let image_path = out_dir.join(mode.image_file_name());
        let composed = compose_boot_image(mode, &kernel, &assets)?;
        // Re-compose independently to prove deterministic output before any
        // stateful BIOS boot-code installation touches the file.
        let recomposed = compose_boot_image(mode, &kernel, &assets)?;
        if composed != recomposed {
            return Err(format!(
                "{} image composition is not deterministic",
                mode.label()
            ));
        }
        fs::write(&image_path, &composed)
            .map_err(|error| format!("failed to write {}: {error}", image_path.display()))?;
        let installer_log = if mode == ImageMode::Bios {
            Some(install_limine_bios(&image_path, &limine_tool)?)
        } else {
            None
        };
        if let Some(log) = installer_log {
            let installer_log_path = out_dir.join("bios-install.log");
            fs::write(&installer_log_path, &log).map_err(|error| {
                format!(
                    "failed to write installer log {}: {error}",
                    installer_log_path.display()
                )
            })?;
        }
        let info = validate_boot_image_file(&image_path, mode, &kernel, &assets)?;
        let image_bytes = fs::read(&image_path)
            .map_err(|error| format!("failed to re-read {}: {error}", image_path.display()))?;
        let image_sha = sha256_hex(&image_bytes);
        let description = validate_and_describe(&info, mode, &image_path);
        println!("{description}");
        println!("image_sha256={image_sha} mode={}", mode.label());
        manifest.push_str(&format!("image_mode={}\n", mode.label()));
        manifest.push_str(&format!("image_file={}\n", mode.image_file_name()));
        manifest.push_str(&format!("image_size_bytes={}\n", image_bytes.len()));
        manifest.push_str(&format!("image_sha256={image_sha}\n"));
        manifest.push_str(&format!("kernel_entry={:#x}\n", info.kernel.entry));
        manifest.push_str(&format!(
            "kernel_load_segments={}\n",
            info.kernel.load_segments
        ));
    }
    fs::write(&manifest_path, &manifest).map_err(|error| {
        format!(
            "failed to write manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    println!("manifest={}", manifest_path.display());
    Ok(())
}

fn command_validate_image(flags: &Flags) -> Result<(), String> {
    let mode = parse_mode(flags.require("--mode")?)?;
    let image_path = flags.required_path("--image")?;
    let kernel_path = flags.required_path("--kernel")?;
    let limine_dir = flags.required_path("--limine-dir")?;
    verify_limine_provenance(&limine_dir)?;
    let assets = load_verified_limine_assets(&limine_dir)?;
    let kernel = fs::read(&kernel_path)
        .map_err(|error| format!("failed to read kernel {}: {error}", kernel_path.display()))?;
    let info = validate_boot_image_file(&image_path, mode, &kernel, &assets)?;
    println!("{}", validate_and_describe(&info, mode, &image_path));
    Ok(())
}

fn build_qemu_config(flags: &Flags, out_dir: PathBuf) -> Result<QemuConfig, String> {
    let mode = parse_mode(flags.require("--mode")?)?;
    let timeout_ms = match flags.get("--timeout-ms") {
        Some(text) => text
            .parse::<u64>()
            .map_err(|_| format!("invalid --timeout-ms value '{text}'"))?,
        None => DEFAULT_TIMEOUT.as_millis() as u64,
    };
    let memory_mib = flags
        .require("--memory-mib")?
        .parse::<u32>()
        .map_err(|_| "invalid --memory-mib value".to_string())?;
    Ok(QemuConfig {
        qemu_binary: flags.required_path("--qemu")?,
        image: flags.required_path("--image")?,
        mode,
        memory_mib,
        timeout: Duration::from_millis(timeout_ms),
        output_dir: out_dir,
        cpus: 1,
        uefi_code: flags.optional_path("--uefi-code"),
        uefi_vars: flags.optional_path("--uefi-vars"),
    })
}

fn print_run_summary(result: &QemuRunResult) {
    let classification = result.classify();
    println!("classification={}", classification.label());
    println!("timed_out={}", result.timed_out);
    println!("exit_code={:?}", result.exit_code);
    if let Some(error) = &result.infrastructure_error {
        println!("infrastructure_error={error}");
    }
    println!("serial_log={}", result.serial_path.display());
    println!("debugcon_log={}", result.debugcon_path.display());
    println!("qemu_stderr_log={}", result.stderr_path.display());
    println!("run_info={}", result.run_info_path.display());
    if classification == BootClassification::Success
        || classification == BootClassification::ExpectedCapacityRejection
    {
        match result.verified_statistics() {
            Ok(stats) => {
                println!(
                    "stats entries={} usable_regions={} reserved_regions={} usable_bytes={} tracked_start={:#x} tracked_end={:#x} tracked_frames={} available_frames={} reserved_frames={} allocatable_frames={} kernel_start={:#x} kernel_end={:#x} capacity_frames={} capacity_bytes={:#x}",
                    stats.entry_count,
                    stats.usable_region_count,
                    stats.reserved_region_count,
                    stats.usable_bytes,
                    stats.tracked_start,
                    stats.tracked_end,
                    stats.total_tracked_frames,
                    stats.available_frames,
                    stats.reserved_frames,
                    stats.allocatable_frames,
                    stats.kernel_start,
                    stats.kernel_end,
                    stats.capacity_frames,
                    stats.capacity_bytes
                );
            }
            Err(error) => println!("stats_error={error}"),
        }
    }
    if let Some(stderr) = result.qemu_stderr.lines().next() {
        if !stderr.trim().is_empty() {
            println!("qemu_stderr_first_line={stderr}");
        }
    }
}

fn command_run_boot(flags: &Flags) -> Result<(), String> {
    let out_dir = flags.required_path("--out-dir")?;
    let expectation = BootExpectation::parse(flags.require("--expect")?)?;
    let config = build_qemu_config(flags, out_dir)?;
    let result = run_qemu(&config);
    print_run_summary(&result);
    result.verify_expectation(expectation)?;
    println!("result=PASS expectation={expectation:?}");
    Ok(())
}

fn command_run_suite(flags: &Flags) -> Result<(), String> {
    let out_dir = flags.required_path("--out-dir")?;
    let mode = parse_mode(flags.require("--mode")?)?;
    fs::create_dir_all(&out_dir)
        .map_err(|error| format!("failed to create {}: {error}", out_dir.display()))?;
    let scenarios = [
        (512u32, BootExpectation::Success),
        (1024u32, BootExpectation::Success),
        (2048u32, BootExpectation::CapacityRejected),
    ];
    let mut summary = String::new();
    summary.push_str(&format!("suite_mode={}\n", mode.label()));
    let mut failed = Vec::new();
    for (memory_mib, expectation) in scenarios {
        let scenario_name = format!("{}-{}MiB", mode.label(), memory_mib);
        let scenario_dir = out_dir.join(&scenario_name);
        let mut scenario_flags = Flags::parse(&[])?;
        // Build the scenario config by reusing the CLI flags with fixed values.
        let timeout_ms = match flags.get("--timeout-ms") {
            Some(text) => text
                .parse::<u64>()
                .map_err(|_| format!("invalid --timeout-ms value '{text}'"))?,
            None => DEFAULT_TIMEOUT.as_millis() as u64,
        };
        scenario_flags
            .values
            .insert("--mode".into(), mode.label().into());
        scenario_flags
            .values
            .insert("--image".into(), flags.require("--image")?.to_string());
        scenario_flags
            .values
            .insert("--qemu".into(), flags.require("--qemu")?.to_string());
        scenario_flags
            .values
            .insert("--memory-mib".into(), memory_mib.to_string());
        scenario_flags
            .values
            .insert("--timeout-ms".into(), timeout_ms.to_string());
        scenario_flags
            .values
            .insert("--out-dir".into(), scenario_dir.display().to_string());
        if let Some(value) = flags.get("--uefi-code") {
            scenario_flags
                .values
                .insert("--uefi-code".into(), value.to_string());
        }
        if let Some(value) = flags.get("--uefi-vars") {
            scenario_flags
                .values
                .insert("--uefi-vars".into(), value.to_string());
        }
        let config = build_qemu_config(&scenario_flags, scenario_dir.clone())?;
        let result = run_qemu(&config);
        println!("=== scenario {scenario_name} ===");
        print_run_summary(&result);
        let verdict = result.verify_expectation(expectation);
        match &verdict {
            Ok(()) => println!("scenario_result=PASS"),
            Err(error) => println!("scenario_result=FAIL reason={error}"),
        }
        summary.push_str(&format!(
            "{scenario_name} memory_mib={memory_mib} expectation={expectation:?} classification={} exit_code={:?} timed_out={} result={} reason={}\n",
            result.classify().label(),
            result.exit_code,
            result.timed_out,
            if verdict.is_ok() { "PASS" } else { "FAIL" },
            verdict.as_ref().err().map(String::as_str).unwrap_or("")
        ));
        if let Err(error) = verdict {
            failed.push(format!("{scenario_name}: {error}"));
        }
    }
    summary.push_str(&format!(
        "suite_result={}\n",
        if failed.is_empty() { "PASS" } else { "FAIL" }
    ));
    let summary_path = out_dir.join("summary.txt");
    fs::write(&summary_path, &summary)
        .map_err(|error| format!("failed to write {}: {error}", summary_path.display()))?;
    print!("{summary}");
    println!("suite_summary={}", summary_path.display());
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("; "))
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(command) = args.first() else {
        return Err(USAGE.to_string());
    };
    if command == "--help" || command == "-h" || command == "help" {
        print!("{USAGE}");
        return Ok(());
    }
    let flags = Flags::parse(&args[1..])?;
    match command.as_str() {
        "verify-provenance" => command_verify_provenance(&flags),
        "build-images" => command_build_images(&flags),
        "validate-image" => command_validate_image(&flags),
        "run-boot" => command_run_boot(&flags),
        "run-suite" => command_run_suite(&flags),
        "parse-stats" => {
            let log_path = flags.required_path("--log")?;
            let log = fs::read_to_string(&log_path)
                .map_err(|error| format!("failed to read {}: {error}", log_path.display()))?;
            let stats = parse_memory_stats_line(&log).map_err(|error| format!("{error:?}"))?;
            println!("{stats:?}");
            Ok(())
        }
        other => Err(format!("unknown command '{other}'\n{USAGE}")),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

// Keep these constants referenced so documentation-facing marker names remain
// part of the tool's compile-time contract.
const _: () = {
    let _ = CATEGORY_CAPACITY_EXCEEDED.as_bytes();
    let _ = MARKER_MEMORY_VERIFICATION_PASSED.as_bytes();
    let _ = LIMINE_VERSION.as_bytes();
};
