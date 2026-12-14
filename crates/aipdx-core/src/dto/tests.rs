//! Checks shared by the types sent to the frontend, and helpers for the tests of each
//! module.

use std::fmt::Debug;
use std::fs;
use std::path::PathBuf;

/// Synthetic text that must never show up in debug output.
pub(super) const CANARY: &str = "canary-5c1e-shown-text";

/// The directory of the generated TypeScript files, from the directory of this crate.
const GENERATED_DIR: [&str; 5] = ["..", "..", "src", "lib", "gen"];
/// The extension of a generated TypeScript file.
const GENERATED_EXTENSION: &str = ".ts";
/// The TypeScript type of whole numbers of any size. JSON carries numbers, which
/// TypeScript calls `number`; a doc comment that names this type fails the check too.
const BIGINT: &str = "bigint";

/// Where a generated TypeScript file declares its type.
const DECLARATION_START: &str = "export type ";

/// Every generated TypeScript file as committed. The text is built into the tests, so
/// that a test run that writes the bindings into the same directory cannot hand a
/// check a file that is half written.
const GENERATED: [&str; 22] = [
    include_str!("../../../../src/lib/gen/AppError.ts"),
    include_str!("../../../../src/lib/gen/BlockKind.ts"),
    include_str!("../../../../src/lib/gen/BlockView.ts"),
    include_str!("../../../../src/lib/gen/Cursor.ts"),
    include_str!("../../../../src/lib/gen/ErrorKind.ts"),
    include_str!("../../../../src/lib/gen/IndexPhase.ts"),
    include_str!("../../../../src/lib/gen/IndexProgress.ts"),
    include_str!("../../../../src/lib/gen/IndexStatus.ts"),
    include_str!("../../../../src/lib/gen/MessageView.ts"),
    include_str!("../../../../src/lib/gen/Page.ts"),
    include_str!("../../../../src/lib/gen/ProjectListRequest.ts"),
    include_str!("../../../../src/lib/gen/ProjectSummary.ts"),
    include_str!("../../../../src/lib/gen/Retention.ts"),
    include_str!("../../../../src/lib/gen/Role.ts"),
    include_str!("../../../../src/lib/gen/RootRef.ts"),
    include_str!("../../../../src/lib/gen/SessionHeader.ts"),
    include_str!("../../../../src/lib/gen/SessionListRequest.ts"),
    include_str!("../../../../src/lib/gen/SessionRequest.ts"),
    include_str!("../../../../src/lib/gen/SessionSummary.ts"),
    include_str!("../../../../src/lib/gen/SessionView.ts"),
    include_str!("../../../../src/lib/gen/ShownText.ts"),
    include_str!("../../../../src/lib/gen/SmokeInfo.ts"),
];

/// Fails when the plain or the pretty debug output of `value` holds [`CANARY`].
pub(super) fn assert_debug_hides_canary(value: &impl Debug) {
    for (form, output) in [
        ("plain", format!("{value:?}")),
        ("pretty", format!("{value:#?}")),
    ] {
        assert!(
            !output.contains(CANARY),
            "the {form} debug output shows the text"
        );
    }
}

/// The name of the type that a generated file declares.
fn declared_name(text: &str) -> &str {
    let (_, declaration) = text
        .split_once(DECLARATION_START)
        .expect("a generated file declares a type");
    let end = declaration
        .find(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .unwrap_or(declaration.len());
    &declaration[..end]
}

/// Every generated file by the name of the type it declares, in the order of the names.
fn generated() -> Vec<(&'static str, &'static str)> {
    let mut files: Vec<_> = GENERATED
        .iter()
        .map(|text| (declared_name(text), *text))
        .collect();
    files.sort_unstable();
    files
}

/// The table holds every file of the generated directory, each under the name of the
/// type it declares, so a type added to the bindings fails here until its file is
/// added to the table.
#[test]
fn every_generated_file_is_built_into_the_tests() {
    let dir: PathBuf = [env!("CARGO_MANIFEST_DIR")]
        .into_iter()
        .chain(GENERATED_DIR)
        .collect();
    let mut on_disk = Vec::new();
    for entry in fs::read_dir(dir).expect("the generated directory can be listed") {
        let name = entry
            .expect("an entry of the generated directory")
            .file_name();
        on_disk.push(
            name.into_string()
                .expect("a generated file has a Unicode name"),
        );
    }
    on_disk.sort();
    let built_in: Vec<String> = generated()
        .into_iter()
        .map(|(name, _)| format!("{name}{GENERATED_EXTENSION}"))
        .collect();
    assert_eq!(on_disk, built_in);
}

#[test]
fn no_generated_type_uses_bigint() {
    for (name, text) in generated() {
        assert!(
            !text.contains(BIGINT),
            "{name} declares a bigint, which JSON does not carry"
        );
    }
}

#[cfg(feature = "ts")]
mod bindings {
    use std::any::TypeId;
    use std::collections::{BTreeMap, BTreeSet};

    use ts_rs::{Config, TS, TypeVisitor};

    use crate::dto::error::AppError;
    use crate::dto::page::Page;
    use crate::dto::project::{ProjectListRequest, ProjectSummary};
    use crate::dto::session::{SessionListRequest, SessionRequest, SessionSummary, SessionView};
    use crate::dto::smoke::SmokeInfo;
    use crate::dto::status::{IndexProgress, IndexStatus};

    use super::generated;

    /// Collects the declaration of every exported type it reaches, by name.
    struct Declarations {
        cfg: Config,
        seen: BTreeSet<TypeId>,
        found: BTreeMap<String, String>,
    }

    impl TypeVisitor for Declarations {
        fn visit<T: TS + 'static + ?Sized>(&mut self) {
            if !self.seen.insert(TypeId::of::<T>()) {
                return;
            }
            if T::output_path().is_some() {
                self.found.insert(T::ident(&self.cfg), T::decl(&self.cfg));
            }
            T::visit_dependencies(self);
            T::visit_generics(self);
        }
    }

    /// The declarations of the arguments and results of the commands and of every type
    /// they use: the files that the bindings check generates.
    fn reachable_declarations() -> BTreeMap<String, String> {
        let mut visitor = Declarations {
            cfg: Config::new(),
            seen: BTreeSet::new(),
            found: BTreeMap::new(),
        };
        visitor.visit::<ProjectListRequest>();
        visitor.visit::<Vec<ProjectSummary>>();
        visitor.visit::<SessionListRequest>();
        visitor.visit::<Page<SessionSummary>>();
        visitor.visit::<SessionRequest>();
        visitor.visit::<SessionView>();
        visitor.visit::<IndexProgress>();
        visitor.visit::<IndexStatus>();
        visitor.visit::<AppError>();
        visitor.visit::<SmokeInfo>();
        visitor.found
    }

    #[test]
    fn every_exported_type_is_reached() {
        let reached: Vec<String> = reachable_declarations().into_keys().collect();
        let generated: Vec<&str> = generated().into_iter().map(|(name, _)| name).collect();
        assert_eq!(reached, generated);
    }

    #[test]
    fn no_exported_type_uses_bigint() {
        for (name, declaration) in reachable_declarations() {
            assert!(
                !declaration.contains("bigint"),
                "{name} declares a bigint, which JSON does not carry"
            );
        }
    }
}
