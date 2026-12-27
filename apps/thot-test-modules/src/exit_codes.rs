//! Exit codes for the failures of the disk and virtual machine tests.

/// Starts a message about a submission that the tools ran on but could not read.
pub(crate) const UNREADABLE: &str = "unreadable submission: ";

/// Choose the exit code of a test that could not finish its measurement.
///
/// An unreadable submission is a result, so its code is ordinary. Everything else is a
/// problem of the environment and needs a reserved code, or the student would be blamed.
///
/// # Parameters
/// - `message`: failure written by the test modules.
pub(crate) fn failure_code(message: &str) -> u8 {
    const RESERVED: [(&str, u8); 6] = [
        ("which is missing from the", 101),
        ("required inspection command", 101),
        ("no compatible UEFI firmware", 101),
        ("insufficient disk space", 107),
        ("nested KVM is unavailable", 109),
        ("deadline exhausted", 113),
    ];
    if message.starts_with(UNREADABLE) {
        return 4;
    }
    RESERVED
        .iter()
        .find(|(text, _)| message.contains(text))
        .map_or(112, |(_, code)| *code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unreadable_submission_has_an_ordinary_code() {
        for (message, code) in [
            ("unreadable submission: invalid CPIO header", 4),
            (
                "requires `virt-ls`, which is missing from the Debian guest",
                101,
            ),
            ("open assigned OVA: insufficient disk space at /work", 107),
            ("nested KVM is unavailable", 109),
            ("guestfish: inspection deadline exhausted", 113),
            ("virsh exited 1: cannot connect", 112),
        ] {
            assert_eq!(failure_code(message), code, "{message}");
        }
    }
}
