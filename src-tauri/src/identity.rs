//! Separate identity for development and debug builds, so they never share the
//! data directory of an installed release build.

/// Suffix of the development build identifier.
pub const DEV_SUFFIX: &str = ".dev";

/// Reports whether a binary built this way must use the development identity:
/// every debug build, and every build that loads the frontend from the
/// development server, whatever its Cargo profile.
#[must_use]
pub const fn requires_dev_identity(debug_assertions: bool, loads_dev_server: bool) -> bool {
    debug_assertions || loads_dev_server
}

/// [`requires_dev_identity`] for the running binary. Tauri loads the development
/// server whenever the CLI did not enable its `custom-protocol` feature, which
/// `cargo build --release` and `tauri dev --release` leave off.
#[must_use]
pub const fn binary_requires_dev_identity() -> bool {
    build_requires_dev_identity(tauri::is_dev())
}

/// [`requires_dev_identity`] for a binary compiled like this one, given whether it
/// loads the development server. Test binaries always load it, so their tests reach
/// the part that the debug assertions decide through this.
#[must_use]
pub const fn build_requires_dev_identity(loads_dev_server: bool) -> bool {
    requires_dev_identity(cfg!(debug_assertions), loads_dev_server)
}

/// Raised when the identifier still lacks [`DEV_SUFFIX`] after it was applied.
#[derive(Debug, PartialEq, Eq)]
pub struct MissingDevSuffix {
    identifier: String,
}

impl std::fmt::Display for MissingDevSuffix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "refusing to start: development build identifier {:?} does not end with {DEV_SUFFIX:?}",
            self.identifier
        )
    }
}

impl std::error::Error for MissingDevSuffix {}

/// Appends [`DEV_SUFFIX`] unless the identifier already ends with it, so the
/// development configuration file and this guard can both apply it.
#[must_use]
pub fn with_dev_suffix(identifier: &str) -> String {
    if identifier.ends_with(DEV_SUFFIX) {
        identifier.to_owned()
    } else {
        format!("{identifier}{DEV_SUFFIX}")
    }
}

/// Rewrites `identifier` to its development form and checks the result.
///
/// # Errors
///
/// Fails when the rewritten identifier does not end with [`DEV_SUFFIX`]; the
/// application must not start then.
pub fn enforce_dev_identifier(identifier: &mut String) -> Result<(), MissingDevSuffix> {
    *identifier = with_dev_suffix(identifier);
    check_dev_identifier(identifier)
}

/// Checks that `identifier` ends with [`DEV_SUFFIX`].
///
/// # Errors
///
/// Fails when the suffix is missing.
pub fn check_dev_identifier(identifier: &str) -> Result<(), MissingDevSuffix> {
    if identifier.ends_with(DEV_SUFFIX) {
        Ok(())
    } else {
        Err(MissingDevSuffix {
            identifier: identifier.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexer::BuildKind;

    /// Identifier from `tauri.conf.json`: what a build without `-c` starts with.
    fn base_identifier() -> String {
        identifier_of(include_str!("../tauri.conf.json"))
    }

    /// Identifier from `tauri.dev.conf.json`: what `-c` merges in.
    fn merged_dev_identifier() -> String {
        identifier_of(include_str!("../tauri.dev.conf.json"))
    }

    fn identifier_of(config: &str) -> String {
        let config: serde_json::Value = serde_json::from_str(config).expect("config parses");
        config["identifier"]
            .as_str()
            .expect("config has an identifier")
            .to_owned()
    }

    #[test]
    fn every_build_except_a_bundled_release_requires_the_dev_identity() {
        assert!(requires_dev_identity(true, true));
        assert!(requires_dev_identity(true, false));
        assert!(requires_dev_identity(false, true));
        assert!(!requires_dev_identity(false, false));
    }

    #[test]
    fn suffix_is_appended_once() {
        let once = with_dev_suffix("io.example.app");
        assert_eq!(once, "io.example.app.dev");
        assert_eq!(with_dev_suffix(&once), once);
    }

    #[test]
    fn build_without_dev_config_gets_the_dev_identifier() {
        let mut identifier = base_identifier();
        assert!(!identifier.ends_with(DEV_SUFFIX));
        enforce_dev_identifier(&mut identifier).expect("guard accepts the result");
        assert_eq!(identifier, format!("{}{DEV_SUFFIX}", base_identifier()));
    }

    #[test]
    fn build_with_dev_config_keeps_the_dev_identifier() {
        let mut identifier = merged_dev_identifier();
        enforce_dev_identifier(&mut identifier).expect("guard accepts the result");
        assert_eq!(identifier, merged_dev_identifier());
        assert_eq!(identifier, format!("{}{DEV_SUFFIX}", base_identifier()));
    }

    /// The identifier that `main` starts with, for a binary compiled like this test
    /// binary but bundling its frontend instead of loading the development server.
    fn identifier_of_a_bundled_build() -> String {
        let mut identifier = base_identifier();
        if build_requires_dev_identity(false) {
            enforce_dev_identifier(&mut identifier).expect("guard accepts the result");
        }
        identifier
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_debug_binary_is_a_development_build_under_the_dev_identity() {
        assert!(build_requires_dev_identity(false));
        assert_eq!(
            BuildKind::of(build_requires_dev_identity(false)),
            BuildKind::Development
        );
        assert!(identifier_of_a_bundled_build().ends_with(DEV_SUFFIX));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn a_bundled_release_binary_is_a_release_build_under_its_own_identity() {
        assert!(!build_requires_dev_identity(false));
        assert_eq!(
            BuildKind::of(build_requires_dev_identity(false)),
            BuildKind::Release
        );
        assert_eq!(identifier_of_a_bundled_build(), base_identifier());
    }

    #[test]
    fn identifier_without_suffix_is_refused() {
        let error = check_dev_identifier("io.example.app").expect_err("guard refuses");
        assert!(error.to_string().contains("io.example.app"));
        assert!(check_dev_identifier("io.example.app.dev").is_ok());
    }
}
