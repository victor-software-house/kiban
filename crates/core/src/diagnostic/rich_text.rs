//! Serializable styled text backed by [`ctl_core::document::Text`].

use std::ops::Deref;

use bok::EnumStr;
use ctl_core::document::{Link, Role, Span as DocSpan, Text};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Styled text role matching [`ctl_core::document::Role`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumStr)]
#[bok(rename_all = "snake_case", serde)]
pub enum TextRole {
    /// Unstyled prose.
    Plain,
    /// Heading text.
    Heading,
    /// Success status text.
    Success,
    /// Warning severity or label.
    Warning,
    /// Error severity or label.
    Error,
    /// Placeholder or metavariable.
    Metavar,
    /// Secondary muted metadata.
    Muted,
    /// Inline code, attribute, symbol, or flag.
    Code,
    /// Stable identifier such as a rule ID.
    Id,
    /// Bold emphasis.
    Strong,
    /// Italic emphasis.
    Emphasis,
    /// Hard line break.
    LineBreak,
}

impl From<Role> for TextRole {
    fn from(role: Role) -> Self {
        match role {
            Role::Heading => Self::Heading,
            Role::Success => Self::Success,
            Role::Warning => Self::Warning,
            Role::Error => Self::Error,
            Role::Metavar => Self::Metavar,
            Role::Muted => Self::Muted,
            Role::Code => Self::Code,
            Role::Id => Self::Id,
            Role::Strong => Self::Strong,
            Role::Emphasis => Self::Emphasis,
            Role::LineBreak => Self::LineBreak,
            Role::Plain | _ => Self::Plain,
        }
    }
}

impl From<TextRole> for Role {
    fn from(role: TextRole) -> Self {
        match role {
            TextRole::Plain => Self::Plain,
            TextRole::Heading => Self::Heading,
            TextRole::Success => Self::Success,
            TextRole::Warning => Self::Warning,
            TextRole::Error => Self::Error,
            TextRole::Metavar => Self::Metavar,
            TextRole::Muted => Self::Muted,
            TextRole::Code => Self::Code,
            TextRole::Id => Self::Id,
            TextRole::Strong => Self::Strong,
            TextRole::Emphasis => Self::Emphasis,
            TextRole::LineBreak => Self::LineBreak,
        }
    }
}

/// One styled text span with a [`TextRole`], text, and optional link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSpan {
    /// Semantic role of this span.
    pub role: TextRole,
    /// Span text payload.
    pub text: String,
    /// Optional validated hyperlink destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

impl From<&DocSpan> for TextSpan {
    fn from(span: &DocSpan) -> Self {
        Self {
            role: TextRole::from(span.role()),
            text: span.text().to_owned(),
            link: span.link().map(|link| link.as_str().to_owned()),
        }
    }
}

/// Serializable wrapper around [`ctl_core::document::Text`].
///
/// Keeps span roles intact across ANSI output, Markdown, JSON, and the cache.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RichText(Text);

impl RichText {
    /// Wraps a semantic [`Text`] value.
    #[must_use]
    pub const fn new(text: Text) -> Self {
        Self(text)
    }

    /// Wraps plain unstyled text.
    #[must_use]
    pub fn plain(value: impl Into<String>) -> Self {
        Self(Text::plain(value))
    }

    /// Borrows the underlying [`ctl_core::document::Text`].
    #[must_use]
    pub const fn as_text(&self) -> &Text {
        &self.0
    }

    /// Consumes this wrapper and returns the inner
    /// [`ctl_core::document::Text`].
    #[must_use]
    pub fn into_text(self) -> Text {
        self.0
    }

    /// Returns plain text with all roles dropped.
    #[must_use]
    pub fn plain_text(&self) -> String {
        self.0.plain_text()
    }

    /// Renders this text as GFM Markdown without ANSI codes.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        self.0.to_markdown()
    }

    /// Converts spans into serializable [`TextSpan`] items.
    #[must_use]
    pub fn to_spans(&self) -> Vec<TextSpan> {
        self.0.spans().iter().map(TextSpan::from).collect()
    }
}

impl Deref for RichText {
    type Target = Text;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<Text> for RichText {
    fn from(text: Text) -> Self {
        Self(text)
    }
}

impl From<RichText> for Text {
    fn from(rich: RichText) -> Self {
        rich.0
    }
}

impl From<&str> for RichText {
    fn from(value: &str) -> Self {
        Self::plain(value)
    }
}

impl From<String> for RichText {
    fn from(value: String) -> Self {
        Self::plain(value)
    }
}

impl Serialize for RichText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_spans().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RichText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let spans = Vec::<TextSpan>::deserialize(deserializer)?;
        let mut text = Text::new();
        for span in spans {
            let role = Role::from(span.role);
            text = match (role, span.link.and_then(|raw| Link::new(raw).ok())) {
                (Role::LineBreak, _) => text.hard_break(),
                (role, Some(link)) => text.link(role, span.text, link),
                (role, None) => text.span(role, span.text),
            };
        }
        Ok(Self(text))
    }
}
