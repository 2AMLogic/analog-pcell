use std::fmt;

/// Which input document an [`InputError`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Document {
    /// The problem document.
    Problem,
    /// The `klayout-tools` layout plan.
    LayoutPlan,
    /// The placement document.
    Placement,
    /// The routes document.
    Routes,
    /// The pattern request document.
    PatternRequest,
    /// A pattern given to be measured.
    Pattern,
    /// The compose setup document `emit` reads.
    ComposeSetup,
    /// A `klt gen` response a compose setup names.
    GeneratorReport,
}

impl fmt::Display for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Document::Problem => "problem",
            Document::LayoutPlan => "layout plan",
            Document::Placement => "placement",
            Document::Routes => "routes",
            Document::PatternRequest => "pattern request",
            Document::Pattern => "pattern",
            Document::ComposeSetup => "compose setup",
            Document::GeneratorReport => "generator report",
        })
    }
}

/// An input that cannot be checked, located by its JSON path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputError {
    /// The document at fault.
    pub document: Document,
    /// JSON path inside that document, such as `blocks[1].id`.
    pub path: String,
    /// What is wrong there.
    pub message: String,
}

impl InputError {
    pub(crate) fn new(
        document: Document,
        path: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        InputError {
            document,
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}: {}", self.document, self.path, self.message)
    }
}

impl std::error::Error for InputError {}
