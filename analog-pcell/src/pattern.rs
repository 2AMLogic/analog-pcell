//! Unit-cell patterns for ratioed devices: interdigitated and common-centroid.
//!
//! A pattern is a rectangular array of identical unit cells. Each cell holds
//! one unit of one device, a dummy, or nothing. Positions are counted in unit
//! pitches from the centre of the array, x to the right and y up, and every
//! coordinate is doubled so that the centre of an array with an even side is
//! an integer: cell `(row, col)`, counted from the bottom left, is at
//! `(2 * col - (columns - 1), 2 * row - (rows - 1))`. Dummies count in
//! nothing.
//!
//! What a device sees of a field over the array is the mean of the field over
//! its units. For a linear field that is the field at the device's centroid,
//! so two devices see the same under every linear process gradient exactly
//! when their centroids coincide: the common-centroid rule. For a quadratic
//! field `a * x^2 + b * xy + c * y^2` it is fixed by the means of `x^2`,
//! `xy` and `y^2` over the units, the device's second moments. A device's
//! dispersion is its second moment about its own centroid. These are the
//! classical measures of matched layout (A. Hastings, "The Art of Analog
//! Layout", 2nd ed., Prentice Hall, 2006). Every one is a rational number
//! evaluated exactly, so that "exactly zero" is a statement about integers.
//!
//! A pattern is preferred by the largest squared centroid offset between two
//! of its devices, then by the largest squared quadratic residual between
//! two, then by the largest dispersion of one device. An array is searched
//! exhaustively in `exact` when the ways to place its units, times its
//! cells, are at most [`MAX_EXACT_STEPS`], which bounds the search's work;
//! `exact` returns the best pattern under that order, the one whose matrix
//! reads first among equals. Any other array is built in `constructive` from
//! pairs of cells symmetric about the centre, which it visits from the centre
//! outward; a device made of whole pairs has its centroid exactly at the
//! centre. The same request gives the same bytes on every platform.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use serde::Serialize;

use crate::error::{Document, InputError};
use crate::model::parse;
use crate::shape::{json_object, string_enum};
use crate::validate::In;

mod constructive;
mod exact;

/// Schema identifier of the pattern request document.
pub const PATTERN_REQUEST_SCHEMA: &str = "analog-pcell.pattern_request/1";
/// Schema identifier of the report.
pub const PATTERN_SCHEMA: &str = "analog-pcell.pattern/1";
/// Mark of each device, in document order.
const MARKS: [u8; 62] = *b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
/// Most devices a request names, one for every mark.
pub const MAX_DEVICES: usize = MARKS.len();
/// Most units a request places, dummies excluded.
pub const MAX_UNITS: usize = 4096;
/// Most cells one array holds, dummies excluded.
pub const MAX_CELLS: usize = 2 * MAX_UNITS;
/// Most ways to place the units of one array, each multiplied by the array's
/// cells, for the search to be exhaustive: a bound on its work.
pub const MAX_EXACT_STEPS: u128 = 20_000_000;
/// Most device pairs a report lists, every pair of [`MAX_DEVICES`].
pub const MAX_PAIRS: usize = MAX_DEVICES * (MAX_DEVICES - 1) / 2;
/// Mark of a dummy cell.
pub const DUMMY: char = '#';
/// Mark of an empty cell.
pub const EMPTY: char = '.';

string_enum! {
    /// Which cells without a unit are dummies. A dummy counts in nothing.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum Dummies {
        /// None: a cell without a unit is empty.
        #[default]
        None => "none",
        /// Every cell without a unit.
        Fill => "fill",
        /// As `fill`, and a column of dummies at each end of every row.
        Ends => "ends",
        /// As `fill`, and a ring of dummies one cell wide around the array.
        Ring => "ring",
    }
}

json_object! {
    /// A ratioed device and how many units it has.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Device {
        /// Unique among the devices.
        pub id: String,
        /// Unit cells the device fills, from 1 to [`MAX_UNITS`].
        pub units: usize,
    }
}

json_object! {
    /// The row counts tried.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Rows {
        /// Fewest rows, at least 1.
        pub min: usize,
        /// Most rows, at least `min` and at most [`MAX_UNITS`].
        pub max: usize,
    }
}

json_object! {
    /// What the generator is given.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct PatternRequest {
        /// [`PATTERN_REQUEST_SCHEMA`].
        pub schema: String,
        /// The devices, from one to [`MAX_DEVICES`], with at most
        /// [`MAX_UNITS`] units in all.
        pub devices: Vec<Device>,
        /// The row counts tried.
        pub rows: Rows,
        /// The dummy rule.
        #[serde(default)]
        pub dummies: Dummies,
    }
}

impl PatternRequest {
    /// Parses a pattern request. Its ranges are checked by
    /// [`pattern`](crate::pattern()).
    pub fn from_json(text: &str) -> Result<Self, InputError> {
        parse(Document::PatternRequest, text)
    }
}

/// Which search made a pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// Every way to place the units was tried.
    Exact,
    /// Pairs of cells about the centre were filled from the centre outward.
    Constructive,
}

/// Which search makes the pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    /// [`Method::Exact`] when the ways to place the units, times the cells,
    /// are at most [`MAX_EXACT_STEPS`], otherwise [`Method::Constructive`].
    Auto,
    /// [`Method::Exact`], whatever the number of ways.
    Exact,
    /// [`Method::Constructive`], whatever the number of ways.
    Constructive,
}

/// What a generator run is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Which search makes the pattern.
    pub search: Search,
}

/// A pattern as drawn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Pattern {
    /// Rows, dummies included.
    pub rows: usize,
    /// Columns, dummies included.
    pub columns: usize,
    /// One string per row, the top row first: a device's mark, [`DUMMY`] or
    /// [`EMPTY`] in every cell.
    pub matrix: Vec<String>,
}

/// A rational number in lowest terms, with a positive denominator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Fraction {
    /// Numerator.
    pub numerator: i128,
    /// Denominator.
    pub denominator: i128,
}

impl PartialOrd for Fraction {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Fraction {
    fn cmp(&self, other: &Self) -> Ordering {
        compare(
            (self.numerator, self.denominator),
            (other.numerator, other.denominator),
        )
    }
}

/// Orders two fractions `(numerator, denominator)` with positive
/// denominators, without forming their cross products, which can exceed
/// `i128` at the array limits. The integer parts are compared, then the
/// reciprocals of what is left, as in Euclid's algorithm.
fn compare((mut a, mut b): (i128, i128), (mut c, mut d): (i128, i128)) -> Ordering {
    loop {
        let whole = a.div_euclid(b).cmp(&c.div_euclid(d));
        if whole != Ordering::Equal {
            return whole;
        }
        let (r, s) = (a.rem_euclid(b), c.rem_euclid(d));
        if r == 0 || s == 0 {
            return r.cmp(&s);
        }
        // r / b < s / d exactly when d / s < b / r.
        (a, b, c, d) = (d, s, b, r);
    }
}

/// A difference of position, in pitches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Offset {
    /// x.
    pub x: Fraction,
    /// y.
    pub y: Fraction,
}

/// Means of the quadratic terms, in square pitches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Moments {
    /// Mean of `x^2`.
    pub xx: Fraction,
    /// Mean of `xy`.
    pub xy: Fraction,
    /// Mean of `y^2`.
    pub yy: Fraction,
}

/// What one device sees of the pattern.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeviceReport {
    /// The device.
    pub id: String,
    /// Its mark in the matrix.
    pub mark: char,
    /// Its units.
    pub units: usize,
    /// Its centroid less the array centre: its residual under unit linear
    /// gradients along x and y.
    pub centroid: Offset,
    /// Mean squared distance of its units from its centroid.
    pub dispersion: Fraction,
    /// Its residual under unit quadratic gradients.
    pub quadratic: Moments,
}

/// What two devices see differently.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairMismatch {
    /// The device earlier in the request.
    pub a: String,
    /// The other.
    pub b: String,
    /// Centroid of `a` less centroid of `b`.
    pub offset: Offset,
    /// Squared length of `offset`, in square pitches.
    pub squared: Fraction,
    /// Quadratic residual of `a` less that of `b`.
    pub quadratic: Moments,
    /// Sum of the squares of `quadratic`, in pitches to the fourth.
    pub quadratic_squared: Fraction,
}

/// Every measurement of one pattern.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Measurements {
    /// Largest `squared` offset between two devices, in square pitches; 0
    /// with one device.
    pub offset: Fraction,
    /// Largest `quadratic_squared` between two devices, in pitches to the
    /// fourth; 0 with one device.
    pub quadratic: Fraction,
    /// Largest dispersion of a device.
    pub dispersion: Fraction,
    /// The devices, in request order.
    pub devices: Vec<DeviceReport>,
    /// Every pair, `a` before `b` in request order; at most [`MAX_PAIRS`].
    pub pairs: Vec<PairMismatch>,
}

/// The generator's report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    /// [`PATTERN_SCHEMA`].
    pub schema: &'static str,
    /// Which search made the pattern.
    pub method: Method,
    /// The limit that chose it, [`MAX_EXACT_STEPS`].
    pub max_exact_steps: u128,
    /// The pattern.
    pub pattern: Pattern,
    /// Its measurements.
    #[serde(flatten)]
    pub measurements: Measurements,
}

/// A rational held exactly, not necessarily in lowest terms and with a
/// positive denominator.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ratio {
    num: i128,
    den: i128,
}

impl Ratio {
    pub(crate) fn new(num: i128, den: i128) -> Self {
        Ratio { num, den }
    }

    fn zero() -> Self {
        Ratio { num: 0, den: 1 }
    }

    fn reduced(self) -> Fraction {
        let (mut a, mut b) = (self.num.unsigned_abs(), self.den.unsigned_abs());
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let gcd = a as i128;
        Fraction {
            numerator: self.num / gcd,
            denominator: self.den / gcd,
        }
    }
}

impl PartialEq for Ratio {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Ratio {}

impl PartialOrd for Ratio {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ratio {
    fn cmp(&self, other: &Self) -> Ordering {
        compare((self.num, self.den), (other.num, other.den))
    }
}

/// What makes one pattern better than another, compared field by field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Key {
    offset: Ratio,
    quadratic: Ratio,
    dispersion: Ratio,
}

/// A device's units in doubled coordinates about the centre.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sums {
    x: i64,
    y: i64,
    xx: i64,
    xy: i64,
    yy: i64,
}

impl Sums {
    /// The sums with a unit at `(x, y)` added.
    pub(crate) fn added(self, x: i64, y: i64) -> Self {
        Sums {
            x: self.x + x,
            y: self.y + y,
            xx: self.xx + x * x,
            xy: self.xy + x * y,
            yy: self.yy + y * y,
        }
    }

    /// The sums with a unit at `(x, y)` taken away.
    pub(crate) fn removed(self, x: i64, y: i64) -> Self {
        Sums {
            x: self.x - x,
            y: self.y - y,
            xx: self.xx - x * x,
            xy: self.xy - x * y,
            yy: self.yy - y * y,
        }
    }
}

/// The differences of two devices' sums: positions over `linear`, products
/// over `quadratic`.
struct Delta {
    dx: i128,
    dy: i128,
    dxx: i128,
    dxy: i128,
    dyy: i128,
    linear: i128,
    quadratic: i128,
}

impl Delta {
    fn offset(&self) -> Ratio {
        Ratio::new(
            self.dx * self.dx + self.dy * self.dy,
            self.linear * self.linear,
        )
    }

    fn quadratic(&self) -> Ratio {
        Ratio::new(
            self.dxx * self.dxx + self.dxy * self.dxy + self.dyy * self.dyy,
            self.quadratic * self.quadratic,
        )
    }
}

fn delta(sums: &[Sums], counts: &[usize], d: usize, e: usize) -> Delta {
    let (nd, ne) = (counts[d] as i128, counts[e] as i128);
    let (s, t) = (sums[d], sums[e]);
    let linear = 2 * nd * ne;
    let less = |a: i64, b: i64| a as i128 * ne - b as i128 * nd;
    Delta {
        dx: less(s.x, t.x),
        dy: less(s.y, t.y),
        dxx: less(s.xx, t.xx),
        dxy: less(s.xy, t.xy),
        dyy: less(s.yy, t.yy),
        linear,
        quadratic: 2 * linear,
    }
}

/// A device's dispersion: its second moment about its own centroid.
fn dispersion(sums: Sums, n: usize) -> Ratio {
    let (x, y) = (sums.x as i128, sums.y as i128);
    let n = n as i128;
    Ratio::new((sums.xx + sums.yy) as i128 * n - x * x - y * y, 4 * n * n)
}

/// A key no pattern of these devices can beat. Offsets and quadratic
/// residuals are not negative. The dispersion of `n` units is the sum of the
/// squared distances of its `n * (n - 1) / 2` pairs of units over `n^2`, and
/// two units are at least one pitch apart, so it is at least
/// `(n - 1) / 2n`.
fn lower_bound(counts: &[usize]) -> Key {
    let n = counts.iter().copied().max().unwrap_or(1) as i128;
    Key {
        offset: Ratio::zero(),
        quadratic: Ratio::zero(),
        dispersion: Ratio::new(n - 1, 2 * n),
    }
}

/// The key of a pattern from its devices' sums.
pub(crate) fn key(sums: &[Sums], counts: &[usize]) -> Key {
    let mut key = Key {
        offset: Ratio::zero(),
        quadratic: Ratio::zero(),
        dispersion: Ratio::zero(),
    };
    for d in 0..counts.len() {
        key.dispersion = key.dispersion.max(dispersion(sums[d], counts[d]));
        for e in d + 1..counts.len() {
            let delta = delta(sums, counts, d, e);
            key.offset = key.offset.max(delta.offset());
            key.quadratic = key.quadratic.max(delta.quadratic());
        }
    }
    key
}

fn measurements(sums: &[Sums], counts: &[usize], devices: &[Device]) -> Measurements {
    let over = |value: i64, scale: i128| Ratio::new(value as i128, scale).reduced();
    let mut out = Measurements {
        offset: Ratio::zero().reduced(),
        quadratic: Ratio::zero().reduced(),
        dispersion: Ratio::zero().reduced(),
        devices: Vec::with_capacity(devices.len()),
        pairs: Vec::new(),
    };
    for (d, device) in devices.iter().enumerate() {
        let (n, s) = (counts[d] as i128, sums[d]);
        let spread = dispersion(s, counts[d]).reduced();
        out.dispersion = out.dispersion.max(spread);
        out.devices.push(DeviceReport {
            id: device.id.clone(),
            mark: MARKS[d] as char,
            units: counts[d],
            centroid: Offset {
                x: over(s.x, 2 * n),
                y: over(s.y, 2 * n),
            },
            dispersion: spread,
            quadratic: Moments {
                xx: over(s.xx, 4 * n),
                xy: over(s.xy, 4 * n),
                yy: over(s.yy, 4 * n),
            },
        });
    }
    for d in 0..devices.len() {
        for e in d + 1..devices.len() {
            let delta = delta(sums, counts, d, e);
            let (squared, quadratic) = (delta.offset(), delta.quadratic());
            out.offset = out.offset.max(squared.reduced());
            out.quadratic = out.quadratic.max(quadratic.reduced());
            out.pairs.push(PairMismatch {
                a: devices[d].id.clone(),
                b: devices[e].id.clone(),
                offset: Offset {
                    x: Ratio::new(delta.dx, delta.linear).reduced(),
                    y: Ratio::new(delta.dy, delta.linear).reduced(),
                },
                squared: squared.reduced(),
                quadratic: Moments {
                    xx: Ratio::new(delta.dxx, delta.quadratic).reduced(),
                    xy: Ratio::new(delta.dxy, delta.quadratic).reduced(),
                    yy: Ratio::new(delta.dyy, delta.quadratic).reduced(),
                },
                quadratic_squared: quadratic.reduced(),
            });
        }
    }
    out
}

/// The cell at `index` of an array read from the top left, in doubled
/// coordinates about its centre.
pub(crate) fn doubled(rows: usize, columns: usize, index: usize) -> (i64, i64) {
    let (from_top, col) = (index / columns, index % columns);
    (
        2 * col as i64 - (columns as i64 - 1),
        (rows as i64 - 1) - 2 * from_top as i64,
    )
}

/// The index, from the top left, of the cell at `(row, col)` from the bottom left.
pub(crate) fn index(rows: usize, columns: usize, row: usize, col: usize) -> usize {
    (rows - 1 - row) * columns + col
}

/// Each device's sums over its units.
fn sums(rows: usize, columns: usize, symbols: &[u8], devices: usize) -> Vec<Sums> {
    let mut sums = vec![Sums::default(); devices];
    for (i, &s) in symbols.iter().enumerate() {
        if let Some(sum) = sums.get_mut(s as usize) {
            let (x, y) = doubled(rows, columns, i);
            *sum = sum.added(x, y);
        }
    }
    sums
}

/// The number of ways the things in `counts` fill as many cells in all,
/// each way once, saturating at `u128::MAX`.
fn assignments(counts: &[usize]) -> u128 {
    let total: usize = counts.iter().sum();
    let mut left = total;
    let mut ways: u128 = 1;
    for &count in counts {
        ways = ways.saturating_mul(choose(left, count));
        left -= count;
    }
    ways
}

/// The binomial coefficient, saturating at `u128::MAX`.
fn choose(n: usize, k: usize) -> u128 {
    let k = k.min(n - k);
    let mut value: u128 = 1;
    for i in 1..=k {
        let Some(product) = value.checked_mul((n - k + i) as u128) else {
            return u128::MAX;
        };
        value = product / i as u128;
    }
    value
}

/// The ways to place the units, each multiplied by the cells they fill: an
/// upper bound on the exhaustive search's work, saturating at `u128::MAX`.
fn steps(counts: &[usize]) -> u128 {
    let cells = counts.iter().sum::<usize>() as u128;
    assignments(counts).saturating_mul(cells)
}

/// The mark of a cell: a device's, or the rule's for a cell without a unit.
fn mark(symbol: u8, devices: usize, leftover: char) -> char {
    if (symbol as usize) < devices {
        MARKS[symbol as usize] as char
    } else {
        leftover
    }
}

fn border(dummies: Dummies) -> (usize, usize) {
    match dummies {
        Dummies::None | Dummies::Fill => (0, 0),
        Dummies::Ends => (1, 0),
        Dummies::Ring => (1, 1),
    }
}

fn leftover(dummies: Dummies) -> char {
    if dummies == Dummies::None {
        EMPTY
    } else {
        DUMMY
    }
}

/// The array as drawn, with the cells the dummy rule adds.
fn drawn(rows: usize, columns: usize, symbols: &[u8], devices: usize, dummies: Dummies) -> Pattern {
    let (side, ring) = border(dummies);
    let width = columns + 2 * side;
    let edge = DUMMY.to_string().repeat(width);
    let mut matrix = vec![edge; ring];
    for row in symbols.chunks(columns) {
        let mut line = String::with_capacity(width);
        line.extend(std::iter::repeat_n(DUMMY, side));
        line.extend(row.iter().map(|&s| mark(s, devices, leftover(dummies))));
        line.extend(std::iter::repeat_n(DUMMY, side));
        matrix.push(line);
    }
    matrix.extend(vec![DUMMY.to_string().repeat(width); ring]);
    Pattern {
        rows: rows + 2 * ring,
        columns: width,
        matrix,
    }
}

/// Validates the request and returns each device's units.
fn counts(request: &PatternRequest) -> Result<Vec<usize>, InputError> {
    let doc = In::new(Document::PatternRequest);
    if request.schema != PATTERN_REQUEST_SCHEMA {
        return doc.fail("schema", format!("expected \"{PATTERN_REQUEST_SCHEMA}\""));
    }
    if request.devices.is_empty() || request.devices.len() > MAX_DEVICES {
        return doc.fail(
            "devices",
            format!("needs at least one and at most {MAX_DEVICES} devices"),
        );
    }
    let mut ids = BTreeSet::new();
    let mut total: usize = 0;
    for (i, device) in request.devices.iter().enumerate() {
        doc.unique(&mut ids, &device.id, || format!("devices[{i}].id"))?;
        doc.range(device.units as i64, 1, MAX_UNITS as i64, || {
            format!("devices[{i}].units")
        })?;
        total += device.units;
    }
    if total > MAX_UNITS {
        return doc.fail("devices", format!("at most {MAX_UNITS} units in all"));
    }
    doc.range(request.rows.min as i64, 1, MAX_UNITS as i64, || {
        "rows.min".into()
    })?;
    doc.range(
        request.rows.max as i64,
        request.rows.min as i64,
        MAX_UNITS as i64,
        || "rows.max".into(),
    )?;
    Ok(request.devices.iter().map(|d| d.units).collect())
}

/// Reads a drawn pattern against the request: its rows and columns without
/// the dummy border, and its cells from the top left, each a device index or
/// the number of devices for a cell without a unit.
fn read(
    request: &PatternRequest,
    pattern: &Pattern,
) -> Result<(usize, usize, Vec<u8>), InputError> {
    let doc = In::new(Document::Pattern);
    let (side, ring) = border(request.dummies);
    let (devices, empty) = (request.devices.len(), leftover(request.dummies));
    let limit = (MAX_UNITS + 2) as i64;
    doc.range(pattern.rows as i64, 1, limit, || "rows".into())?;
    doc.range(pattern.columns as i64, 1, limit, || "columns".into())?;
    if pattern.matrix.len() != pattern.rows {
        return doc.fail(
            "matrix",
            format!(
                "needs {} rows, found {}",
                pattern.rows,
                pattern.matrix.len()
            ),
        );
    }
    let inside = |size: usize, taken: usize| size.checked_sub(2 * taken).filter(|&n| n >= 1);
    let (Some(rows), Some(columns)) = (inside(pattern.rows, ring), inside(pattern.columns, side))
    else {
        return doc.fail("matrix", "the dummy rule leaves no cell for a unit");
    };
    if rows > MAX_UNITS || columns > MAX_UNITS || rows * columns > MAX_CELLS {
        return doc.fail(
            "matrix",
            format!(
                "the array inside the dummies needs at most {MAX_UNITS} rows and columns and {MAX_CELLS} cells"
            ),
        );
    }
    let mut symbols = Vec::with_capacity(rows * columns);
    for (r, line) in pattern.matrix.iter().enumerate() {
        let top = r == 0 || r + 1 == pattern.rows;
        let mut width = 0;
        for (c, ch) in line.chars().enumerate() {
            let edge = c == 0 || c + 1 == pattern.columns;
            if (ring == 1 && top) || (side == 1 && edge) {
                if ch != DUMMY {
                    return doc.fail(
                        format!("matrix[{r}][{c}]"),
                        format!("the dummy rule needs \"{DUMMY}\""),
                    );
                }
            } else if ch == empty {
                symbols.push(devices as u8);
            } else if let Some(d) = MARKS.iter().position(|&m| m as char == ch) {
                if d >= devices {
                    return doc.fail(
                        format!("matrix[{r}][{c}]"),
                        format!("no device has the mark \"{ch}\""),
                    );
                }
                symbols.push(d as u8);
            } else {
                return doc.fail(
                    format!("matrix[{r}][{c}]"),
                    format!("unknown mark \"{ch}\": expected a device, \"{empty}\" or \"{DUMMY}\""),
                );
            }
            width += 1;
        }
        if width != pattern.columns {
            return doc.fail(
                format!("matrix[{r}]"),
                format!("needs {} marks, found {width}", pattern.columns),
            );
        }
    }
    let mut found = vec![0usize; devices];
    for &s in &symbols {
        if let Some(n) = found.get_mut(s as usize) {
            *n += 1;
        }
    }
    for (d, device) in request.devices.iter().enumerate() {
        if found[d] != device.units {
            return doc.fail(
                "matrix",
                format!(
                    "device \"{}\" has {} units, expected {}",
                    device.id, found[d], device.units
                ),
            );
        }
    }
    Ok((rows, columns, symbols))
}

/// Every measurement of a pattern drawn for the request.
///
/// The pattern's rows and columns are its own. The border the dummy rule
/// adds must be dummies, every other cell without a unit must be [`EMPTY`]
/// under `none` and [`DUMMY`] otherwise, and every device must have exactly
/// its units. The sums the generator ranks by are reported, so a hand-drawn
/// pattern can be judged beside a generated one.
pub fn measure(request: &PatternRequest, pattern: &Pattern) -> Result<Measurements, InputError> {
    let counts = counts(request)?;
    let (rows, columns, symbols) = read(request, pattern)?;
    Ok(measurements(
        &sums(rows, columns, &symbols, counts.len()),
        &counts,
        &request.devices,
    ))
}

/// One array's pattern and what ranks it.
struct Candidate {
    key: Key,
    cells: usize,
    rows: usize,
    columns: usize,
    symbols: Vec<u8>,
    method: Method,
}

impl Candidate {
    fn rank(&self) -> (Key, usize, usize, usize) {
        (self.key, self.cells, self.rows, self.columns)
    }
}

/// Makes the best pattern it can for the request.
///
/// Every row count from `rows.min` to `rows.max` is tried. A row count gives
/// the fewest columns that hold every unit; the cells left over, and the
/// border the dummy rule adds, hold no unit. Each array is filled by the
/// search [`Options::search`] picks, and the results are ranked by
/// [`Measurements`]: the least offset, then the least quadratic residual,
/// then the least dispersion, then the fewest cells, rows and columns. A
/// ratio that cannot reach a zero offset is reported with the smallest
/// offset found, never as an error.
pub fn pattern(request: &PatternRequest, options: &Options) -> Result<Report, InputError> {
    let devices = counts(request)?;
    let total: usize = devices.iter().sum();
    let mut counts = devices.clone();
    counts.push(0);
    let mut best: Option<Candidate> = None;
    let bound = lower_bound(&devices);
    for rows in request.rows.min..=request.rows.max {
        let columns = total.div_ceil(rows);
        // A later array replaces the best only by ranking strictly before it.
        let floor = (bound, rows * columns, rows, columns);
        if best.as_ref().is_some_and(|b| floor >= b.rank()) {
            continue;
        }
        counts[devices.len()] = rows * columns - total;
        let method = match options.search {
            Search::Auto if steps(&counts) <= MAX_EXACT_STEPS => Method::Exact,
            Search::Auto | Search::Constructive => Method::Constructive,
            Search::Exact => Method::Exact,
        };
        let symbols = match method {
            Method::Exact => exact::search(rows, columns, &counts),
            Method::Constructive => constructive::build(rows, columns, &counts),
        };
        let candidate = Candidate {
            key: key(&sums(rows, columns, &symbols, devices.len()), &devices),
            cells: rows * columns,
            rows,
            columns,
            symbols,
            method,
        };
        if best.as_ref().is_none_or(|b| candidate.rank() < b.rank()) {
            best = Some(candidate);
        }
    }
    let best = best.expect("at least one row count");
    Ok(Report {
        schema: PATTERN_SCHEMA,
        method: best.method,
        max_exact_steps: MAX_EXACT_STEPS,
        pattern: drawn(
            best.rows,
            best.columns,
            &best.symbols,
            devices.len(),
            request.dummies,
        ),
        measurements: measurements(
            &sums(best.rows, best.columns, &best.symbols, devices.len()),
            &devices,
            &request.devices,
        ),
    })
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use super::{assignments, choose, key, steps, Fraction, Ratio, Sums};

    fn sums(units: &[(i64, i64)]) -> Sums {
        units
            .iter()
            .fold(Sums::default(), |s, &(x, y)| s.added(x, y))
    }

    #[test]
    fn ratios_compare_by_value_whatever_their_terms() {
        assert_eq!(Ratio::new(1, 2), Ratio::new(2, 4));
        assert_eq!(Ratio::new(-1, 2), Ratio::new(-2, 4));
        assert_eq!(Ratio::new(1, 3).cmp(&Ratio::new(1, 2)), Ordering::Less);
        assert_eq!(Ratio::new(8, 9).cmp(&Ratio::new(1, 1)), Ordering::Less);
        assert_eq!(Ratio::new(0, 9).cmp(&Ratio::new(0, 4)), Ordering::Equal);
        assert_eq!(Ratio::new(-1, 2).cmp(&Ratio::new(1, 3)), Ordering::Less);
        assert_eq!(
            Ratio::new(-8, 12).reduced(),
            Fraction {
                numerator: -2,
                denominator: 3
            }
        );
        assert_eq!(
            Ratio::new(0, 12).reduced(),
            Fraction {
                numerator: 0,
                denominator: 1
            }
        );
    }

    #[test]
    fn fractions_compare_exactly_where_cross_products_overflow() {
        let big = i128::MAX;
        // (n - 1) / n grows with n.
        let (less, more) = ((big - 2, big - 1), (big - 1, big));
        assert_eq!(super::compare(less, more), Ordering::Less);
        assert_eq!(super::compare(more, less), Ordering::Greater);
        assert_eq!(super::compare(more, more), Ordering::Equal);
        assert_eq!(
            super::compare((-more.0, more.1), (-less.0, less.1)),
            Ordering::Less
        );
        // Every pair of small fractions agrees with cross multiplication.
        for (a, b) in (-9..=9).flat_map(|a| (1..=9).map(move |b| (a, b))) {
            for (c, d) in (-9..=9).flat_map(|c| (1..=9).map(move |d| (c, d))) {
                assert_eq!(super::compare((a, b), (c, d)), (a * d).cmp(&(c * b)));
            }
        }
    }

    #[test]
    fn a_unit_added_and_taken_away_leaves_the_sums() {
        let start = sums(&[(3, -1), (-2, 4)]);
        assert_eq!(start.added(5, 7).removed(5, 7), start);
        assert_eq!(start.added(2, 3).xx, start.xx + 4);
        assert_eq!(start.removed(3, -1), sums(&[(-2, 4)]));
    }

    #[test]
    fn the_key_ranks_offset_then_quadratic_then_dispersion() {
        let pair = [2, 2];
        let cross = vec![sums(&[(-1, -1), (1, 1)]), sums(&[(-1, 1), (1, -1)])];
        let split = vec![sums(&[(-1, -1), (-1, 1)]), sums(&[(1, -1), (1, 1)])];
        assert_eq!(key(&cross, &pair).offset, Ratio::new(0, 1));
        assert_eq!(key(&split, &pair).offset, Ratio::new(1, 1));
        assert!(key(&cross, &pair) < key(&split, &pair));

        let arms = vec![sums(&[(-1, 0), (1, 0)]), sums(&[(0, -1), (0, 1)])];
        let wide = vec![sums(&[(-3, 0), (3, 0)]), sums(&[(0, -3), (0, 3)])];
        assert_eq!(key(&arms, &pair).offset, key(&wide, &pair).offset);
        assert!(key(&arms, &pair).quadratic < key(&wide, &pair).quadratic);
        assert!(key(&arms, &pair) < key(&wide, &pair));

        let one = [2];
        assert_eq!(
            key(&[sums(&[(-3, 0), (3, 0)])], &one).dispersion,
            Ratio::new(9, 4)
        );
        assert_eq!(
            key(&[sums(&[(-1, 0), (1, 0)])], &one).dispersion,
            Ratio::new(1, 4)
        );
        assert_eq!(
            key(&[sums(&[(7, 2), (7, 2)])], &one).dispersion,
            Ratio::new(0, 1)
        );
        assert!(key(&[sums(&[(-1, 0), (1, 0)])], &one) < key(&[sums(&[(-3, 0), (3, 0)])], &one));
    }

    #[test]
    fn the_number_of_ways_is_counted_exactly_until_it_saturates() {
        assert_eq!(choose(4, 2), 6);
        assert_eq!(choose(12, 0), 1);
        assert_eq!(choose(12, 12), 1);
        assert_eq!(choose(12, 11), 12);
        assert_eq!(assignments(&[2, 2]), 6);
        assert_eq!(assignments(&[1, 1, 2]), 12);
        assert_eq!(assignments(&[3, 3, 3, 3]), 369_600);
        assert_eq!(assignments(&[10, 10]), 184_756);
        assert_eq!(assignments(&[16, 8]), 735_471);
        assert_eq!(assignments(&[1, 3, 0]), 4);
        assert_eq!(assignments(&[100, 100]), u128::MAX);
        assert_eq!(assignments(&[2000, 2000]), u128::MAX);
        assert_eq!(steps(&[2, 2]), 24);
        assert_eq!(steps(&[16, 8]), 735_471 * 24);
        assert!(steps(&[16, 8]) <= super::MAX_EXACT_STEPS);
        assert!(steps(&[10, 10, 10, 10]) > super::MAX_EXACT_STEPS);
        assert_eq!(steps(&[2000, 2000]), u128::MAX);
    }
}
