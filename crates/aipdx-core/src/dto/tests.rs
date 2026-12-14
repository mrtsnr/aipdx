//! Checks shared by the types sent to the frontend, and helpers for the tests of each
//! module.

use std::fmt::Debug;
use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

/// Synthetic text that must never show up in debug output.
pub(super) const CANARY: &str = "canary-5c1e-shown-text";

/// The directory of the generated TypeScript files, from the directory of this crate.
const GENERATED_DIR: [&str; 5] = ["..", "..", "src", "lib", "gen"];
/// The extension of a generated TypeScript file.
const GENERATED_EXTENSION: &str = ".ts";
/// A number with a fraction, which a TypeScript `number` allows.
const NOT_WHOLE: f64 = 1.5;
/// A number past every 64-bit integer, which a TypeScript `number` allows.
const PAST_EVERY_INTEGER: f64 = 1e300;
/// A number below zero, which a TypeScript `number` allows.
const BELOW_ZERO: i64 = -1;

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

/// Numbers that a TypeScript `number` allows and a row id does not: a fraction, a
/// number past every 64-bit integer and the first whole number past `i64::MAX`.
pub(super) fn numbers_no_row_id_takes() -> [Value; 3] {
    [
        json!(NOT_WHOLE),
        json!(PAST_EVERY_INTEGER),
        json!(i64::MAX.unsigned_abs() + 1),
    ]
}

/// Numbers that a TypeScript `number` allows and a page size does not: a number
/// below zero, a fraction and the first whole number past `u32::MAX`.
pub(super) fn numbers_no_limit_takes() -> [Value; 3] {
    [
        json!(BELOW_ZERO),
        json!(NOT_WHOLE),
        json!(u64::from(u32::MAX) + 1),
    ]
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

/// Holds the generated TypeScript to the JSON that the backend sends and reads: every
/// sample value of every type must be a value of its generated type, with exactly the
/// fields that the type declares, and the samples together must meet every type,
/// every field (with `null` and with a value where it may be `null`) and every string
/// of a union.
mod typescript {
    use std::collections::{BTreeMap, BTreeSet};

    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    use super::GENERATED;
    use crate::dto::error::{AppError, ErrorKind};
    use crate::dto::page::{Cursor, Page};
    use crate::dto::project::{ProjectListRequest, ProjectSummary, RootRef};
    use crate::dto::session::{
        BlockKind, BlockView, MessageView, Role, SessionHeader, SessionListRequest, SessionRequest,
        SessionSummary, SessionView,
    };
    use crate::dto::smoke::SmokeInfo;
    use crate::dto::status::{IndexPhase, IndexProgress, IndexStatus};
    use crate::dto::text::ShownText;
    use crate::index::write::PassProgress;

    /// The punctuation of the generated declarations.
    const MARKS: &str = "{}<>,:|;=";
    /// A row id, a time or a count in the samples.
    const NUMBER: i64 = 1;
    /// A page size in the samples.
    const LIMIT: u32 = 50;
    /// Declarations that the check of the check reads instead of the generated files.
    const PROBE_FILES: [&str; 2] = [
        "export type Probe = { text: string, count: number, kind: Kind, note: string | null, };",
        "export type Kind = \"a\" | \"b\";",
    ];
    /// The types and fields that the generated files declare as any string, also by
    /// way of a name that stands for `string`, in the order of the files: free text,
    /// ids, the opaque cursor, and the version, bundle identifier and data directory of
    /// the smoke check. A union of strings declared as any string would still take every
    /// sample, so the list holds the declarations to their width.
    const PLAIN_STRINGS: [&str; 22] = [
        "AppError.message",
        "BlockView.text",
        "BlockView.tool_name",
        "Cursor",
        "Page.next_cursor",
        "ProjectSummary.cwd",
        "ProjectSummary.display_name",
        "RootRef.display_path",
        "SessionHeader.id",
        "SessionHeader.title",
        "SessionHeader.cwd",
        "SessionListRequest.cursor",
        "SessionRequest.id",
        "SessionRequest.agent_id",
        "SessionRequest.cursor",
        "SessionSummary.id",
        "SessionSummary.title",
        "SessionSummary.cwd",
        "ShownText",
        "SmokeInfo.webkit_version",
        "SmokeInfo.identifier",
        "SmokeInfo.data_dir",
    ];

    const ROLES: [Role; 2] = [Role::User, Role::Assistant];
    const BLOCK_KINDS: [BlockKind; 9] = [
        BlockKind::Text,
        BlockKind::ToolUse,
        BlockKind::ToolResult,
        BlockKind::Thinking,
        BlockKind::RedactedThinking,
        BlockKind::Image,
        BlockKind::Document,
        BlockKind::Title,
        BlockKind::Other,
    ];
    const PHASES: [IndexPhase; 5] = [
        IndexPhase::Starting,
        IndexPhase::Scanning,
        IndexPhase::Indexing,
        IndexPhase::Ready,
        IndexPhase::Failed,
    ];
    const ERROR_KINDS: [ErrorKind; 14] = [
        ErrorKind::IndexUnavailable,
        ErrorKind::IndexMissing,
        ErrorKind::IndexNotReady,
        ErrorKind::IndexNewerSchema,
        ErrorKind::IndexUnusable,
        ErrorKind::IndexBusy,
        ErrorKind::IndexCorrupt,
        ErrorKind::IndexFailed,
        ErrorKind::IndexSetupFailed,
        ErrorKind::IndexCrashed,
        ErrorKind::InvalidCursor,
        ErrorKind::InvalidArgument,
        ErrorKind::NotFound,
        ErrorKind::Internal,
    ];

    /// A piece of a generated file.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Token {
        /// A name or a keyword.
        Word(String),
        /// A string literal, without its quotes.
        Text(String),
        /// A punctuation character.
        Mark(char),
    }

    /// A TypeScript type, in the forms that ts-rs writes for these types.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum TsType {
        Null,
        Boolean,
        Number,
        String,
        Never,
        Literal(String),
        Array(Box<TsType>),
        Union(Vec<TsType>),
        Object(Vec<(String, TsType)>),
        Named(String, Vec<TsType>),
    }

    /// A generated declaration: `export type Name<Params> = Body;`.
    #[derive(Clone, Debug)]
    struct Declaration {
        params: Vec<String>,
        body: TsType,
    }

    /// Reads the tokens of one generated file.
    struct Parser {
        tokens: Vec<Token>,
        at: usize,
    }

    /// What the samples have met of the declarations: names of types, fields of
    /// objects (with whether the value was `null`) and strings of unions.
    #[derive(Default)]
    struct Met {
        types: BTreeSet<String>,
        fields: BTreeSet<(String, String, bool)>,
        strings: BTreeSet<(String, String)>,
    }

    /// The generated declarations and what the samples have met of them.
    struct Contract {
        declarations: BTreeMap<String, Declaration>,
        met: Met,
    }

    #[test]
    fn the_generated_typescript_matches_the_json_of_every_type() {
        let unmet = Contract::of(&GENERATED).unmet_after(samples());
        assert!(unmet.is_empty(), "no sample meets {unmet:?}");
    }

    #[test]
    fn only_the_listed_types_and_fields_take_any_string() {
        assert_eq!(Contract::of(&GENERATED).any_strings(), PLAIN_STRINGS);
    }

    #[test]
    fn the_check_finds_any_string_behind_names_arrays_and_type_arguments() {
        let files = [
            "export type Wide = { tags: Array<Alias> | null, held: Holder<Alias>, \
             kind: Kind, count: number, };",
            "export type Alias = string;",
            "export type Holder<T> = { item: T, };",
            PROBE_FILES[1],
        ];
        assert_eq!(
            Contract::of(&files).any_strings(),
            ["Alias", "Wide.tags", "Wide.held"]
        );
    }

    #[test]
    fn the_check_takes_values_that_fit_and_names_what_they_leave_unmet() {
        let fitting = vec![("Probe", probe_sample())];
        let unmet = Contract::of(&PROBE_FILES).unmet_after(fitting);
        assert_eq!(unmet, ["Kind b", "Probe.note with a value"]);
        let mut other = probe_sample();
        other["kind"] = json!("b");
        other["note"] = json!("");
        let both = vec![("Probe", probe_sample()), ("Probe", other)];
        assert!(Contract::of(&PROBE_FILES).unmet_after(both).is_empty());
    }

    #[test]
    #[should_panic(expected = "does not fit its type String")]
    fn the_check_refuses_a_number_declared_as_a_string() {
        check_probe("text", json!(NUMBER));
    }

    #[test]
    #[should_panic(expected = "does not fit its type Number")]
    fn the_check_refuses_a_string_declared_as_a_number() {
        check_probe("count", json!(""));
    }

    #[test]
    #[should_panic(expected = "does not fit its type String")]
    fn the_check_refuses_a_null_where_none_is_declared() {
        check_probe("text", Value::Null);
    }

    #[test]
    #[should_panic(expected = "is none of its strings")]
    fn the_check_refuses_a_string_outside_the_union() {
        check_probe("kind", json!("c"));
    }

    #[test]
    #[should_panic(expected = "the fields of Probe")]
    fn the_check_refuses_a_field_under_another_name() {
        let mut sample = probe_sample();
        let text = sample["text"].take();
        let fields = sample.as_object_mut().expect("an object");
        fields.remove("text");
        fields.insert("txt".to_owned(), text);
        Contract::of(&PROBE_FILES).unmet_after(vec![("Probe", sample)]);
    }

    #[test]
    #[should_panic(expected = "bigint is not a generated type")]
    fn the_check_refuses_a_bigint() {
        let files = ["export type Wide = { id: bigint, };"];
        Contract::of(&files).unmet_after(vec![("Wide", json!({ "id": NUMBER }))]);
    }

    #[test]
    #[should_panic(expected = "two files declare Kind")]
    fn the_check_refuses_two_files_of_one_type() {
        Contract::of(&[PROBE_FILES[1], PROBE_FILES[1]]);
    }

    /// A value of the probe declaration with its first string.
    fn probe_sample() -> Value {
        json!({"text": "", "count": NUMBER, "kind": "a", "note": null})
    }

    /// Checks the probe sample with `field` set to `value`.
    fn check_probe(field: &str, value: Value) {
        let mut sample = probe_sample();
        sample[field] = value;
        Contract::of(&PROBE_FILES).unmet_after(vec![("Probe", sample)]);
    }

    /// Splits a generated file into tokens, leaving out white space and comments.
    fn tokens(text: &str) -> Vec<Token> {
        let mut tokens = Vec::new();
        let mut rest = text.trim_start();
        while let Some(first) = rest.chars().next() {
            if let Some(after) = rest.strip_prefix("//") {
                rest = after.split_once('\n').map_or("", |(_, next)| next);
            } else if let Some(after) = rest.strip_prefix("/*") {
                rest = after.split_once("*/").expect("a comment ends").1;
            } else if let Some(after) = rest.strip_prefix('"') {
                let (literal, next) = after.split_once('"').expect("a string ends");
                tokens.push(Token::Text(literal.to_owned()));
                rest = next;
            } else if MARKS.contains(first) {
                tokens.push(Token::Mark(first));
                rest = &rest[first.len_utf8()..];
            } else {
                let end = rest
                    .find(|character: char| {
                        !(character.is_ascii_alphanumeric() || character == '_')
                    })
                    .unwrap_or(rest.len());
                assert!(end > 0, "a generated file holds an unknown character");
                tokens.push(Token::Word(rest[..end].to_owned()));
                rest = &rest[end..];
            }
            rest = rest.trim_start();
        }
        tokens
    }

    impl Parser {
        /// The name and the declaration of a generated file.
        fn file(text: &str) -> (String, Declaration) {
            let mut parser = Self {
                tokens: tokens(text),
                at: 0,
            };
            while parser.peek() == Some(&Token::Word("import".to_owned())) {
                while parser.next() != Token::Mark(';') {}
            }
            assert_eq!(parser.word(), "export");
            assert_eq!(parser.word(), "type");
            let name = parser.word();
            let mut params = Vec::new();
            if parser.eat('<') {
                params = parser.list(Self::word);
            }
            parser.expect('=');
            let body = parser.union();
            parser.expect(';');
            assert_eq!(parser.peek(), None, "{name} goes on after its declaration");
            (name, Declaration { params, body })
        }

        fn peek(&self) -> Option<&Token> {
            self.tokens.get(self.at)
        }

        fn next(&mut self) -> Token {
            let token = self.peek().cloned().expect("the declaration goes on");
            self.at += 1;
            token
        }

        fn eat(&mut self, mark: char) -> bool {
            let found = self.peek() == Some(&Token::Mark(mark));
            if found {
                self.at += 1;
            }
            found
        }

        fn expect(&mut self, mark: char) {
            assert!(self.eat(mark), "the declaration lacks `{mark}`");
        }

        fn word(&mut self) -> String {
            match self.next() {
                Token::Word(word) => word,
                other => panic!("a name was expected, not {other:?}"),
            }
        }

        /// Items up to and with the closing `>`, separated by commas.
        fn list<T>(&mut self, item: fn(&mut Self) -> T) -> Vec<T> {
            let mut items = vec![item(self)];
            while self.eat(',') {
                items.push(item(self));
            }
            self.expect('>');
            items
        }

        fn union(&mut self) -> TsType {
            let mut alternatives = vec![self.single()];
            while self.eat('|') {
                alternatives.push(self.single());
            }
            if alternatives.len() == 1 {
                alternatives.remove(0)
            } else {
                TsType::Union(alternatives)
            }
        }

        fn single(&mut self) -> TsType {
            match self.next() {
                Token::Mark('{') => TsType::Object(self.fields()),
                Token::Text(literal) => TsType::Literal(literal),
                Token::Word(word) => {
                    let mut args = Vec::new();
                    if self.eat('<') {
                        args = self.list(Self::union);
                    }
                    named(word, args)
                }
                other => panic!("a type was expected, not {other:?}"),
            }
        }

        /// The fields of an object after its `{`, up to and with its `}`.
        fn fields(&mut self) -> Vec<(String, TsType)> {
            let mut fields = Vec::new();
            while !self.eat('}') {
                let name = self.word();
                self.expect(':');
                fields.push((name, self.union()));
                if !self.eat(',') {
                    self.expect('}');
                    break;
                }
            }
            fields
        }
    }

    /// A type named by a word, with its type arguments.
    fn named(word: String, mut args: Vec<TsType>) -> TsType {
        match (word.as_str(), args.len()) {
            ("null", 0) => TsType::Null,
            ("boolean", 0) => TsType::Boolean,
            ("number", 0) => TsType::Number,
            ("string", 0) => TsType::String,
            ("never", 0) => TsType::Never,
            ("Array", 1) => TsType::Array(Box::new(args.remove(0))),
            _ => TsType::Named(word, args),
        }
    }

    /// `ty` with every type parameter replaced by its argument.
    fn substitute(ty: &TsType, args: &BTreeMap<&str, &TsType>) -> TsType {
        let all = |types: &[TsType]| -> Vec<TsType> {
            types.iter().map(|ty| substitute(ty, args)).collect()
        };
        match ty {
            TsType::Named(name, inner) if inner.is_empty() && args.contains_key(name.as_str()) => {
                args[name.as_str()].clone()
            }
            TsType::Named(name, inner) => TsType::Named(name.clone(), all(inner)),
            TsType::Array(item) => TsType::Array(Box::new(substitute(item, args))),
            TsType::Union(alternatives) => TsType::Union(all(alternatives)),
            TsType::Object(fields) => TsType::Object(
                fields
                    .iter()
                    .map(|(name, ty)| (name.clone(), substitute(ty, args)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    /// The strings of a union of strings, or of a single string.
    fn strings(ty: &TsType) -> Vec<&str> {
        match ty {
            TsType::Literal(literal) => vec![literal.as_str()],
            TsType::Union(alternatives) => alternatives.iter().flat_map(strings).collect(),
            _ => Vec::new(),
        }
    }

    fn is_nullable(ty: &TsType) -> bool {
        match ty {
            TsType::Null => true,
            TsType::Union(alternatives) => alternatives.contains(&TsType::Null),
            _ => false,
        }
    }

    impl Contract {
        /// The declarations of the given generated files.
        fn of(files: &[&str]) -> Self {
            let mut declarations = BTreeMap::new();
            for text in files {
                let (name, declaration) = Parser::file(text);
                let first = declarations.insert(name.clone(), declaration).is_none();
                assert!(first, "two files declare {name}");
            }
            Self {
                declarations,
                met: Met::default(),
            }
        }

        /// The types, and the fields of objects, whose values may be any string.
        fn any_strings(&self) -> Vec<String> {
            let mut plain = Vec::new();
            for (name, declaration) in &self.declarations {
                if self.takes_any_string(&declaration.body) {
                    plain.push(name.clone());
                }
                let TsType::Object(fields) = &declaration.body else {
                    continue;
                };
                for (field, ty) in fields {
                    if self.takes_any_string(ty) {
                        plain.push(format!("{name}.{field}"));
                    }
                }
            }
            plain
        }

        /// Whether a value of `ty` may be any string: `ty` is `string`, or holds it in
        /// a union, an array, a type argument or a declaration that is no object, such
        /// as `type ShownText = string`. The fields of an object are not its values.
        fn takes_any_string(&self, ty: &TsType) -> bool {
            let any = |types: &[TsType]| types.iter().any(|ty| self.takes_any_string(ty));
            match ty {
                TsType::String => true,
                TsType::Array(item) => self.takes_any_string(item),
                TsType::Union(alternatives) => any(alternatives),
                TsType::Named(name, args) => {
                    any(args)
                        || self.declarations.get(name).is_some_and(|declaration| {
                            !matches!(declaration.body, TsType::Object(_))
                                && self.takes_any_string(&declaration.body)
                        })
                }
                _ => false,
            }
        }

        /// Checks each sample against the type it names, then lists the types, fields
        /// and strings that no sample has met.
        fn unmet_after(mut self, samples: Vec<(&str, Value)>) -> Vec<String> {
            for (name, value) in samples {
                self.check(&TsType::Named(name.to_owned(), Vec::new()), &value, name);
            }
            self.unmet()
        }

        /// Fails unless `value` is a value of `ty`; `owner` names the declaration
        /// that `ty` belongs to.
        fn check(&mut self, ty: &TsType, value: &Value, owner: &str) {
            let fits = match ty {
                TsType::Null => value.is_null(),
                TsType::Boolean => value.is_boolean(),
                TsType::Number => value.is_number(),
                TsType::String => value.is_string(),
                TsType::Never => false,
                TsType::Literal(literal) => {
                    let fits = value.as_str() == Some(literal.as_str());
                    if fits {
                        self.met.strings.insert((owner.to_owned(), literal.clone()));
                    }
                    fits
                }
                TsType::Array(item) => match value.as_array() {
                    Some(items) => {
                        for item_value in items {
                            self.check(item, item_value, owner);
                        }
                        true
                    }
                    None => false,
                },
                TsType::Union(alternatives) => {
                    self.check_union(alternatives, value, owner);
                    true
                }
                TsType::Object(fields) => self.check_object(fields, value, owner),
                TsType::Named(name, args) => {
                    self.check_named(name, args, value);
                    true
                }
            };
            assert!(fits, "a value in {owner} does not fit its type {ty:?}");
        }

        /// A union of strings, or one type that may be `null`.
        fn check_union(&mut self, alternatives: &[TsType], value: &Value, owner: &str) {
            let others: Vec<&TsType> = alternatives
                .iter()
                .filter(|alternative| **alternative != TsType::Null)
                .collect();
            if value.is_null() {
                assert!(others.len() < alternatives.len(), "a null in {owner}");
            } else if let [only] = others.as_slice() {
                self.check(only, value, owner);
            } else {
                let literal = others
                    .into_iter()
                    .find(|alternative| {
                        strings(alternative) == [value.as_str().unwrap_or_default()]
                    })
                    .unwrap_or_else(|| panic!("a value in {owner} is none of its strings"));
                self.check(literal, value, owner);
            }
        }

        /// Whether `value` is an object; fails unless it has exactly the declared
        /// fields, each of its type.
        fn check_object(
            &mut self,
            fields: &[(String, TsType)],
            value: &Value,
            owner: &str,
        ) -> bool {
            let Some(object) = value.as_object() else {
                return false;
            };
            let sent: BTreeSet<&str> = object.keys().map(String::as_str).collect();
            let declared: BTreeSet<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(sent, declared, "the fields of {owner}");
            for (name, ty) in fields {
                let field = &object[name];
                let key = (owner.to_owned(), name.clone(), field.is_null());
                self.met.fields.insert(key);
                self.check(ty, field, owner);
            }
            true
        }

        fn check_named(&mut self, name: &str, args: &[TsType], value: &Value) {
            let declaration = self
                .declarations
                .get(name)
                .unwrap_or_else(|| panic!("{name} is not a generated type"))
                .clone();
            assert_eq!(
                declaration.params.len(),
                args.len(),
                "the arguments of {name}"
            );
            let bound = declaration
                .params
                .iter()
                .map(String::as_str)
                .zip(args)
                .collect();
            self.met.types.insert(name.to_owned());
            self.check(&substitute(&declaration.body, &bound), value, name);
        }

        /// Whether `ty` has a value other than `null`.
        fn takes_a_value(&self, ty: &TsType) -> bool {
            match ty {
                TsType::Null | TsType::Never => false,
                TsType::Union(alternatives) => alternatives
                    .iter()
                    .any(|alternative| self.takes_a_value(alternative)),
                TsType::Named(name, _) => self
                    .declarations
                    .get(name)
                    .is_none_or(|declaration| self.takes_a_value(&declaration.body)),
                _ => true,
            }
        }

        /// The types, fields and strings that no sample has met.
        fn unmet(&self) -> Vec<String> {
            let mut unmet = Vec::new();
            for (name, declaration) in &self.declarations {
                let body = &declaration.body;
                if self.takes_a_value(body) && !self.met.types.contains(name) {
                    unmet.push(name.clone());
                }
                for literal in strings(body) {
                    if !self
                        .met
                        .strings
                        .contains(&(name.clone(), literal.to_owned()))
                    {
                        unmet.push(format!("{name} {literal}"));
                    }
                }
                let TsType::Object(fields) = body else {
                    continue;
                };
                for (field, ty) in fields {
                    let met = |null| {
                        self.met
                            .fields
                            .contains(&(name.clone(), field.clone(), null))
                    };
                    if self.takes_a_value(ty) && !met(false) {
                        unmet.push(format!("{name}.{field} with a value"));
                    }
                    if is_nullable(ty) && !met(true) {
                        unmet.push(format!("{name}.{field} with null"));
                    }
                }
            }
            unmet
        }
    }

    /// The JSON that the backend sends for `value`.
    fn sent(value: &impl Serialize) -> Value {
        serde_json::to_value(value).expect("serializes")
    }

    /// `value`, once the backend has read it as a `T`.
    fn read<T: DeserializeOwned>(value: Value) -> Value {
        serde_json::from_value::<T>(value.clone()).expect("the backend reads the request");
        value
    }

    fn text() -> ShownText {
        ShownText::new(String::new())
    }

    fn cursor() -> Cursor {
        serde_json::from_value(json!("")).expect("a string is a cursor")
    }

    /// A sample of every type that the frontend exchanges, by the name of its
    /// generated type.
    fn samples() -> Vec<(&'static str, Value)> {
        let mut samples = request_samples();
        samples.extend(project_samples());
        samples.extend(session_samples());
        samples.extend(status_samples());
        for kind in ERROR_KINDS {
            samples.push(("AppError", sent(&AppError::new(kind))));
        }
        let smoke = SmokeInfo {
            webkit_version: String::new(),
            identifier: String::new(),
            data_dir: String::new(),
        };
        samples.push(("SmokeInfo", sent(&smoke)));
        samples
    }

    fn request_samples() -> Vec<(&'static str, Value)> {
        vec![
            (
                "ProjectListRequest",
                read::<ProjectListRequest>(json!({"root_id": null})),
            ),
            (
                "ProjectListRequest",
                read::<ProjectListRequest>(json!({"root_id": NUMBER})),
            ),
            (
                "SessionListRequest",
                read::<SessionListRequest>(
                    json!({"project_id": null, "root_id": null, "cursor": null, "limit": LIMIT}),
                ),
            ),
            (
                "SessionListRequest",
                read::<SessionListRequest>(
                    json!({"project_id": NUMBER, "root_id": NUMBER, "cursor": "", "limit": LIMIT}),
                ),
            ),
            (
                "SessionRequest",
                read::<SessionRequest>(
                    json!({"id": "", "agent_id": null, "cursor": null, "limit": LIMIT}),
                ),
            ),
            (
                "SessionRequest",
                read::<SessionRequest>(
                    json!({"id": "", "agent_id": "", "cursor": "", "limit": LIMIT}),
                ),
            ),
        ]
    }

    fn project_samples() -> Vec<(&'static str, Value)> {
        let full = ProjectSummary {
            id: NUMBER,
            cwd: text(),
            display_name: text(),
            root: Some(RootRef {
                id: NUMBER,
                display_path: text(),
            }),
            session_count: LIMIT,
            last_ts: Some(NUMBER),
            source_gone_count: LIMIT,
        };
        let empty = ProjectSummary {
            root: None,
            last_ts: None,
            ..full.clone()
        };
        vec![
            ("ProjectSummary", sent(&full)),
            ("ProjectSummary", sent(&empty)),
        ]
    }

    fn session_samples() -> Vec<(&'static str, Value)> {
        let full = SessionHeader {
            id: String::new(),
            project_id: Some(NUMBER),
            title: Some(text()),
            cwd: Some(text()),
            first_ts: Some(NUMBER),
            last_ts: Some(NUMBER),
            source_gone: true,
        };
        let empty = SessionHeader {
            project_id: None,
            title: None,
            cwd: None,
            first_ts: None,
            last_ts: None,
            ..full.clone()
        };
        let summary = |header: &SessionHeader| SessionSummary {
            id: header.id.clone(),
            project_id: header.project_id,
            title: header.title.clone(),
            cwd: header.cwd.clone(),
            first_ts: header.first_ts,
            last_ts: header.last_ts,
            source_gone: header.source_gone,
        };
        let full_view = SessionView {
            header: full.clone(),
            page: Page {
                items: messages(),
                next_cursor: Some(cursor()),
            },
        };
        let empty_view = SessionView {
            header: empty.clone(),
            page: Page {
                items: Vec::new(),
                next_cursor: None,
            },
        };
        vec![
            ("SessionSummary", sent(&summary(&full))),
            ("SessionSummary", sent(&summary(&empty))),
            ("SessionView", sent(&full_view)),
            ("SessionView", sent(&empty_view)),
        ]
    }

    /// A message of each role, with a time and without, and with a block of each kind,
    /// with every optional field of a block set and not set.
    fn messages() -> Vec<MessageView> {
        let blocks: Vec<BlockView> = BLOCK_KINDS
            .into_iter()
            .zip(0..)
            .zip([true, false].into_iter().cycle())
            .map(|((kind, index), set)| BlockView {
                index,
                kind,
                text: set.then(text),
                truncated: set,
                tool_name: set.then(text),
                is_error: set.then_some(set),
            })
            .collect();
        ROLES
            .into_iter()
            .map(|role| MessageView {
                id: NUMBER,
                role,
                ts: (role == Role::User).then_some(NUMBER),
                is_sidechain: false,
                is_meta: false,
                is_compact_summary: false,
                blocks: blocks.clone(),
            })
            .collect()
    }

    fn status_samples() -> Vec<(&'static str, Value)> {
        let pass = PassProgress {
            files_done: 0,
            files_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            bad_lines: 0,
        };
        let mut samples: Vec<_> = PHASES
            .into_iter()
            .map(|phase| ("IndexProgress", sent(&IndexProgress::new(phase, &pass))))
            .collect();
        let status = IndexStatus {
            phase: IndexPhase::Ready,
            failure: None,
            files_done: 0,
            files_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            bad_lines: 0,
            roots: vec![RootRef {
                id: NUMBER,
                display_path: text(),
            }],
            watching: false,
            readonly: false,
            retention: None,
            db_bytes: 0,
        };
        samples.push(("IndexStatus", sent(&status)));
        let failed = IndexStatus {
            phase: IndexPhase::Failed,
            failure: Some(ErrorKind::IndexSetupFailed),
            ..status
        };
        samples.push(("IndexStatus", sent(&failed)));
        samples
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
