/// Optional descriptive metadata carried by a Project Pack.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProjectPackMetadata(pub(super) typst_pack::Metadata);

impl ProjectPackMetadata {
    /// Create empty metadata.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a display name for the packed project.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.0.name = Some(name.into());
        self
    }

    /// Set a description for the packed project.
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.0.description = Some(description.into());
        self
    }

    /// Add an author of the packed project.
    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.0.authors.push(author.into());
        self
    }

    /// Return the display name, if set.
    pub fn name(&self) -> Option<&str> {
        self.0.name.as_deref()
    }

    /// Return the description, if set.
    pub fn description(&self) -> Option<&str> {
        self.0.description.as_deref()
    }

    /// Return the authors.
    pub fn authors(&self) -> &[String] {
        &self.0.authors
    }
}
