//! Lists as files for a spreadsheet.

/// What a spreadsheet opens as Persian text and not as gibberish.
const BOM: char = '\u{feff}';

pub struct Sheet(String);

impl Sheet {
    pub fn with_columns(names: &str) -> Self {
        Self(format!("{BOM}{names}\r\n"))
    }

    /// Add a line. What people have typed must have gone through [`cell`].
    pub fn line(&mut self, cells: &[String]) {
        self.0.push_str(&cells.join(","));
        self.0.push_str("\r\n");
    }

    pub fn text(self) -> String {
        self.0
    }
}

/// A text as one cell. People choose their own addresses, and a spreadsheet runs what starts like a
/// formula.
pub fn cell(text: &str) -> String {
    let text = text.replace(['\r', '\n'], " ");
    let text = if text.starts_with(['=', '+', '-', '@', '\t']) {
        format!("'{text}")
    } else {
        text
    };
    if text.contains([',', '"', ';']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}
