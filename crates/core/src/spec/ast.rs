use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpecTone {
    Ok,
    Bad,
    Warn,
    Info,
    Accent,
    #[default]
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Justify {
    #[default]
    Start,
    Between,
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedNode {
    pub component: ResolvedComponent,
    pub children: Vec<ResolvedNode>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", content = "props")]
pub enum ResolvedComponent {
    Card(CardProps),
    Stack(StackProps),
    Row(RowProps),
    KeyValue(KeyValueProps),
    Pill(PillProps),
    Table(TableProps),
    ProgressBar(ProgressBarProps),
    Spark(SparkProps),
    Callout(CalloutProps),
    Prose(ProseProps),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardProps {
    pub title: String,
    pub subtitle: Option<String>,
    pub tone: Option<SpecTone>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StackProps {
    pub gap: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowProps {
    pub gap: Option<u16>,
    pub justify: Option<Justify>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyValueProps {
    pub label: String,
    pub value: String,
    pub tone: Option<SpecTone>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PillProps {
    pub label: String,
    #[serde(default)]
    pub tone: SpecTone,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TonedCell {
    pub text: String,
    pub tone: Option<SpecTone>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum TableCell {
    Plain(String),
    Toned(TonedCell),
}

impl TableCell {
    pub fn text(&self) -> &str {
        match self {
            Self::Plain(text) => text,
            Self::Toned(cell) => &cell.text,
        }
    }

    pub fn tone(&self) -> Option<SpecTone> {
        match self {
            Self::Plain(_) => None,
            Self::Toned(cell) => cell.tone,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableProps {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<TableCell>>,
    #[serde(default, rename = "alignRight")]
    pub align_right: Vec<usize>,
    #[serde(default, rename = "colWeights")]
    pub col_weights: Vec<f64>,
}

fn default_max() -> f64 {
    100.0
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressBarProps {
    pub label: String,
    pub value: f64,
    #[serde(default = "default_max")]
    pub max: f64,
    pub detail: Option<String>,
    pub tone: Option<SpecTone>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SparkProps {
    pub label: String,
    pub values: Vec<f64>,
    pub unit: Option<String>,
    pub tone: Option<SpecTone>,
}

fn default_info() -> SpecTone {
    SpecTone::Info
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalloutProps {
    pub title: String,
    pub body: String,
    #[serde(default = "default_info")]
    pub tone: SpecTone,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProseProps {
    pub text: String,
    #[serde(default)]
    pub muted: bool,
}
