//! Objects of at most [`REREAD_LIMIT`] bytes read again once, inside no other object
//! that is read again, of every shape found to take the most work for its size: they
//! are read whole, alone and inside other objects and lists, whatever their work, and
//! side by side with a few others of their kind; a key after such an object is read
//! when the object took less than the budget of its input. And an object read again
//! that no other object read again holds is read to its end, whatever the budget.

use std::fmt::Write as _;

use super::super::read::Work;
use super::super::{REREAD_LIMIT, fields_within, flatten_within, input_budget};
use super::{MARKER, OTHER_TOOL};
use crate::index::schema::tool_use::read::reached::{self, Branch};
use crate::testutil::random::SplitMix64;

/// The work that the costliest of the shapes below takes, in hundredths of the budget of
/// its input: at least and at most. This is no bound that the reading keeps: it holds
/// the weights of the work where they were fitted, so that a change of a weight that
/// makes the costliest shape cheaper or costlier fails here, and the weights, the
/// budget and these numbers are then fitted again.
const COSTLIEST_PERCENT: usize = 121;
const MOST_PERCENT: usize = 123;

/// Bytes of the objects of most shapes, alone and inside other objects and lists or side
/// by side, and of the costliest shapes besides.
const SMALL: usize = 64 * 1024;
const MIDDLE: usize = 256 * 1024;
/// The costliest shapes, also at the most bytes that are read again.
const COSTLIEST: usize = 12;

/// Characters of the keys that the shapes number, in the order of their bytes.
const KEY_DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// Characters of a numbered key: enough for every key of an object of a mebibyte.
const KEY_LENGTH: usize = 3;
/// A string whose line takes more than the whole text by itself.
const LONG: usize = 5000;
/// Room left at the end of an object for the key that repeats and the white space.
const END_ROOM: usize = 64;
/// Objects side by side in an input, and objects and lists around an object.
const SIDE_BY_SIDE: usize = 4;
const AROUND: [usize; 3] = [1, 3, 6];

/// The order of the numbered keys of an object.
#[derive(Clone, Copy, Debug)]
enum Order {
    Falling,
    Rising,
    Mixed,
}

/// Where a key repeats so that the object is read again: at once, after a long key
/// and a key that it drops; after half of the keys, the smallest key so far; or after
/// all of them, the smallest key.
#[derive(Clone, Copy, Debug)]
enum Again {
    First,
    Middle,
    Last,
}

/// An object of numbered keys, each with the start `key` and the value `value`, of
/// `bytes` bytes alone and inside other objects and lists.
struct Shape {
    order: Order,
    again: Again,
    key: &'static str,
    value: String,
    bytes: usize,
}

impl Shape {
    fn new(key: &'static str, value: String) -> Self {
        Self {
            order: Order::Falling,
            again: Again::Last,
            key,
            value,
            bytes: SMALL,
        }
    }

    fn name(&self) -> String {
        format!(
            "{:?} {:?} {:?} {} at {}",
            self.order,
            self.again,
            self.key,
            &self.value[..self.value.len().min(40)],
            self.bytes
        )
    }

    /// The object of exactly `bytes` bytes, white space at its end.
    fn object(&self, bytes: usize) -> String {
        let key = |number: usize| format!("{}{}", self.key, numbered_key(number));
        let mut json = String::from("{");
        if matches!(self.again, Again::First) {
            write!(json, r#""!":"{}","~~~":"x","!":"y","#, "x".repeat(LONG)).expect("a string");
        }
        let item = format!(r#""{}":{},"#, key(0), self.value).len();
        let count = (bytes - json.len() - END_ROOM) / item;
        let numbers = self.numbers(count);
        for (index, number) in numbers.iter().enumerate() {
            if matches!(self.again, Again::Middle) && index == count / 2 {
                let smallest = numbers[..index].iter().min().expect("a key");
                write!(json, r#""{}":"y","#, key(*smallest)).expect("a string");
            }
            write!(json, r#""{}":{},"#, key(*number), self.value).expect("a string");
        }
        if matches!(self.again, Again::Last) {
            write!(json, r#""{}":"y""#, key(0)).expect("a string");
        } else {
            json.pop();
        }
        json.push_str(&" ".repeat(bytes - json.len() - 1));
        json.push('}');
        json
    }

    fn numbers(&self, count: usize) -> Vec<usize> {
        let mut numbers: Vec<usize> = (0..count).collect();
        match self.order {
            Order::Falling => numbers.reverse(),
            Order::Rising => {}
            Order::Mixed => {
                let mut rng = SplitMix64::new(count as u64);
                for index in (1..count).rev() {
                    numbers.swap(index, rng.below(index + 1));
                }
            }
        }
        numbers
    }
}

/// A key numbered `number`, of [`KEY_LENGTH`] characters, the keys in the order of
/// their numbers.
fn numbered_key(number: usize) -> String {
    let mut key = vec![0; KEY_LENGTH];
    let mut rest = number;
    for byte in key.iter_mut().rev() {
        *byte = KEY_DIGITS[rest % KEY_DIGITS.len()];
        rest /= KEY_DIGITS.len();
    }
    assert_eq!(rest, 0, "a key of {KEY_LENGTH} characters");
    String::from_utf8(key).expect("ASCII")
}

/// A list of `count` items `item`.
fn list(count: usize, item: &str) -> String {
    format!("[{}]", vec![item; count].join(","))
}

/// `value` inside `depth` lists.
fn in_lists(depth: usize, value: &str) -> String {
    format!("{}{value}{}", "[".repeat(depth), "]".repeat(depth))
}

/// `value` under the key `a` of `depth` objects.
fn in_objects(depth: usize, value: &str) -> String {
    format!("{}{value}{}", r#"{"a":"#.repeat(depth), "}".repeat(depth))
}

/// An object of `count` keys of two characters, falling, each with `value`.
fn keys(count: usize, value: &str) -> String {
    let pairs: Vec<String> = (0..count)
        .rev()
        .map(|number| format!(r#""{}":{value}"#, &numbered_key(number)[1..]))
        .collect();
    format!("{{{}}}", pairs.join(","))
}

/// The values of the shapes: strings, lists of strings, lists in lists, small objects,
/// objects in objects, lists of objects, empty values and lists of them, values too
/// deep to be walked into, and a long string.
fn values() -> Vec<String> {
    let strings = list(100, r#""v""#);
    let mut values: Vec<String> = [
        r#""v""#,
        r#""""#,
        r#""\n""#,
        r#"{"a":"v"}"#,
        r#"{"":"v"}"#,
        r#"{"\n":"v"}"#,
        r#"{"a":0,"b":"v"}"#,
        r#"{"a":{"a":"v"}}"#,
        "{}",
        "0",
    ]
    .map(str::to_owned)
    .to_vec();
    values.extend([1, 8, 100, 600].map(|count| list(count, r#""v""#)));
    values.extend([
        in_lists(2, &strings),
        in_lists(6, &strings),
        in_lists(6, &list(600, r#""v""#)),
        in_lists(1, &list(60, &list(10, r#""v""#))),
        keys(30, r#""v""#),
        keys(300, r#""v""#),
        in_objects(5, &keys(300, r#""v""#)),
        in_objects(5, &strings),
        in_lists(5, &keys(30, r#""v""#)),
        list(100, r#"{"a":"v"}"#),
        list(100, r#"{"":"v"}"#),
        list(100, "{}"),
        list(100, "[]"),
        list(100, r#""""#),
        list(100, "0"),
        in_lists(9, r#""v""#),
        format!(r#""{}""#, "s".repeat(LONG)),
    ]);
    values
}

/// The shapes: each value under plain keys and keys written with an escape; then the
/// shapes that took the most work for their size in other orders and with the key
/// that repeats elsewhere; then long keys, which hold fewer values; then lists of a
/// string and many empty objects, whose lines drop no key below some hundreds of KiB,
/// so that they are read again only from there on.
fn shapes() -> Vec<Shape> {
    let mut shapes = Vec::new();
    for value in values() {
        // A value that gives no line drops no key, so a key that repeats after it
        // reads the object again only after a long key.
        let lines = flatten_within(OTHER_TOOL, &format!(r#"{{"a":{value}}}"#), usize::MAX);
        let again = if lines.text.expose().is_empty() {
            Again::First
        } else {
            Again::Last
        };
        for key in ["", "\\n"] {
            shapes.push(Shape {
                again,
                ..Shape::new(key, value.clone())
            });
        }
    }
    for (key, value) in [
        ("", r#""v""#.to_owned()),
        ("\\n", r#""v""#.to_owned()),
        ("", list(8, r#""v""#)),
        ("", r#"{"":"v"}"#.to_owned()),
        ("\\n", list(100, r#""v""#)),
    ] {
        for order in [Order::Rising, Order::Mixed] {
            for again in [Again::First, Again::Middle, Again::Last] {
                shapes.push(Shape {
                    order,
                    again,
                    ..Shape::new(key, value.clone())
                });
            }
        }
        for again in [Again::First, Again::Middle] {
            shapes.push(Shape {
                again,
                ..Shape::new(key, value.clone())
            });
        }
    }
    for (key, count) in [
        ("\\nkkkkk", 300),
        (
            "\\nkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk",
            65,
        ),
        (
            "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk",
            65,
        ),
    ] {
        shapes.push(Shape::new(key, list(count, r#""v""#)));
    }
    let empty_objects = format!(r#"["v",{}]"#, vec!["{}"; 99].join(","));
    for key in ["", "\\n"] {
        shapes.push(Shape {
            bytes: MIDDLE,
            ..Shape::new(key, empty_objects.clone())
        });
    }
    shapes
}

/// The share of its budget, in hundredths, that reading `input` takes, after checking
/// that the reading reads it whole and, unless what is read again lies too deep to be
/// walked into, reads an object again.
fn read_whole(input: &str, case: &str) -> usize {
    let work = Work::new(input_budget(input.len()));
    reached::take();
    fields_within(OTHER_TOOL, input, &work);
    let reached = reached::take();
    assert!(
        reached[Branch::ReadAgain as usize] >= 1 || reached[Branch::LeftOut as usize] >= 1,
        "{case}"
    );
    assert!(!work.stopped(), "{case}");
    work.spent() * 100 / input_budget(input.len())
}

/// The shapes that take the most work for their size, the costliest first, each with
/// its share of the budget.
fn costliest() -> Vec<(usize, Shape)> {
    let mut shares: Vec<(usize, Shape)> = shapes()
        .into_iter()
        .map(|shape| (read_whole(&shape.object(shape.bytes), &shape.name()), shape))
        .collect();
    shares.sort_by_key(|(percent, _)| usize::MAX - percent);
    shares.truncate(COSTLIEST);
    shares
}

#[test]
fn objects_read_again_once_are_read_whole() {
    let most = shapes()
        .iter()
        .map(|shape| read_whole(&shape.object(shape.bytes), &shape.name()))
        .max()
        .expect("a shape");
    assert!(
        (COSTLIEST_PERCENT..=MOST_PERCENT).contains(&most),
        "{most} of a hundred"
    );
}

#[test]
fn the_costliest_objects_read_again_once_are_read_whole_up_to_the_limit() {
    for (_, shape) in costliest() {
        for bytes in [MIDDLE, REREAD_LIMIT - 1] {
            let input = shape.object(bytes);
            assert_eq!(input.len(), bytes);
            read_whole(&input, &format!("{} at {bytes}", shape.name()));
        }
    }
}

#[test]
fn objects_read_again_once_are_read_whole_inside_others_and_side_by_side() {
    let mut stopped_after = 0;
    for (_, shape) in costliest() {
        let object = shape.object(shape.bytes);
        let name = shape.name();
        for depth in AROUND {
            let around = r#"{"w":"#.repeat(depth);
            read_whole(
                &format!("{around}{object}{}", "}".repeat(depth)),
                &format!("{name} in {depth} objects"),
            );
            read_whole(
                &format!(r#"{{"w":{}}}"#, in_lists(depth, &object)),
                &format!("{name} in {depth} lists"),
            );
        }
        let side_by_side: Vec<String> = (0..SIDE_BY_SIDE)
            .map(|number| format!(r#""k{number}":{object}"#))
            .collect();
        read_whole(&format!("{{{}}}", side_by_side.join(",")), &name);
        read_whole(
            &format!(r#"{{"w":{}}}"#, list(SIDE_BY_SIDE, &object)),
            &name,
        );
        // A key after the object is read, or is where the reading stops: never a key
        // of the object.
        let after = format!(r#"{{"w":{object},"z":"after"}}"#);
        let work = Work::new(input_budget(after.len()));
        fields_within(OTHER_TOOL, &after, &work);
        if let Some(stop) = work.stop_in(&after) {
            assert_eq!(Some(stop), after.rfind(r#""z""#), "{name}");
            stopped_after += 1;
        }
    }
    assert!(stopped_after > 0);
}

/// Whether reading `input` with a budget of `budget` units stops.
fn stops(input: &str, budget: usize) -> bool {
    let work = Work::new(budget);
    fields_within(OTHER_TOOL, input, &work);
    work.stopped()
}

#[test]
fn an_object_read_again_that_no_other_holds_is_read_to_its_end() {
    let shape = Shape {
        again: Again::First,
        ..Shape::new("", list(8, r#""v""#))
    };
    let object = shape.object(SMALL);
    let whole = Work::new(usize::MAX);
    let fields = fields_within(OTHER_TOOL, &object, &whole);
    // The least budget that reads the object whole; a larger one does too.
    let (mut low, mut high) = (0, whole.spent());
    while low < high {
        let middle = usize::midpoint(low, high);
        if stops(&object, middle) {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    // The reading again starts within the budget and goes on past it.
    assert!(low * 2 < whole.spent(), "{low} of {}", whole.spent());
    let work = Work::new(low);
    assert_eq!(fields_within(OTHER_TOOL, &object, &work), fields);
    assert!(!work.stopped());
    // A key after the object is not read: the reading stops there.
    let after = format!(r#"{{"m":{object},"z":"after"}}"#);
    let around = Work::new(usize::MAX);
    fields_within(OTHER_TOOL, &after, &around);
    let budget = low + around.spent() - whole.spent();
    let work = Work::new(budget);
    fields_within(OTHER_TOOL, &after, &work);
    assert_eq!(work.stop_in(&after), after.rfind(r#""z""#));
    let cut = flatten_within(OTHER_TOOL, &after, budget);
    assert!(cut.truncated);
    assert!(cut.text.expose().ends_with(MARKER));
}
