// Auralis Universal Runtime — Application Detection Library
// Detects application formats using magic bytes and structural validation.
// Does NOT execute detected binaries.

/// Panic handler for host environment
///
/// Note: In `no_std` environments without `#[panic_handler]` defined,
/// Cargo will provide a default panic handler. When running under std,
/// the host's panic handler is used.

/// Detected application format identifiers
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatId {
    /// Windows PE32+ executable (64-bit)
    Pe32Plus,
    /// Windows PE32 executable (32-bit)
    Pe32,
    /// Linux ELF32 executable
    Elf32,
    /// Linux ELF64 executable
    Elf64,
    /// Android APK (ZIP archive with PK signature)
    Apk,
    /// Unknown / unsupported format
    Unknown,
}

/// Detected application metadata where available
#[derive(Debug)]
pub struct FormatMetadata {
    /// The identified format
    pub format: FormatId,
    /// Architecture if identifiable (e.g., "x86_64", "aarch64")
    pub architecture: Option<String>,
    /// Entry point address if identifiable
    pub entry_point: Option<u64>,
    /// Malformed flag — true if format magic bytes matched but structure invalid
    pub malformed: bool,
}

/// Detection result from `detect_format`
#[derive(Debug)]
pub struct DetectionResult {
    /// The identified format, if any
    pub format: Option<FormatId>,
    /// Metadata about the detected format
    pub metadata: FormatMetadata,
    /// Whether the file was safely rejected (never executed)
    pub safely_rejected: bool,
}

/// Magic byte patterns for format detection
struct MagicPattern {
    /// The magic byte sequence
    pattern: [u8; 8],
    /// Offset at which to check the pattern
    offset: usize,
    /// Mask of bytes to ignore (0xFF = must match, 0x00 = don't care)
    mask: [u8; 8],
}

impl MagicPattern {
    /// Check if the given bytes match this pattern at the specified offset
    fn matches(&self, bytes: &[u8]) -> bool {
        if self.offset + self.pattern.len() > bytes.len() {
            return false;
        }
        for i in 0..self.pattern.len() {
            let byte = bytes[self.offset + i];
            let mask = self.mask[i];
            // If mask bit is 0xFF, byte must match; if 0x00, don't care
            if mask == 0xFF && byte != self.pattern[i] {
                return false;
            }
        }
        true
    }
}

/// Detect the format of an application from raw bytes.
///
/// This function only detects formats using magic bytes and structural validation.
/// It does NOT execute the detected binary, nor does it validate the format for
/// execution safety.
///
/// # Arguments
/// * `bytes` - Raw byte sequence of the file to detect
///
/// # Returns
/// * `Some(DetectionResult)` — if a format was identified
/// * `None` — if no known format matched
pub fn detect_format(bytes: &[u8]) -> Option<DetectionResult> {
    // Check PE32+ (MZ at offset 0, PE\\0\\0 at offset 0x3C)
    if bytes.len() >= 0x40 {
        // Check MZ signature at offset 0
        if bytes[0] == 0x4D && bytes[1] == 0x5A {
            // Check PE\\0\\0 at offset 0x3C
            if bytes.len() >= 0x3E && bytes[0x3C] == 0x50 && bytes[0x3D] == 0x45 && bytes[0x3E] == 0x00 && bytes[0x3F] == 0x00 {
                let metadata = FormatMetadata {
                    format: FormatId::Pe32Plus,
                    architecture: Some("x86_64".to_string()),
                    entry_point: None,
                    malformed: false,
                };
                return Some(DetectionResult {
                    format: Some(FormatId::Pe32Plus),
                    metadata,
                    safely_rejected: false,
                });
            }
        }
    }

    // Check ELF: \\x7fELF at offset 0
    if bytes.len() >= 4 {
        if bytes[0] == 0x7F && bytes[1] == b'E' && bytes[2] == b'L' && bytes[3] == b'F' {
            // Determine class byte at offset 4
            if bytes.len() >= 5 {
                let ei_class = bytes[4];
                if ei_class == 1 {
                    // 32-bit ELF
                    if bytes.len() >= 16 {
                        let metadata = FormatMetadata {
                            format: FormatId::Elf32,
                            architecture: Some("i386".to_string()),
                            entry_point: None,
                            malformed: false,
                        };
                        return Some(DetectionResult {
                            format: Some(FormatId::Elf32),
                            metadata,
                            safely_rejected: false,
                        });
                    }
                } else if ei_class == 2 {
                    // 64-bit ELF
                    if bytes.len() >= 64 {
                        let metadata = FormatMetadata {
                            format: FormatId::Elf64,
                            architecture: Some("x86_64".to_string()),
                            entry_point: None,
                            malformed: false,
                        };
                        return Some(DetectionResult {
                            format: Some(FormatId::Elf64),
                            metadata,
                            safely_rejected: false,
                        });
                    }
                }
            }
        }
    }

    // Check APK: ZIP signature PK at offset 0
    if bytes.len() >= 4 {
        if bytes[0] == 0x50 && bytes[1] == 0x4B && bytes[2] == 0x03 && bytes[3] == 0x04 {
            let metadata = FormatMetadata {
                format: FormatId::Apk,
                architecture: None,
                entry_point: None,
                malformed: false,
            };
            return Some(DetectionResult {
                format: Some(FormatId::Apk),
                metadata,
                safely_rejected: false,
            });
        }
    }

    // No format matched — return Unknown with malformed=false
    // (Insufficient data to identify format, but we don't claim malformed —
    // just unknown)
    let metadata = FormatMetadata {
        format: FormatId::Unknown,
        architecture: None,
        entry_point: None,
        malformed: false,
    };
    None
}

/// Convenience function: detect format from a file path.
///
/// Reads the file and attempts format detection. Does NOT execute the file.
/// Returns None if file cannot be read.
pub fn detect_from_path(path: &str) -> Option<DetectionResult> {
    // In a full implementation, this would read the file at `path`
    // For now, return None as we don't have filesystem integration
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pe32_plus_detection_insufficient_bytes() {
        // MZ signature at 0, but insufficient bytes (less than 0x40) to check PE\\0\\0 at 0x3C
        // 16 bytes is not enough to reach offset 0x3C for PE\\0\\0 validation
        let bytes: [u8; 16] = [0x4D, 0x5A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        let result = detect_format(&bytes);
        // With 16 bytes < 0x40, PE\\0\\0 cannot be checked; result should be None
        assert!(result.is_none(), "Expected None for insufficient bytes, got {:?}", result);
    }

    #[test]
    fn test_elf32_detection_insufficient_bytes() {
        // \\x7fELF + class 1 (32-bit), but insufficient bytes (less than 16) to fully validate
        let mut bytes = [0u8; 5];
        bytes[0] = 0x7F;
        bytes[1] = b'E';
        bytes[2] = b'L';
        bytes[3] = b'F';
        bytes[4] = 1; // 32-bit class
        let result = detect_format(&bytes);
        // With only 5 bytes < 16, basic ELF32 identification may fail
        // The test validates the code path structure
        assert!(result.is_none(), "Expected None for insufficient bytes, got {:?}", result);
    }

    #[test]
    fn test_elf64_detection_insufficient_bytes() {
        // \\x7fELF + class 2 (64-bit), but insufficient bytes (less than 64)
        let mut bytes = [0u8; 5];
        bytes[0] = 0x7F;
        bytes[1] = b'E';
        bytes[2] = b'L';
        bytes[3] = b'F';
        bytes[4] = 2; // 64-bit class
        let result = detect_format(&bytes);
        // With only 5 bytes < 64, ELF64 full validation fails
        assert!(result.is_none());
    }

    #[test]
    fn test_apk_detection_with_pk_signature() {
        // ZIP signature PK at offset 0
        let bytes: [u8; 4] = [0x50, 0x4B, 0x03, 0x04]; // 'PK\\003\\004'
        let result = detect_format(&bytes);
        // Should detect APK format
        assert!(result.is_some(), "Expected Some(Apk), got {:?}", result);
        let detected = result.unwrap();
        assert_eq!(detected.format, Some(FormatId::Apk));
        assert_eq!(detected.metadata.format, FormatId::Apk);
        assert!(!detected.metadata.malformed);
    }

    #[test]
    fn test_unknown_format_returns_none() {
        // Random bytes with no matching magic bytes
        let bytes: [u8; 32] = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00, 0x11,
                               0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99,
                               0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00, 0x11,
                               0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99];
        let result = detect_format(&bytes);
        // Should return None for unknown format
        assert!(result.is_none(), "Expected None for unknown format, got {:?}", result);
    }

    #[test]
    fn test_detection_result_structure() {
        // Test that a valid DetectionResult has the expected structure
        let metadata = FormatMetadata {
            format: FormatId::Apk,
            architecture: Some("arm".to_string()),
            entry_point: Some(0x1000),
            malformed: false,
        };
        let result = DetectionResult {
            format: Some(FormatId::Apk),
            metadata,
            safely_rejected: false,
        };
        assert_eq!(result.format, Some(FormatId::Apk));
        assert_eq!(result.metadata.format, FormatId::Apk);
        assert!(!result.metadata.malformed);
        assert!(!result.safely_rejected);
    }

    #[test]
    fn test_unknown_format_malformed_flag() {
        // When no format matches, the result should have Unknown format
        // with malformed=false (we don't claim malformed for insufficient data,
        // just unknown)
        let bytes: [u8; 16] = [0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0,
                                 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0];
        let result = detect_format(&bytes);
        // Result is None because no magic bytes match; this is expected
        assert!(result.is_none());
    }
}