//! The native mods compiled into a game, and their executable-adjacent packages.
use crate::{
    Manifest,
    mod_list::NATIVE_DIR,
    packages::{self, AdjacentManifest, ReadError},
};
use std::path::{Path, PathBuf};

use mod_vocab::__private::native::BuiltMod;

/// Validated once before installing hooks. Vanilla explicitly supplies an empty inventory.
#[derive(Debug, Default)]
pub struct Runtime {
    built: Vec<BuiltMod>,
    packages: Vec<AdjacentManifest>,
}

impl Runtime {
    pub fn built(&self) -> &[BuiltMod] {
        &self.built
    }

    pub fn packages(&self) -> &[AdjacentManifest] {
        &self.packages
    }

    /// Validate compiled native mods (`built`, expecting `builtin = false`) and active built-in
    /// mods (`builtins`, expecting `builtin = true`) against executable-adjacent package folders
    /// under `sunrise-native-mods/`. A built-in may be an archive there ([`packages::staged_builtin`]).
    pub fn load_with_builtins(
        executable: &Path,
        built: &[BuiltMod],
        builtins: &[BuiltMod],
    ) -> Result<Self, RuntimeError> {
        let root = executable.with_file_name(NATIVE_DIR);
        let mut all_built = Vec::with_capacity(built.len() + builtins.len());
        all_built.extend_from_slice(built);
        all_built.extend_from_slice(builtins);
        let mut packages = Vec::with_capacity(all_built.len());
        let mut refused = Vec::new();
        for (expected, expected_builtin) in built
            .iter()
            .map(|entry| (entry, false))
            .chain(builtins.iter().map(|entry| (entry, true)))
        {
            let (path, package) = if expected_builtin {
                let path = packages::staged_builtin(&root, expected.id);
                let package = packages::read_builtin(&path);
                (path, package)
            } else {
                let path = root.join(expected.id);
                let package = packages::read_native(&path);
                (path, package)
            };
            match package {
                Ok(package) => {
                    let m = &package.manifest;
                    if m.id != expected.id
                        || crate::manifest::parse_version(expected.version).as_ref()
                            != Ok(&m.version)
                        || m.side != expected.side
                        || m.builtin != expected_builtin
                    {
                        refused.push(PackageError::Identity {
                            expected: *expected,
                            expected_builtin,
                            path,
                            found: Box::new(package.manifest),
                        });
                    } else {
                        packages.push(package);
                    }
                }
                Err(source) => refused.push(PackageError::Read {
                    expected: *expected,
                    source,
                }),
            }
        }
        if refused.is_empty() {
            Ok(Self {
                built: all_built,
                packages,
            })
        } else {
            Err(RuntimeError { refused })
        }
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub enum PackageError {
    Read {
        expected: BuiltMod,
        source: ReadError,
    },
    Identity {
        expected: BuiltMod,
        expected_builtin: bool,
        path: PathBuf,
        found: Box<Manifest>,
    },
}

#[derive(Debug)]
pub struct RuntimeError {
    pub refused: Vec<PackageError>,
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Compiled native mods cannot be loaded:")?;
        for problem in &self.refused {
            match problem {
                PackageError::Read { expected, source } => {
                    writeln!(f, "{} {}: {source}", expected.id, expected.version)?;
                }
                PackageError::Identity {
                    expected,
                    expected_builtin,
                    path,
                    found,
                } => {
                    let kind = |builtin: bool| if builtin { "built-in" } else { "native" };
                    writeln!(
                        f,
                        "{} {} ({:?}, {}) requires its code package at {}; found {} {} ({:?}, {})",
                        expected.id,
                        expected.version,
                        expected.side,
                        kind(*expected_builtin),
                        path.display(),
                        found.id,
                        found.version,
                        found.side,
                        kind(found.builtin),
                    )?;
                }
            }
        }
        write!(
            f,
            "Restore the packages exported with this executable, or rebuild it."
        )
    }
}
impl std::error::Error for RuntimeError {}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_vocab::Side;

    const BUILT: &[BuiltMod] = &[
        BuiltMod {
            id: "machines",
            version: "1.2.3",
            side: Side::Both,
        },
        BuiltMod {
            id: "local",
            version: "2.0.0",
            side: Side::Client,
        },
    ];

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "sunrise-native-runtime-{}-{label}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn package(&self, expected: BuiltMod, native: bool) -> PathBuf {
            let path = self.0.join(NATIVE_DIR).join(expected.id);
            std::fs::create_dir_all(&path).unwrap();
            let mut text = format!(
                "id = '{}'\nname = 'A mod'\nversion = '{}'\napi = '0.2'\nside = '{}'\ncapabilities = ['registries']\n",
                expected.id,
                expected.version,
                match expected.side {
                    Side::Both => "both",
                    Side::Server => "server",
                    _ => "client",
                }
            );
            if native {
                text += &format!(
                    "[native]\ngame = '26.3'\nsunrise = '{}'\nmixins = '{}'\n",
                    "a".repeat(40),
                    "b".repeat(40)
                );
                std::fs::write(
                    path.join("Cargo.toml"),
                    "[package]\nname = 'different_name'\nversion = '9.9.9'\n",
                )
                .unwrap();
                std::fs::create_dir_all(path.join("src")).unwrap();
                std::fs::write(path.join("src/lib.rs"), "// native code").unwrap();
            }
            std::fs::write(path.join("sunrise-mod.toml"), text).unwrap();
            path
        }
        fn load(&self) -> Result<Runtime, RuntimeError> {
            Runtime::load_with_builtins(&self.0.join("sunrise-engine"), BUILT, &[])
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn packages_follow_the_executable_and_manifest_not_cargo_identity() {
        let f = Fixture::new("identity");
        for expected in BUILT {
            f.package(*expected, true);
        }
        let runtime = f.load().unwrap();
        assert_eq!(runtime.packages.len(), 2);
        assert_eq!(runtime.packages[0].manifest.id, "machines");
        assert_eq!(runtime.packages[0].manifest.version.to_string(), "1.2.3");
        assert_eq!(
            runtime.packages[0].path,
            f.0.join(NATIVE_DIR).join("machines")
        );
    }

    #[test]
    fn every_missing_package_is_named_in_one_refusal() {
        let f = Fixture::new("missing");
        let error = f.load().unwrap_err();
        assert_eq!(error.refused.len(), 2);
        let message = error.to_string();
        for expected in BUILT {
            assert!(message.contains(expected.id), "{message}");
        }
        assert!(message.contains("Restore the packages"));
    }

    #[test]
    fn changing_an_identity_version_or_side_refuses_startup() {
        for (label, changed) in [
            (
                "id",
                BuiltMod {
                    id: "other",
                    ..BUILT[0]
                },
            ),
            (
                "version",
                BuiltMod {
                    version: "1.2.4",
                    ..BUILT[0]
                },
            ),
            (
                "side",
                BuiltMod {
                    side: Side::Client,
                    ..BUILT[0]
                },
            ),
        ] {
            let f = Fixture::new(label);
            let changed_path = f.package(changed, true);
            if changed.id != BUILT[0].id {
                std::fs::rename(changed_path, f.0.join(NATIVE_DIR).join(BUILT[0].id)).unwrap();
            }
            f.package(BUILT[1], true);
            let error = f.load().unwrap_err();
            assert!(
                matches!(&error.refused[..], [PackageError::Identity { expected, .. }] if expected.id == "machines")
            );
        }
    }

    #[test]
    fn a_content_package_cannot_replace_a_compiled_code_mod() {
        let f = Fixture::new("content");
        f.package(BUILT[0], false);
        f.package(BUILT[1], true);
        assert!(matches!(
            &f.load().unwrap_err().refused[..],
            [PackageError::Read { source: ReadError::NotNative { id, .. }, .. }] if id == "machines"
        ));
    }

    #[test]
    fn a_corrupt_manifest_is_not_treated_as_an_unmodded_build() {
        let f = Fixture::new("corrupt");
        let path = f.package(BUILT[0], true);
        std::fs::write(path.join("sunrise-mod.toml"), "not a manifest").unwrap();
        f.package(BUILT[1], true);
        assert!(matches!(
            &f.load().unwrap_err().refused[..],
            [PackageError::Read { .. }]
        ));
    }

    /// `<id>.smod` in the executable's native folder, holding `manifest` and one asset.
    fn staged_archive(f: &Fixture, id: &str, manifest: &str) -> PathBuf {
        use std::io::Write as _;
        let root = f.0.join(NATIVE_DIR);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(format!("{id}.smod"));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, text) in [
            ("sunrise-mod.toml", manifest),
            ("assets/sunrise_probe/lang/en_us.json", "{}"),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    const PROBE: BuiltMod = BuiltMod {
        id: "sunrise_probe",
        version: "0.1.0",
        side: Side::Client,
    };
    const PROBE_MANIFEST: &str = "id = 'sunrise_probe'\nname = 'Probe'\nversion = '0.1.0'\nside = 'client'\nbuiltin = true\n";

    #[test]
    fn a_builtin_loads_from_its_staged_archive_before_a_stale_folder() {
        let f = Fixture::new("archive");
        let executable = f.0.join("sunrise-client");
        // What an update that replaced the folder by the archive may leave behind.
        std::fs::create_dir_all(f.0.join(NATIVE_DIR).join(PROBE.id).join("assets")).unwrap();
        let path = staged_archive(&f, PROBE.id, PROBE_MANIFEST);
        assert_eq!(
            packages::staged_builtin_manifest(&executable, PROBE.id).unwrap(),
            PROBE_MANIFEST
        );
        let rt = Runtime::load_with_builtins(&executable, &[], &[PROBE]).unwrap();
        assert_eq!(rt.packages()[0].path, path);
        let source = crate::content::ContentSource::open(&path).unwrap();
        assert!(source.is_archive());
        assert_eq!(
            source.names()[..],
            ["assets/sunrise_probe/lang/en_us.json".to_owned()]
        );
        // Installed like any mod, the same archive is still refused.
        let error = crate::Package::read(&path).err().expect("refused");
        assert!(error.contains("cannot be packaged"), "{error}");
    }

    #[test]
    fn a_staged_archive_must_hold_the_expected_builtin() {
        for (label, manifest) in [
            ("archive-version", PROBE_MANIFEST.replace("0.1.0", "0.2.0")),
            (
                "archive-content",
                PROBE_MANIFEST.replace("builtin = true\n", "api = '0.2'\n"),
            ),
        ] {
            let f = Fixture::new(label);
            staged_archive(&f, PROBE.id, &manifest);
            let error = Runtime::load_with_builtins(&f.0.join("sunrise-client"), &[], &[PROBE])
                .unwrap_err();
            assert_eq!(error.refused.len(), 1, "{label}: {error}");
        }
        // A compiled (non built-in) mod is never read from an archive.
        let f = Fixture::new("archive-native");
        staged_archive(&f, PROBE.id, PROBE_MANIFEST);
        assert!(Runtime::load_with_builtins(&f.0.join("sunrise-client"), &[PROBE], &[]).is_err());
    }

    #[test]
    fn a_missing_builtin_manifest_names_its_path() {
        let f = Fixture::new("archive-missing");
        let error = packages::staged_builtin_manifest(&f.0.join("sunrise-client"), PROBE.id)
            .unwrap_err()
            .to_string();
        assert!(error.contains(PROBE.id), "{error}");
    }

    #[test]
    fn builtin_package_loads_and_cannot_impersonate_native_or_vice_versa() {
        let f = Fixture::new("builtin");
        let builtin_meta = BuiltMod {
            id: "sunrise_probe",
            version: "0.1.0",
            side: Side::Client,
        };
        let path = f.0.join(NATIVE_DIR).join(builtin_meta.id);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join("sunrise-mod.toml"),
            "id = 'sunrise_probe'\nname = 'Probe'\nversion = '0.1.0'\nside = 'client'\nbuiltin = true\n",
        )
        .unwrap();
        let rt =
            Runtime::load_with_builtins(&f.0.join("sunrise-client"), &[], &[builtin_meta]).unwrap();
        assert_eq!(rt.built(), &[builtin_meta]);
        assert!(rt.packages()[0].manifest.builtin);
        // Same built-in folder refused when expected as a dynamic native mod.
        let err = Runtime::load_with_builtins(&f.0.join("sunrise-client"), &[builtin_meta], &[])
            .unwrap_err();
        assert!(matches!(
            &err.refused[..],
            [PackageError::Identity {
                expected_builtin: false,
                ..
            }]
        ));
        // A [native] folder refused when expected as a built-in.
        let native_meta = BuiltMod {
            id: "sunrise_fake",
            version: "0.1.0",
            side: Side::Client,
        };
        f.package(native_meta, true);
        let err = Runtime::load_with_builtins(&f.0.join("sunrise-client"), &[], &[native_meta])
            .unwrap_err();
        assert!(matches!(
            &err.refused[..],
            [PackageError::Identity {
                expected_builtin: true,
                ..
            }]
        ));
    }
}
