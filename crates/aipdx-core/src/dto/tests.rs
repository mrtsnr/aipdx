//! Checks shared by the types sent to the frontend, and helpers for the tests of each
//! module.

use std::fmt::Debug;

/// Synthetic text that must never show up in debug output.
pub(super) const CANARY: &str = "canary-5c1e-shown-text";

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

    /// Every type that the bindings hold, by its TypeScript name.
    const EXPORTED: [&str; 22] = [
        "AppError",
        "BlockKind",
        "BlockView",
        "Cursor",
        "ErrorKind",
        "IndexPhase",
        "IndexProgress",
        "IndexStatus",
        "MessageView",
        "Page",
        "ProjectListRequest",
        "ProjectSummary",
        "Retention",
        "Role",
        "RootRef",
        "SessionHeader",
        "SessionListRequest",
        "SessionRequest",
        "SessionSummary",
        "SessionView",
        "ShownText",
        "SmokeInfo",
    ];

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
        let names: Vec<String> = reachable_declarations().into_keys().collect();
        assert_eq!(names, EXPORTED);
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
